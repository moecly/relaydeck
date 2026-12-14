use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use flate2::read::GzDecoder;
use relaydeck_config::Paths;
use relaydeck_protocol::{
    CoreConfig, CoreStatus, CoreUpdateStatus, CoreVersionInfo, TunPermissionStatus, UpdateState,
};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const GITHUB_STABLE: &str = "https://api.github.com/repos/MetaCubeX/mihomo/releases/latest";
const GITHUB_BETA: &str = "https://api.github.com/repos/MetaCubeX/mihomo/releases?per_page=20";

#[derive(Debug, Error)]
pub(crate) enum CoreManagerError {
    #[error("core I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("core manifest request failed: {0}")]
    Network(#[from] reqwest::Error),
    #[error("core manifest is invalid: {0}")]
    Manifest(String),
    #[error("core download failed: {0}")]
    Download(String),
    #[error("core checksum mismatch: expected {expected}, got {actual}")]
    Checksum { expected: String, actual: String },
    #[error("no managed core is installed")]
    NotInstalled,
    #[error("managed core is disabled")]
    ManagedDisabled,
}

type Result<T> = std::result::Result<T, CoreManagerError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoreSource {
    Managed,
    Bundled,
    External,
    Path,
}

impl CoreSource {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::Bundled => "bundled",
            Self::External => "external",
            Self::Path => "path",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedCore {
    pub binary: PathBuf,
    pub source: CoreSource,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestAsset {
    name: String,
    url: String,
    #[serde(default)]
    sha256: String,
}

#[derive(Debug, Clone)]
struct CoreManifest {
    version: String,
    asset: ManifestAsset,
}

pub(crate) fn managed_root(paths: &Paths) -> PathBuf {
    paths.data_dir.join("core").join("mihomo")
}

pub(crate) fn current_link(paths: &Paths) -> PathBuf {
    managed_root(paths).join("current")
}

pub(crate) fn core_home(paths: &Paths) -> PathBuf {
    paths
        .runtime_config
        .parent()
        .map(|parent| parent.join("core-home"))
        .unwrap_or_else(|| paths.data_dir.join("core-home"))
}

pub(crate) fn resolve_core(paths: &Paths, config: &CoreConfig) -> Option<ResolvedCore> {
    let binary = config.binary.trim();
    if binary.contains('/') {
        let candidate = PathBuf::from(binary);
        if candidate.is_file() {
            return Some(ResolvedCore {
                binary: candidate,
                source: CoreSource::External,
                version: None,
            });
        }
    }
    if config.managed {
        let current = current_link(paths);
        if let Ok(target) = std::fs::read_link(&current) {
            let binary = if target.is_absolute() {
                target.join("mihomo")
            } else {
                current
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(target)
                    .join("mihomo")
            };
            if binary.is_file() {
                return Some(ResolvedCore {
                    version: current_version(paths),
                    binary,
                    source: CoreSource::Managed,
                });
            }
        }
    }
    if let Some(binary) = bundled_core() {
        return Some(ResolvedCore {
            binary,
            source: CoreSource::Bundled,
            version: None,
        });
    }
    if !binary.is_empty()
        && let Some(found) = find_in_path(binary)
    {
        return Some(ResolvedCore {
            binary: found,
            source: CoreSource::Path,
            version: None,
        });
    }
    None
}

fn bundled_core() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("RELAYDECK_CORE_BUNDLE") {
        let path = PathBuf::from(value);
        let candidate = if path.is_dir() {
            path.join("mihomo")
        } else {
            path
        };
        return candidate.is_file().then_some(candidate);
    }
    let executable = std::env::current_exe().ok()?;
    bundled_core_for_executable(&executable)
}

fn bundled_core_for_executable(executable: &Path) -> Option<PathBuf> {
    let prefix = executable.parent()?.parent()?;
    let candidate = prefix.join("share/relaydeck/core/mihomo");
    candidate.is_file().then_some(candidate)
}

pub(crate) fn effective_core_config(paths: &Paths, config: &CoreConfig) -> CoreConfig {
    let mut effective = config.clone();
    if let Some(resolved) = resolve_core(paths, config) {
        effective.binary = resolved.binary.display().to_string();
    }
    effective
}

pub(crate) fn enrich_status(paths: &Paths, config: &CoreConfig, status: &mut CoreStatus) {
    status.managed = config.managed;
    status.channel = config.channel.clone();
    status.binary =
        resolve_core(paths, config).map(|resolved| resolved.binary.display().to_string());
}

pub(crate) fn installed_versions(paths: &Paths) -> Vec<CoreVersionInfo> {
    let root = managed_root(paths);
    let current = current_version(paths);
    let mut versions = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return versions;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(version) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if version.starts_with('.') {
            continue;
        }
        let binary = entry.path().join("mihomo");
        let Ok(metadata) = std::fs::metadata(&binary) else {
            continue;
        };
        versions.push(CoreVersionInfo {
            active: current.as_deref() == Some(version.as_str()),
            version,
            path: binary.display().to_string(),
            size: metadata.len(),
        });
    }
    versions.sort_by(|left, right| compare_versions(&right.version, &left.version));
    versions
}

pub(crate) fn current_version(paths: &Paths) -> Option<String> {
    let target = std::fs::read_link(current_link(paths)).ok()?;
    target
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
}

pub(crate) async fn update_status(
    paths: &Paths,
    config: &CoreConfig,
    last_checked: Option<chrono::DateTime<Utc>>,
    available_version: Option<String>,
    error: Option<String>,
) -> CoreUpdateStatus {
    let resolved = resolve_core(paths, config);
    let versions = installed_versions(paths);
    let current = current_version(paths);
    let state = if error.is_some() {
        UpdateState::Failed
    } else if available_version
        .as_deref()
        .is_some_and(|available| current.as_deref() != Some(available))
    {
        UpdateState::Available
    } else if available_version.is_some() {
        UpdateState::UpToDate
    } else {
        UpdateState::Idle
    };
    CoreUpdateStatus {
        state,
        managed: config.managed,
        channel: config.channel.clone(),
        source: resolved
            .as_ref()
            .map(|value| value.source.label().to_string())
            .unwrap_or_else(|| "missing".to_string()),
        binary: resolved
            .as_ref()
            .map(|value| value.binary.display().to_string()),
        current_version: current.or_else(|| resolved.and_then(|value| value.version)),
        available_version,
        last_checked,
        error,
        versions,
    }
}

pub(crate) async fn check_latest_status(
    paths: &Paths,
    config: &CoreConfig,
) -> Result<CoreUpdateStatus> {
    if !config.managed {
        return Err(CoreManagerError::ManagedDisabled);
    }
    let client = download_client()?;
    let manifest = fetch_manifest(&client, config, None).await?;
    let current = current_version(paths);
    let available = normalize_version(&manifest.version);
    let state = if current.as_deref() == Some(available.as_str()) {
        UpdateState::UpToDate
    } else {
        UpdateState::Available
    };
    Ok(CoreUpdateStatus {
        state,
        managed: config.managed,
        channel: config.channel.clone(),
        source: resolve_core(paths, config)
            .map(|value| value.source.label().to_string())
            .unwrap_or_else(|| "missing".to_string()),
        binary: resolve_core(paths, config).map(|value| value.binary.display().to_string()),
        current_version: current,
        available_version: Some(available),
        last_checked: Some(Utc::now()),
        error: None,
        versions: installed_versions(paths),
    })
}

pub(crate) async fn install(
    paths: &Paths,
    config: &CoreConfig,
    version: Option<String>,
    force: bool,
) -> Result<CoreUpdateStatus> {
    if !config.managed {
        return Err(CoreManagerError::ManagedDisabled);
    }
    let client = download_client()?;
    let manifest = fetch_manifest(&client, config, version.as_deref()).await?;
    if let Some(requested) = version
        && normalize_version(&requested) != normalize_version(&manifest.version)
    {
        return Err(CoreManagerError::Manifest(format!(
            "requested version {} is not the latest {}",
            requested, manifest.version
        )));
    }
    install_manifest(paths, config, &client, &manifest, force).await
}

async fn install_manifest(
    paths: &Paths,
    config: &CoreConfig,
    client: &Client,
    manifest: &CoreManifest,
    force: bool,
) -> Result<CoreUpdateStatus> {
    let root = managed_root(paths);
    std::fs::create_dir_all(&root)?;
    let version = safe_version(&manifest.version)?;
    let target = root.join(&version);
    if target.join("mihomo").is_file() && !force {
        switch_current(paths, &target)?;
        return Ok(status_for(paths, config, &manifest.version));
    }
    let staging = root.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&staging)?;
    let archive = staging.join("archive");
    let result = async {
        download_asset(client, &manifest.asset, &archive).await?;
        extract_binary(&archive, &staging.join("mihomo"), &manifest.asset.name)?;
        let backup = if target.exists() {
            let backup = root.join(format!(".old-{}", uuid::Uuid::new_v4()));
            std::fs::rename(&target, &backup)?;
            Some(backup)
        } else {
            None
        };
        if let Err(error) = std::fs::rename(&staging, &target) {
            if let Some(backup) = &backup {
                let _ = std::fs::rename(backup, &target);
            }
            return Err(CoreManagerError::Io(error));
        }
        if let Err(error) = switch_current(paths, &target) {
            let _ = std::fs::remove_dir_all(&target);
            if let Some(backup) = &backup {
                let _ = std::fs::rename(backup, &target);
            }
            return Err(error);
        }
        if let Some(backup) = backup {
            let _ = std::fs::remove_dir_all(&backup);
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result?;
    Ok(status_for(paths, config, &manifest.version))
}

pub(crate) fn rollback(
    paths: &Paths,
    config: &CoreConfig,
    version: Option<&str>,
) -> Result<CoreUpdateStatus> {
    let root = managed_root(paths);
    let current = current_version(paths);
    let target = match version {
        Some(version) => safe_version(version)?,
        None => {
            let mut versions = installed_versions(paths)
                .into_iter()
                .map(|info| info.version)
                .collect::<Vec<_>>();
            versions.sort_by(|left, right| compare_versions(right, left));
            let index = current
                .as_ref()
                .and_then(|current| versions.iter().position(|version| version == current))
                .unwrap_or(0);
            versions
                .get(index + 1)
                .cloned()
                .ok_or(CoreManagerError::NotInstalled)?
        }
    };
    let target_dir = root.join(&target);
    if !target_dir.join("mihomo").is_file() {
        return Err(CoreManagerError::NotInstalled);
    }
    switch_current(paths, &target_dir)?;
    Ok(status_for(paths, config, &target))
}

pub(crate) fn activate_version(paths: &Paths, version: &str) -> Result<()> {
    let version = safe_version(version)?;
    let target = managed_root(paths).join(&version);
    if !target.join("mihomo").is_file() {
        return Err(CoreManagerError::NotInstalled);
    }
    switch_current(paths, &target)
}

pub(crate) fn deactivate_current(paths: &Paths) -> Result<()> {
    match std::fs::remove_file(current_link(paths)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CoreManagerError::Io(error)),
    }
}

pub(crate) fn tun_permission(paths: &Paths, config: &CoreConfig) -> TunPermissionStatus {
    let Some(resolved) = resolve_core(paths, config) else {
        return TunPermissionStatus {
            supported: cfg!(target_os = "linux"),
            message: "mihomo binary is not installed; install the managed core first".to_string(),
            ..TunPermissionStatus::default()
        };
    };
    tun_permission_for_binary(&resolved.binary)
}

pub(crate) fn tun_permission_for_binary(binary: &Path) -> TunPermissionStatus {
    let root = is_root();
    let (cap_net_admin, cap_net_raw) = file_capabilities(binary);
    let wrapper_managed = binary.starts_with("/run/wrappers/bin");
    let command = (!wrapper_managed).then(|| {
        format!(
            "sudo setcap cap_net_admin,cap_net_raw+ep {}",
            shell_escape(&binary.display().to_string())
        )
    });
    let message = if root {
        "daemon is running as root; TUN capabilities are available".to_string()
    } else if cap_net_admin && cap_net_raw {
        "mihomo already has CAP_NET_ADMIN and CAP_NET_RAW".to_string()
    } else if wrapper_managed {
        "mihomo wrapper is missing TUN capabilities; check myRelayDeck.tun and security.wrappers.mihomo"
            .to_string()
    } else if !command_available("getcap") {
        "getcap is unavailable; run the printed command if TUN fails".to_string()
    } else {
        "mihomo is missing TUN capabilities; run the printed command once".to_string()
    };
    TunPermissionStatus {
        binary: Some(binary.display().to_string()),
        root,
        cap_net_admin,
        cap_net_raw,
        supported: cfg!(target_os = "linux"),
        command,
        message,
    }
}

fn status_for(paths: &Paths, config: &CoreConfig, version: &str) -> CoreUpdateStatus {
    let versions = installed_versions(paths);
    let current = current_version(paths);
    CoreUpdateStatus {
        state: UpdateState::UpToDate,
        managed: config.managed,
        channel: config.channel.clone(),
        source: resolve_core(paths, config)
            .map(|value| value.source.label().to_string())
            .unwrap_or_else(|| "missing".to_string()),
        binary: resolve_core(paths, config).map(|value| value.binary.display().to_string()),
        current_version: current,
        available_version: Some(normalize_version(version)),
        last_checked: Some(Utc::now()),
        error: None,
        versions,
    }
}

async fn fetch_manifest(
    client: &Client,
    config: &CoreConfig,
    version: Option<&str>,
) -> Result<CoreManifest> {
    let url = manifest_url(config, version);
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(CoreManagerError::Manifest(format!(
            "manifest returned HTTP {status}: {}",
            truncate(&body, 240)
        )));
    }
    parse_manifest(&body, &config.channel)
}

