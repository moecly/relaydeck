use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use relaydeck_helper::HelperRequest;
use relaydeck_protocol::{ApiError, ApiResult, UpdateManifest, UpdateState, UpdateStatus};
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use tokio_stream::StreamExt;
use uuid::Uuid;

use crate::Daemon;
use crate::package_update::{
    has_manifest, install_package, rollback_package, stage_package, user_prefix,
};

const MAX_UPDATE_BYTES: usize = 512 * 1024 * 1024;

impl Daemon {
    pub async fn check_for_update(&self) -> ApiResult<UpdateStatus> {
        let _guard = self.update_lock.lock().await;
        let config = self.config.read().await.clone();
        if !config.updates.enabled {
            return Err(ApiError::bad_request("updates are disabled"));
        }
        if config.updates.manifest_url.trim().is_empty() {
            return Err(ApiError::bad_request(
                "updates.manifest_url is not configured",
            ));
        }
        {
            let mut status = self.update_status.write().await;
            status.state = UpdateState::Checking;
            status.error = None;
            status.last_checked = Some(Utc::now());
            status.staged_path = None;
            status.backup_path = None;
            status.restart_required = false;
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let response = match client.get(&config.updates.manifest_url).send().await {
            Ok(response) => response,
            Err(error) => {
                let message = format!("update manifest request failed: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
        };
        if !response.status().is_success() {
            let message = format!("manifest returned HTTP {}", response.status());
            self.fail_update(&message).await;
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let manifest: UpdateManifest = match response.json().await {
            Ok(manifest) => manifest,
            Err(error) => {
                let message = format!("invalid update manifest: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
        };
        if !config.updates.public_key.trim().is_empty()
            && let Err(message) = verify_manifest_signature(&manifest, &config.updates.public_key)
        {
            self.fail_update(&message).await;
            self.emit(
                "update.signature_invalid",
                serde_json::json!({"error": message}),
            );
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let current = env!("CARGO_PKG_VERSION");
        if !channel_matches(&manifest.channel, &config.updates.channel) {
            let message = format!(
                "update manifest channel '{}' does not match configured channel '{}'",
                manifest.channel, config.updates.channel
            );
            self.fail_update(&message).await;
            self.emit(
                "update.check_failed",
                serde_json::json!({"error": message, "channel": manifest.channel}),
            );
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let package_kind = if manifest.package_kind.is_empty() {
            "binary".to_string()
        } else {
            manifest.package_kind.clone()
        };
        let (download_url, sha256) = if package_kind.eq_ignore_ascii_case("tar.gz") {
            let download_url = if manifest.package_url.is_empty() {
                manifest.download_url.clone()
            } else {
                manifest.package_url.clone()
            };
            (download_url, manifest.package_sha256.clone())
        } else if manifest.download_url.is_empty() {
            (manifest.package_url.clone(), manifest.sha256.clone())
        } else {
            (manifest.download_url.clone(), manifest.sha256.clone())
        };
        let mut status = self.update_status.write().await;
        status.current_version = current.to_string();
        status.channel = config.updates.channel.clone();
        status.last_checked = Some(Utc::now());
        status.error = None;
        if version_is_newer(&manifest.version, current) {
            status.state = UpdateState::Available;
            status.available_version = Some(manifest.version.clone());
            status.download_url = Some(download_url.clone());
            status.package_kind = package_kind.clone();
            status.sha256 = Some(sha256.clone());
            status.notes = Some(manifest.notes.clone());
        } else {
            status.state = UpdateState::UpToDate;
            status.available_version = None;
            status.download_url = None;
            status.package_kind = package_kind;
            status.sha256 = None;
            status.notes = None;
        }
        let result = status.clone();
        drop(status);
        self.emit(
            "update.checked",
            serde_json::json!({"state": crate::state::update_state_label(result.state)}),
        );
        Ok(result)
    }

    pub async fn apply_update(&self) -> ApiResult<UpdateStatus> {
        let _guard = self.update_lock.lock().await;
        let status = self.update_status.read().await.clone();
        let download_url = status
            .download_url
            .clone()
            .ok_or_else(|| ApiError::bad_request("no update has been checked or available"))?;
        let expected_sha = status.sha256.clone();
        let version = status
            .available_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Downloading;
            current.error = None;
            current.staged_path = None;
            current.backup_path = None;
            current.restart_required = false;
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let response = match client.get(&download_url).send().await {
            Ok(response) => response,
            Err(error) => {
                let message = format!("update download failed: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
        };
        if !response.status().is_success() {
            let message = format!("update download returned HTTP {}", response.status());
            self.fail_update(&message).await;
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(error) => {
                    let message = format!("update body failed: {error}");
                    self.fail_update(&message).await;
                    return Err(ApiError::new(
                        relaydeck_protocol::ErrorCode::Update,
                        message,
                    ));
                }
            };
            if bytes.len().saturating_add(chunk.len()) > MAX_UPDATE_BYTES {
                let message = "update binary exceeds 512 MiB".to_string();
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if let Some(expected) = &expected_sha
            && !expected.is_empty()
            && !sha256_hex(&bytes).eq_ignore_ascii_case(expected)
        {
            let message = "update SHA-256 does not match manifest".to_string();
            self.fail_update(&message).await;
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let updates_dir = self.paths.data_dir.join("updates");
        if let Err(error) = fs::create_dir_all(&updates_dir) {
            self.fail_update(&error.to_string()).await;
            return Err(ApiError::internal(error.to_string()));
        }
        if status.package_kind.eq_ignore_ascii_case("tar.gz") {
            if expected_sha.as_deref().unwrap_or("").is_empty() {
                let message =
                    "full update packages require package_sha256 in the manifest".to_string();
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
            let archive_path =
                updates_dir.join(format!("relaydeck-{}.tar.gz", safe_version(&version)));
            if let Err(error) = write_staged_file(&archive_path, &bytes, 0o600) {
                let message = format!("failed to stage update package: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::internal(message));
            }
            let staging = updates_dir.join(format!(
                "staging-{}-{}",
                safe_version(&version),
                &Uuid::new_v4().to_string()[..8]
            ));
            let package_root = match stage_package(&archive_path, &staging) {
                Ok(root) => root,
                Err(error) => {
                    let _ = fs::remove_file(&archive_path);
                    let _ = fs::remove_dir_all(&staging);
                    let message = format!("failed to extract update package: {error}");
                    self.fail_update(&message).await;
                    return Err(ApiError::new(
                        relaydeck_protocol::ErrorCode::Update,
                        message,
                    ));
                }
            };
            let _ = fs::remove_file(&archive_path);
            {
                let mut current = self.update_status.write().await;
                current.state = UpdateState::Ready;
                current.error = None;
                current.staged_path = Some(package_root.display().to_string());
                current.backup_path = None;
                current.restart_required = false;
                current.notes = Some(format!(
                    "package {} staged at {}",
                    version,
                    package_root.display()
                ));
            }
            self.emit(
                "update.ready",
                serde_json::json!({
                    "version": version,
                    "path": package_root.display().to_string(),
                    "package_kind": "tar.gz"
                }),
            );
            if self.raw_config().await.updates.auto_install {
                return self.install_staged_locked().await;
            }
            return Ok(self.update_status.read().await.clone());
        }
        let path = updates_dir.join(format!("relaydeck-{}", safe_version(&version)));
        if let Err(error) = write_staged_update(&path, &bytes) {
            let message = format!("failed to stage update: {error}");
            self.fail_update(&message).await;
            return Err(ApiError::internal(message));
        }
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.error = None;
            current.staged_path = Some(path.display().to_string());
            current.backup_path = None;
            current.restart_required = false;
            current.notes = Some(format!("staged at {}", path.display()));
        }
        self.emit(
            "update.ready",
            serde_json::json!({"version": version, "path": path.display().to_string()}),
        );
        let auto_install = self.config.read().await.updates.auto_install;
        if auto_install {
            self.install_staged_locked().await
        } else {
            Ok(self.update_status.read().await.clone())
        }
    }

    pub async fn install_staged_update(&self) -> ApiResult<UpdateStatus> {
        let _guard = self.update_lock.lock().await;
        self.install_staged_locked().await
    }

    async fn install_staged_locked(&self) -> ApiResult<UpdateStatus> {
        let status = self.update_status.read().await.clone();
        let staged_path = status
            .staged_path
            .clone()
            .ok_or_else(|| ApiError::bad_request("no staged update is available"))?;
        if status.package_kind.eq_ignore_ascii_case("tar.gz") {
            return self.install_package_locked(&status, &staged_path).await;
        }
        let staged = PathBuf::from(&staged_path);
        if !staged.is_file() {
            return Err(ApiError::bad_request(format!(
                "staged update does not exist: {staged_path}"
            )));
        }
        let target = std::env::current_exe().map_err(|error| {
            ApiError::internal(format!("cannot resolve current executable: {error}"))
        })?;
        let backup = match atomic_install_binary(&staged, &target) {
            Ok(backup) => backup,
            Err(error) => {
                let message = format!("atomic update install failed: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::internal(message));
            }
        };
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.error = None;
            current.backup_path = Some(backup.display().to_string());
            current.restart_required = true;
            current.notes = Some(format!(
                "installed to {}; restart required; backup at {}",
                target.display(),
                backup.display()
            ));
        }
        self.emit(
            "update.installed",
            serde_json::json!({
                "target": target.display().to_string(),
                "backup": backup.display().to_string(),
                "restart_required": true
            }),
        );
        self.finish_install_restart().await
    }

    async fn install_package_locked(
        &self,
        status: &UpdateStatus,
        staged_path: &str,
    ) -> ApiResult<UpdateStatus> {
        let staged = PathBuf::from(staged_path);
        if !staged.is_dir() {
            return Err(ApiError::bad_request(format!(
                "staged package does not exist: {staged_path}"
            )));
        }
        let prefix = user_prefix().map_err(|error| {
            ApiError::new(relaydeck_protocol::ErrorCode::Update, error.to_string())
        })?;
        let version = status
            .available_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        let backup = self.paths.data_dir.join("updates").join(format!(
            "backup-{}-{}",
            safe_version(&version),
            &Uuid::new_v4().to_string()[..8]
        ));
        let manifest = match install_package(&staged, &prefix, &backup, &version) {
            Ok(manifest) => manifest,
            Err(error) => {
                let message = format!("full package install failed: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
        };
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.error = None;
            current.backup_path = Some(backup.display().to_string());
            current.restart_required = true;
            current.notes = Some(format!(
                "installed {} files into {}; restart required; backup at {}",
                manifest.entries.len(),
                prefix.display(),
                backup.display()
            ));
        }
        self.emit(
            "update.installed",
            serde_json::json!({
                "prefix": prefix.display().to_string(),
                "backup": backup.display().to_string(),
                "files": manifest.entries.len(),
                "package_kind": "tar.gz",
                "restart_required": true
            }),
        );
        self.finish_install_restart().await
    }

    async fn finish_install_restart(&self) -> ApiResult<UpdateStatus> {
        let auto_restart = self.raw_config().await.updates.auto_restart;
        if !auto_restart {
            return Ok(self.update_status.read().await.clone());
        }
        match self.call_helper(HelperRequest::RestartUserService).await {
            Ok(()) => {
                let mut current = self.update_status.write().await;
                current.restart_required = false;
                current.notes = Some(format!(
                    "{}; relaydeck.service restarted",
                    current.notes.clone().unwrap_or_default()
                ));
            }
            Err(error) => {
                let message = format!(
                    "installed, but the user service restart failed: {}; restart relaydeck.service manually",
                    error.message
                );
                tracing::warn!(%error, "automatic user service restart failed");
                let mut current = self.update_status.write().await;
                current.error = Some(message.clone());
                self.emit(
                    "update.restart_failed",
                    serde_json::json!({"error": message}),
                );
            }
        }
        Ok(self.update_status.read().await.clone())
    }

    pub async fn rollback_update(&self) -> ApiResult<UpdateStatus> {
        let _guard = self.update_lock.lock().await;
        let status = self.update_status.read().await.clone();
        if let Some(backup) = status.backup_path.as_deref()
            && Path::new(backup).is_dir()
            && has_manifest(Path::new(backup))
        {
            let prefix = user_prefix().map_err(|error| {
                ApiError::new(relaydeck_protocol::ErrorCode::Update, error.to_string())
            })?;
            if let Err(error) = rollback_package(Path::new(backup), &prefix) {
                let message = format!("full package rollback failed: {error}");
                self.fail_update(&message).await;
                return Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    message,
                ));
            }
            {
                let mut current = self.update_status.write().await;
                current.state = UpdateState::Ready;
                current.error = None;
                current.restart_required = true;
                current.notes = Some(format!(
                    "rolled back package from {}; restart required",
                    backup
                ));
            }
            self.emit(
                "update.rolled_back",
                serde_json::json!({
                    "backup": backup,
                    "package_kind": "tar.gz",
                    "restart_required": true
                }),
            );
            return Ok(self.update_status.read().await.clone());
        }
        let target = std::env::current_exe().map_err(|error| {
            ApiError::internal(format!("cannot resolve current executable: {error}"))
        })?;
        let backup = self
            .update_status
            .read()
            .await
            .backup_path
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| target.with_extension("old"));
        if !backup.is_file() {
            return Err(ApiError::bad_request(format!(
                "update backup does not exist: {}",
                backup.display()
            )));
        }
        if let Err(error) = restore_backup(&backup, &target) {
            let message = format!("update rollback failed: {error}");
            self.fail_update(&message).await;
            return Err(ApiError::internal(message));
        }
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.error = None;
            current.restart_required = true;
            current.notes = Some(format!(
                "rolled back to {}; restart required",
                backup.display()
            ));
        }
        self.emit(
            "update.rolled_back",
            serde_json::json!({"backup": backup.display().to_string(), "restart_required": true}),
        );
        Ok(self.update_status.read().await.clone())
    }

    async fn fail_update(&self, message: &str) {
        let mut status = self.update_status.write().await;
        status.state = UpdateState::Failed;
        status.error = Some(message.to_string());
    }
}

fn safe_version(version: &str) -> String {
    let sanitized = version
        .chars()
        .take(64)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "unknown".to_string()
    } else {
        sanitized
    }
}

fn channel_matches(manifest: &str, configured: &str) -> bool {
    manifest.trim().is_empty() || manifest.eq_ignore_ascii_case(configured.trim())
}

fn version_is_newer(candidate: &str, current: &str) -> bool {
    let candidate_text = candidate.trim().trim_start_matches('v');
    let current_text = current.trim().trim_start_matches('v');
    match (
        semver::Version::parse(candidate_text),
        semver::Version::parse(current_text),
    ) {
        (Ok(candidate), Ok(current)) => candidate > current,
        _ => candidate_text > current_text,
    }
}

fn write_staged_update(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_staged_file(path, bytes, 0o755)
}

fn write_staged_file(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("staged update path has no parent"))?;
    fs::create_dir_all(parent)?;
    let temp = stage_bytes(path, bytes, mode)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_parent(parent);
    Ok(())
}

fn atomic_install_binary(source: &Path, target: &Path) -> io::Result<PathBuf> {
    let backup = target.with_extension("old");
    if target.exists() {
        let backup_temp = stage_bytes(&backup, &fs::read(target)?, 0o755)?;
        if let Err(error) = fs::rename(&backup_temp, &backup) {
            let _ = fs::remove_file(&backup_temp);
            return Err(error);
        }
    }
    let new_temp = stage_bytes(target, &fs::read(source)?, 0o755)?;
    if let Err(error) = fs::rename(&new_temp, target) {
        let _ = fs::remove_file(&new_temp);
        return Err(error);
    }
    if let Some(parent) = target.parent() {
        sync_parent(parent);
    }
    Ok(backup)
}

fn restore_backup(backup: &Path, target: &Path) -> io::Result<()> {
    let temp = stage_bytes(target, &fs::read(backup)?, 0o755)?;
    if let Err(error) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Some(parent) = target.parent() {
        sync_parent(parent);
    }
    Ok(())
}

fn stage_bytes(destination: &Path, bytes: &[u8], mode: u32) -> io::Result<PathBuf> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("destination has no parent"))?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("relaydeck");
    let temp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp, fs::Permissions::from_mode(mode))?;
    }
    Ok(temp)
}

fn sync_parent(parent: &Path) {
    if let Ok(directory) = File::open(parent)
        && let Err(error) = directory.sync_all()
    {
        tracing::warn!(%error, path = %parent.display(), "failed to fsync directory");
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

fn verify_manifest_signature(manifest: &UpdateManifest, public_key: &str) -> Result<(), String> {
    let key =
        decode_hex(public_key).map_err(|error| format!("invalid update public key: {error}"))?;
    if key.len() != 32 {
        return Err("update public key must be 32 bytes of Ed25519 key material".to_string());
    }
    let signature = decode_hex(&manifest.signature)
        .map_err(|error| format!("invalid manifest signature: {error}"))?;
    if signature.len() != 64 {
        return Err("manifest signature must be 64 bytes".to_string());
    }
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&manifest.signing_payload(), &signature)
        .map_err(|_| "manifest signature does not match the configured public key".to_string())
}

fn decode_hex(value: &str) -> Result<Vec<u8>, String> {
    let value = value.trim();
    if !value.len().is_multiple_of(2) {
        return Err("hex string has an odd number of characters".to_string());
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let text =
                std::str::from_utf8(pair).map_err(|_| "hex string is not ASCII".to_string())?;
            u8::from_str_radix(text, 16).map_err(|_| format!("invalid hex byte: {text}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sha256_matches_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn atomic_install_replaces_target_and_keeps_backup() {
        let root = TempDir::new().expect("temp dir");
        let target = root.path().join("relaydeck");
        let source = root.path().join("staged");
        fs::write(&target, b"old").expect("target");
        fs::write(&source, b"new").expect("source");
        let backup = atomic_install_binary(&source, &target).expect("install");
        assert_eq!(fs::read(&target).expect("target"), b"new");
        assert_eq!(fs::read(&backup).expect("backup"), b"old");
    }

    #[test]
    fn failed_install_keeps_current_binary() {
        let root = TempDir::new().expect("temp dir");
        let target = root.path().join("relaydeck");
        fs::write(&target, b"old").expect("target");
        assert!(atomic_install_binary(&root.path().join("missing"), &target).is_err());
        assert_eq!(fs::read(&target).expect("target"), b"old");
    }

    #[test]
    fn rollback_restores_backup_without_deleting_it() {
        let root = TempDir::new().expect("temp dir");
        let target = root.path().join("relaydeck");
        let backup = target.with_extension("old");
        fs::write(&target, b"new").expect("target");
        fs::write(&backup, b"old").expect("backup");
        restore_backup(&backup, &target).expect("rollback");
        assert_eq!(fs::read(&target).expect("target"), b"old");
        assert_eq!(fs::read(&backup).expect("backup"), b"old");
    }

    #[test]
    fn version_is_sanitized_before_use_in_path() {
        assert_eq!(safe_version("../../evil"), ".._.._evil");
        assert_eq!(safe_version(".."), "unknown");
        assert_eq!(safe_version("v1.2.3"), "v1.2.3");
    }

    #[test]
    fn channel_filter_accepts_empty_and_matching_channels() {
        assert!(channel_matches("", "stable"));
        assert!(channel_matches("STABLE", "stable"));
        assert!(!channel_matches("beta", "stable"));
    }

    #[test]
    fn semver_comparison_requires_a_strictly_newer_version() {
        assert!(version_is_newer("0.2.0", "0.1.0"));
        assert!(version_is_newer("v0.1.1", "0.1.0"));
        assert!(!version_is_newer("0.1.0", "0.1.0"));
        assert!(!version_is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn signed_manifest_verifies_and_rejects_tampering() {
        let mut manifest = UpdateManifest {
            version: "0.2.0".into(),
            channel: "stable".into(),
            package_kind: "tar.gz".into(),
            download_url: String::new(),
            sha256: String::new(),
            package_url: "https://example.invalid/relaydeck-0.2.0.tar.gz".into(),
            package_sha256:
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            notes: "release".into(),
            signature: "9a95d749564e5174f7bbbe25a1080afc3f8b58e98e71a3cdce0543379aee9f64ed0af047bb8910556e661219dd0e365bc972a24affe33a34a56f3c18a01a9700".into(),
        };
        let public_key = concat!(
            "729e1f18", "826689a8", "9a3f8683", "9101a2bd", "5b64452c", "c4e77e8d", "c6b51ddb",
            "5c133339"
        );
        assert!(verify_manifest_signature(&manifest, public_key).is_ok());
        manifest.version = "0.2.1".into();
        assert!(verify_manifest_signature(&manifest, public_key).is_err());
        assert!(verify_manifest_signature(&manifest, "not-hex").is_err());
    }

    #[test]
    fn signing_payload_is_compact_and_field_ordered() {
        let manifest = UpdateManifest {
            version: "0.2.0".into(),
            channel: "stable".into(),
            package_kind: "tar.gz".into(),
            download_url: String::new(),
            sha256: String::new(),
            package_url: "https://example.invalid/relaydeck-0.2.0.tar.gz".into(),
            package_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .into(),
            notes: "release".into(),
            signature: String::new(),
        };
        assert_eq!(
            String::from_utf8(manifest.signing_payload()).expect("UTF-8 payload"),
            concat!(
                r#"{"version":"0.2.0","channel":"stable","package_kind":"tar.gz","#,
                r#""download_url":"","sha256":"","#,
                r#""package_url":"https://example.invalid/relaydeck-0.2.0.tar.gz","#,
                r#""package_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","#,
                r#""notes":"release"}"#
            )
        );
    }

    #[test]
    fn package_script_manifest_signature_verifies() {
        let manifest = UpdateManifest {
            version: "0.1.0".into(),
            channel: "beta".into(),
            package_kind: "tar.gz".into(),
            download_url: String::new(),
            sha256: String::new(),
            package_url: "https://updates.example.com/relaydeck-0.1.0-linux-x86_64.tar.gz"
                .into(),
            package_sha256:
                "2bd9bad9c76823e4df904b3d1fbf20cc0a915f7b5cfec6f335a3b1e587468ea7".into(),
            notes: "beta test".into(),
            signature: "a4246ac7f89b2dd25c501769edd756cda9b56cf00fd4f6b8f21dfed4b7c2c36a11e3f416d0fccab7dbcd26ccd0f2d7654ff17c242faca3fccc54e0471994580f".into(),
        };
        assert!(
            verify_manifest_signature(
                &manifest,
                "8cbd7df759a625fb526c5cf828a1b9da19bcbf700a1b65b16e40a6ec248cb1e6"
            )
            .is_ok()
        );
    }
}
