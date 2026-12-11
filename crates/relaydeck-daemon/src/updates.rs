use std::path::Path;
use std::time::Duration;

use chrono::Utc;
use relaydeck_protocol::{ApiError, ApiResult, UpdateManifest, UpdateState, UpdateStatus};
use sha2::{Digest, Sha256};

use crate::Daemon;

impl Daemon {
    pub async fn check_for_update(&self) -> ApiResult<UpdateStatus> {
        let _guard = self.update_lock.lock().await;
        let config = self.config.read().await.clone();
        if !config.updates.enabled {
            return Err(ApiError::bad_request("updates are disabled"));
        }
        {
            let mut status = self.update_status.write().await;
            status.state = UpdateState::Checking;
            status.error = None;
            status.last_checked = Some(Utc::now());
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let response = client
            .get(&config.updates.manifest_url)
            .send()
            .await
            .map_err(|error| {
                ApiError::new(
                    relaydeck_protocol::ErrorCode::Update,
                    format!("update manifest request failed: {error}"),
                )
            })?;
        if !response.status().is_success() {
            let mut status = self.update_status.write().await;
            status.state = UpdateState::Failed;
            status.error = Some(format!("manifest returned HTTP {}", response.status()));
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                status.error.clone().unwrap_or_default(),
            ));
        }
        let manifest: UpdateManifest = response.json().await.map_err(|error| {
            ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                format!("invalid update manifest: {error}"),
            )
        })?;
        let current = env!("CARGO_PKG_VERSION");
        let mut status = self.update_status.write().await;
        status.current_version = current.to_string();
        status.channel = config.updates.channel.clone();
        status.last_checked = Some(Utc::now());
        status.error = None;
        if manifest.version != current {
            status.state = UpdateState::Available;
            status.available_version = Some(manifest.version);
            status.download_url = Some(manifest.download_url);
            status.sha256 = Some(manifest.sha256);
            status.notes = Some(manifest.notes);
        } else {
            status.state = UpdateState::UpToDate;
            status.available_version = None;
            status.download_url = None;
            status.sha256 = None;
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
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Downloading;
            current.error = None;
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let response = client.get(&download_url).send().await.map_err(|error| {
            ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                format!("update download failed: {error}"),
            )
        })?;
        if !response.status().is_success() {
            let message = format!("update download returned HTTP {}", response.status());
            self.fail_update(&message).await;
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                message,
            ));
        }
        let bytes = response.bytes().await.map_err(|error| {
            ApiError::new(
                relaydeck_protocol::ErrorCode::Update,
                format!("update body failed: {error}"),
            )
        })?;
        if bytes.len() > 512 * 1024 * 1024 {
            return Err(ApiError::bad_request("update binary exceeds 512 MiB"));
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
        std::fs::create_dir_all(&updates_dir)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let version = status.available_version.as_deref().unwrap_or("unknown");
        let path = updates_dir.join(format!("relaydeck-{version}"));
        std::fs::write(&path, &bytes).map_err(|error| ApiError::internal(error.to_string()))?;
        {
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.error = None;
        }
        self.emit(
            "update.ready",
            serde_json::json!({"version": version, "path": path.display().to_string()}),
        );
        let auto_install = self.config.read().await.updates.auto_install;
        if auto_install {
            self.install_downloaded(&path)?;
            let mut current = self.update_status.write().await;
            current.state = UpdateState::Ready;
            current.notes = Some(format!("installed {}; restart required", path.display()));
        }
        Ok(self.update_status.read().await.clone())
    }

    fn install_downloaded(&self, path: &Path) -> ApiResult<()> {
        let target = std::env::current_exe().map_err(|error| {
            ApiError::internal(format!("cannot resolve current executable: {error}"))
        })?;
        let backup = target.with_extension("old");
        if target.exists() {
            std::fs::copy(&target, &backup).map_err(|error| {
                ApiError::internal(format!("backup executable failed: {error}"))
            })?;
        }
        std::fs::copy(path, &target)
            .map_err(|error| ApiError::internal(format!("install update failed: {error}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
                .map_err(|error| ApiError::internal(error.to_string()))?;
        }
        Ok(())
    }

    async fn fail_update(&self, message: &str) {
        let mut status = self.update_status.write().await;
        status.state = UpdateState::Failed;
        status.error = Some(message.to_string());
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