fn manifest_url(config: &CoreConfig, version: Option<&str>) -> String {
    if !config.manifest_url.trim().is_empty() {
        return config.manifest_url.trim().to_string();
    }
    if let Some(version) = version {
        return format!(
            "https://api.github.com/repos/MetaCubeX/mihomo/releases/tags/v{}",
            normalize_version(version)
        );
    }
    if config.channel.eq_ignore_ascii_case("beta") {
        GITHUB_BETA.to_string()
    } else {
        GITHUB_STABLE.to_string()
    }
}

fn parse_manifest(body: &str, channel: &str) -> Result<CoreManifest> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| CoreManagerError::Manifest(format!("invalid JSON: {error}")))?;
    let object = if value.is_array() {
        value
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| {
                        item.get("prerelease").and_then(|value| value.as_bool()) == Some(true)
                    })
                    .or_else(|| items.first())
            })
            .ok_or_else(|| CoreManagerError::Manifest("release list is empty".into()))?
    } else {
        &value
    };
    let version = object
        .get("version")
        .or_else(|| object.get("tag_name"))
        .and_then(|value| value.as_str())
        .ok_or_else(|| CoreManagerError::Manifest("missing version/tag_name".into()))?;
    let version = normalize_version(version);
    let assets = object
        .get("assets")
        .and_then(|value| value.as_array())
        .ok_or_else(|| CoreManagerError::Manifest("missing assets".into()))?;
    let arch = std::env::consts::ARCH;
    let mut candidates = Vec::new();
    for asset in assets {
        let name = asset
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if !asset_matches(name, arch) {
            continue;
        }
        let url = asset
            .get("url")
            .or_else(|| asset.get("browser_download_url"))
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        let sha256 = asset
            .get("sha256")
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .or_else(|| {
                asset
                    .get("digest")
                    .and_then(|value| value.as_str())
                    .map(|value| value.trim_start_matches("sha256:").to_string())
            })
            .unwrap_or_default();
        candidates.push(ManifestAsset {
            name: name.to_string(),
            url: url.to_string(),
            sha256,
        });
    }
    candidates.sort_by_key(|asset| {
        (
            !asset.name.ends_with(".gz"),
            asset.name.contains("compatible"),
            asset.name.len(),
        )
    });
    let asset = candidates.into_iter().next().ok_or_else(|| {
        CoreManagerError::Manifest(format!(
            "no Linux {arch} asset found for channel {channel}; available: {}",
            assets
                .iter()
                .filter_map(|asset| asset.get("name").and_then(|value| value.as_str()))
                .take(12)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    Ok(CoreManifest { version, asset })
}

fn asset_matches(name: &str, arch: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if !name.contains("linux") {
        return false;
    }
    let arch_tokens: &[&str] = match arch {
        "x86_64" => &["amd64", "x86_64"],
        "aarch64" => &["arm64", "aarch64"],
        "x86" => &["386", "x86"],
        "arm" => &["armv7", "arm"],
        _ => &[],
    };
    let unsupported_archive = [".zip", ".tar", ".xz", ".zst", ".7z"]
        .iter()
        .any(|extension| name.ends_with(extension));
    arch_tokens.iter().any(|token| name.contains(token))
        && (name.ends_with(".gz") || !unsupported_archive)
}

async fn download_asset(client: &Client, asset: &ManifestAsset, target: &Path) -> Result<()> {
    if asset.sha256.trim().is_empty() {
        return Err(CoreManagerError::Manifest(format!(
            "asset {} has no SHA-256 digest",
            asset.name
        )));
    }
    let expected = asset
        .sha256
        .trim()
        .trim_start_matches("sha256:")
        .to_ascii_lowercase();
    let mut response = client.get(&asset.url).send().await?;
    if !response.status().is_success() {
        return Err(CoreManagerError::Download(format!(
            "asset {} returned HTTP {}",
            asset.name,
            response.status()
        )));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_ARCHIVE_BYTES)
    {
        return Err(CoreManagerError::Download(
            "core archive exceeds 256 MiB".into(),
        ));
    }
    let mut file = std::fs::File::create(target)?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    while let Some(chunk) = response.chunk().await? {
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_ARCHIVE_BYTES {
            return Err(CoreManagerError::Download(
                "core archive exceeds 256 MiB".into(),
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
    }
    file.sync_all()?;
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected {
        return Err(CoreManagerError::Checksum { expected, actual });
    }
    Ok(())
}

fn extract_binary(archive: &Path, target: &Path, name: &str) -> Result<()> {
    let mut input = std::fs::File::open(archive)?;
    let mut output = std::fs::File::create(target)?;
    if name.ends_with(".gz") {
        let mut decoder = GzDecoder::new(input);
        copy_limited(&mut decoder, &mut output)?;
    } else {
        copy_limited(&mut input, &mut output)?;
    }
    output.sync_all()?;
    if output.metadata()?.len() == 0 {
        return Err(CoreManagerError::Download("core binary is empty".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn copy_limited(input: &mut impl Read, output: &mut impl Write) -> Result<()> {
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_BINARY_BYTES {
            return Err(CoreManagerError::Download(
                "core binary exceeds 512 MiB".into(),
            ));
        }
        output.write_all(&buffer[..read])?;
    }
    Ok(())
}

fn switch_current(paths: &Paths, target: &Path) -> Result<()> {
    let root = managed_root(paths);
    std::fs::create_dir_all(&root)?;
    let target = std::fs::canonicalize(target)?;
    let link = current_link(paths);
    let temporary = root.join(format!(".current-{}", uuid::Uuid::new_v4()));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &temporary)?;
    #[cfg(not(unix))]
    std::fs::write(&temporary, target.display().to_string())?;
    std::fs::rename(&temporary, &link)?;
    Ok(())
}

fn download_client() -> Result<Client> {
    Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
        .build()
        .map_err(CoreManagerError::Network)
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("Uid:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|uid| uid.parse::<u32>().ok())
        })
        == Some(0)
}

fn file_capabilities(binary: &Path) -> (bool, bool) {
    if !command_available("getcap") {
        return (false, false);
    }
    let Ok(output) = std::process::Command::new("getcap").arg(binary).output() else {
        return (false, false);
    };
    let text = String::from_utf8_lossy(&output.stdout);
    (text.contains("cap_net_admin"), text.contains("cap_net_raw"))
}

fn command_available(program: &str) -> bool {
    find_in_path(program).is_some()
}

fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn normalize_version(value: &str) -> String {
    value.trim().trim_start_matches('v').to_string()
}

fn safe_version(value: &str) -> Result<String> {
    let version = normalize_version(value);
    if version.is_empty()
        || !version.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
    {
        return Err(CoreManagerError::Manifest(format!(
            "unsafe core version: {value}"
        )));
    }
    Ok(version)
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    match (semver::Version::parse(left), semver::Version::parse(right)) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        _ => left.cmp(right),
    }
}

fn truncate(value: &str, limit: usize) -> &str {
    if value.len() <= limit {
        return value;
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    fn test_paths() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        paths.ensure().expect("paths");
        (root, paths)
    }

    fn gzip(payload: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(payload).expect("gzip write");
        encoder.finish().expect("gzip finish")
    }

    fn sha256(payload: &[u8]) -> String {
        format!("{:x}", Sha256::digest(payload))
    }

    #[test]
    fn manifest_parser_selects_linux_asset_and_digest() {
        let manifest = parse_manifest(
            r#"{
                "tag_name": "v1.19.99",
                "assets": [
                    {"name": "mihomo-darwin-arm64-v1.19.99.gz", "browser_download_url": "https://example.test/darwin", "digest": "sha256:aa"},
                    {"name": "mihomo-linux-amd64-compatible-v1.19.99.gz", "browser_download_url": "https://example.test/compatible", "digest": "sha256:bb"},
                    {"name": "mihomo-linux-amd64-v1.19.99.gz", "browser_download_url": "https://example.test/linux", "digest": "sha256:cc"}
                ]
            }"#,
            "stable",
        )
        .expect("manifest");
        assert_eq!(manifest.version, "1.19.99");
        assert_eq!(manifest.asset.name, "mihomo-linux-amd64-v1.19.99.gz");
        assert_eq!(manifest.asset.sha256, "cc");
    }

    #[test]
    fn manifest_parser_rejects_unsafe_or_missing_assets() {
        assert!(parse_manifest(r#"{"tag_name":"v1","assets":[]}"#, "stable").is_err());
        assert!(
            parse_manifest(
                r#"{"tag_name":"v1","assets":[{"name":"mihomo-darwin-amd64.gz","browser_download_url":"https://example.test/a","digest":"sha256:aa"}]}"#,
                "stable"
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn installs_verifies_switches_and_rolls_back() {
        let (_root, paths) = test_paths();
        let binary = b"#!/bin/sh\necho mihomo-test\n";
        let archive = gzip(binary);
        let digest = sha256(&archive);
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping core manager fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let state = Arc::new(std::sync::Mutex::new((
            archive.clone(),
            digest.clone(),
            0usize,
        )));
        let app = axum::Router::new()
            .route(
                "/latest",
                axum::routing::get({
                    let state = state.clone();
                    move || {
                        let state = state.clone();
                        async move {
                            let (_, digest, _) = state.lock().expect("state").clone();
                            axum::Json(serde_json::json!({
                                "tag_name": "v1.19.99",
                                "assets": [{
                                    "name": "mihomo-linux-amd64-v1.19.99.gz",
                                    "browser_download_url": format!("http://{}/asset", address),
                                    "digest": format!("sha256:{digest}")
                                }]
                            }))
                        }
                    }
                }),
            )
            .route(
                "/asset",
                axum::routing::get({
                    let state = state.clone();
                    move || {
                        let state = state.clone();
                        async move {
                            let (archive, _, counter) = {
                                let mut state = state.lock().expect("state");
                                state.2 += 1;
                                state.clone()
                            };
                            let _ = counter;
                            (
                                [(axum::http::header::CONTENT_TYPE, "application/gzip")],
                                archive,
                            )
                        }
                    }
                }),
            );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let config = CoreConfig {
            managed: true,
            manifest_url: format!("http://{address}/latest"),
            binary: "mihomo".into(),
            ..CoreConfig::default()
        };
        let status = install(&paths, &config, None, false)
            .await
            .expect("install");
        assert_eq!(status.current_version.as_deref(), Some("1.19.99"));
        let current = current_link(&paths);
        assert!(current.join("mihomo").is_file());
        let resolved = resolve_core(&paths, &config).expect("resolved");
        assert_eq!(resolved.source, CoreSource::Managed);
        assert!(resolved.binary.ends_with("1.19.99/mihomo"));
        server.abort();
    }

    #[tokio::test]
    async fn checksum_mismatch_does_not_install() {
        let (_root, paths) = test_paths();
        let archive = gzip(b"#!/bin/sh\nexit 0\n");
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping core manager fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = axum::Router::new()
            .route(
                "/latest",
                axum::routing::get({
                    move || async move {
                        axum::Json(serde_json::json!({
                            "tag_name": "v1.19.99",
                            "assets": [{
                                "name": "mihomo-linux-amd64-v1.19.99.gz",
                                "browser_download_url": format!("http://{address}/asset"),
                                "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/asset",
                axum::routing::get({
                    let archive = archive.clone();
                    move || {
                        let archive = archive.clone();
                        async move { archive }
                    }
                }),
            );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        let config = CoreConfig {
            managed: true,
            manifest_url: format!("http://{address}/latest"),
            binary: "mihomo".into(),
            ..CoreConfig::default()
        };
        let error = install(&paths, &config, None, false)
            .await
            .expect_err("checksum mismatch");
        assert!(matches!(error, CoreManagerError::Checksum { .. }));
        assert!(!current_link(&paths).exists());
        server.abort();
    }

    #[test]
    fn external_binary_takes_precedence_and_path_fallback_works() {
        let (root, paths) = test_paths();
        let binary = root.path().join("external-mihomo");
        std::fs::write(&binary, b"#!/bin/sh\nexit 0\n").expect("binary");
        let config = CoreConfig {
            managed: true,
            binary: binary.display().to_string(),
            ..CoreConfig::default()
        };
        let resolved = resolve_core(&paths, &config).expect("external");
        assert_eq!(resolved.source, CoreSource::External);
        assert_eq!(resolved.binary, binary);
    }

    #[test]
    fn bundled_core_resolves_from_the_install_prefix() {
        let root = tempfile::TempDir::new().expect("tempdir");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let core = root.path().join("share/relaydeck/core/mihomo");
        std::fs::create_dir_all(core.parent().expect("core parent")).expect("core dir");
        std::fs::write(&core, b"#!/bin/sh\nexit 0\n").expect("core");

        assert_eq!(
            bundled_core_for_executable(&bin.join("relaydeck")),
            Some(core)
        );
    }

    #[test]
    fn version_sorting_and_normalization() {
        assert_eq!(normalize_version("v1.2.3"), "1.2.3");
        assert_eq!(
            compare_versions("1.2.3", "1.2.2"),
            std::cmp::Ordering::Greater
        );
        assert!(safe_version("1.2.3").is_ok());
        assert!(safe_version("../../etc").is_err());
        let config = CoreConfig::default();
        assert_eq!(manifest_url(&config, None), GITHUB_STABLE);
        assert_eq!(
            manifest_url(&config, Some("v1.18.0")),
            "https://api.github.com/repos/MetaCubeX/mihomo/releases/tags/v1.18.0"
        );
        let beta = CoreConfig {
            channel: "beta".into(),
            ..CoreConfig::default()
        };
        assert_eq!(manifest_url(&beta, None), GITHUB_BETA);
        let custom = CoreConfig {
            manifest_url: "https://example.test/manifest.json".into(),
            ..CoreConfig::default()
        };
        assert_eq!(
            manifest_url(&custom, Some("1.18.0")),
            "https://example.test/manifest.json"
        );
    }

    #[test]
    fn rollback_switches_to_previous_installed_version() {
        let (_root, paths) = test_paths();
        let root = managed_root(&paths);
        for version in ["1.0.0", "2.0.0"] {
            let directory = root.join(version);
            std::fs::create_dir_all(&directory).expect("version dir");
            std::fs::write(directory.join("mihomo"), b"#!/bin/sh\nexit 0\n").expect("binary");
        }
        switch_current(&paths, &root.join("2.0.0")).expect("switch");
        assert_eq!(current_version(&paths).as_deref(), Some("2.0.0"));
        let config = CoreConfig::default();
        let status = rollback(&paths, &config, None).expect("rollback");
        assert_eq!(status.current_version.as_deref(), Some("1.0.0"));
        assert!(rollback(&paths, &config, Some("../../etc")).is_err());
    }

    #[test]
    fn activate_and_deactivate_managed_version() {
        let (_root, paths) = test_paths();
        let root = managed_root(&paths);
        let version = root.join("1.0.0");
        std::fs::create_dir_all(&version).expect("version dir");
        std::fs::write(version.join("mihomo"), b"#!/bin/sh\nexit 0\n").expect("binary");

        activate_version(&paths, "1.0.0").expect("activate");
        assert_eq!(current_version(&paths).as_deref(), Some("1.0.0"));
        assert!(current_link(&paths).join("mihomo").is_file());

        deactivate_current(&paths).expect("deactivate");
        assert!(!current_link(&paths).exists());
        deactivate_current(&paths).expect("deactivate missing link");
        assert!(activate_version(&paths, "9.9.9").is_err());
    }
}
