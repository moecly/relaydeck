use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use relaydeck_protocol::{
    ApiError, ApiResult, CoreState, ErrorCode, GeoConfig, GeoFileInfo, GeoStatus, GeoUpdateResult,
};
use reqwest::Client;
use thiserror::Error;
use tokio_stream::StreamExt;

use crate::Daemon;

const MAX_GEO_BYTES: u64 = 256 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Error)]
pub(crate) enum GeoError {
    #[error("geo I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("geo download request failed: {0}")]
    Network(#[from] reqwest::Error),
    #[error("geo download failed: {0}")]
    Download(String),
    #[error("geo data is disabled")]
    Disabled,
    #[error("no geo backup is available")]
    NoBackup,
}

type Result<T> = std::result::Result<T, GeoError>;

#[derive(Debug, Clone)]
struct GeoAsset {
    name: &'static str,
    url: String,
}

fn assets(config: &GeoConfig) -> Vec<GeoAsset> {
    [
        ("geoip.dat", config.geoip_url.as_str()),
        ("geosite.dat", config.geosite_url.as_str()),
        ("country.mmdb", config.mmdb_url.as_str()),
        ("ASN.mmdb", config.asn_url.as_str()),
    ]
    .into_iter()
    .map(|(name, url)| GeoAsset {
        name,
        url: url.trim().to_string(),
    })
    .collect()
}

pub(crate) fn status(core_home: &Path, config: &GeoConfig) -> GeoStatus {
    let files = assets(config)
        .into_iter()
        .map(|asset| {
            let path = core_home.join(asset.name);
            let metadata = std::fs::metadata(&path).ok();
            GeoFileInfo {
                name: asset.name.to_string(),
                path: path.display().to_string(),
                present: metadata.as_ref().is_some_and(|metadata| metadata.len() > 0),
                size: metadata
                    .as_ref()
                    .map(|metadata| metadata.len())
                    .unwrap_or(0),
                updated_at: metadata
                    .and_then(|metadata| metadata.modified().ok())
                    .map(DateTime::<Utc>::from),
                backup: core_home.join(format!("{}.old", asset.name)).is_file(),
            }
        })
        .collect::<Vec<_>>();
    let all_present = files.iter().all(|file| file.present);
    GeoStatus {
        enabled: config.enabled,
        all_present,
        message: if !config.enabled {
            "geo data is disabled".to_string()
        } else if all_present {
            "geo data is ready".to_string()
        } else {
            "geo data is incomplete; update it from settings".to_string()
        },
        files,
    }
}

pub(crate) async fn update(core_home: &Path, config: &GeoConfig) -> Result<GeoUpdateResult> {
    if !config.enabled {
        return Err(GeoError::Disabled);
    }
    let assets = assets(config);
    if assets.iter().any(|asset| asset.url.is_empty()) {
        return Err(GeoError::Download(
            "all geo URLs must be configured when geo is enabled".into(),
        ));
    }
    std::fs::create_dir_all(core_home)?;
    let staging = core_home.join(format!(".geo-staging-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&staging)?;
    let client = Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent(format!("relaydeck/{}", relaydeck_protocol::DAEMON_VERSION))
        .build()
        .map_err(GeoError::Network)?;
    let result: Result<()> = async {
        for asset in &assets {
            download(&client, asset, &staging.join(asset.name)).await?;
        }
        replace_all(core_home, &assets, &staging)?;
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(GeoUpdateResult {
        status: status(core_home, config),
        updated: assets.iter().map(|asset| asset.name.to_string()).collect(),
    })
}

pub(crate) fn rollback(core_home: &Path, config: &GeoConfig) -> Result<GeoStatus> {
    let assets = assets(config);
    let old_files = assets
        .iter()
        .map(|asset| (asset, core_home.join(format!("{}.old", asset.name))))
        .collect::<Vec<_>>();
    if old_files.iter().any(|(_, old)| !old.is_file()) {
        return Err(GeoError::NoBackup);
    }
    let mut applied = Vec::new();
    for (asset, old) in &old_files {
        let target = core_home.join(asset.name);
        let backup = core_home.join(format!(
            ".geo-rollback-{}-{}",
            asset.name,
            uuid::Uuid::new_v4()
        ));
        if target.exists()
            && let Err(error) = std::fs::rename(&target, &backup)
        {
            restore_rollback(&applied);
            return Err(GeoError::Io(error));
        }
        if let Err(error) = std::fs::rename(old, &target) {
            let _ = std::fs::rename(&backup, &target);
            restore_rollback(&applied);
            return Err(GeoError::Io(error));
        }
        applied.push((target, backup));
    }
    for (_, backup) in &applied {
        let _ = std::fs::remove_file(backup);
    }
    Ok(status(core_home, config))
}

fn restore_rollback(applied: &[(PathBuf, PathBuf)]) {
    for (target, backup) in applied.iter().rev() {
        let _ = std::fs::remove_file(target);
        let _ = std::fs::rename(backup, target);
    }
}

fn replace_all(core_home: &Path, assets: &[GeoAsset], staging: &Path) -> Result<()> {
    let mut applied: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for asset in assets {
        let target = core_home.join(asset.name);
        let old = core_home.join(format!("{}.old", asset.name));
        if old.exists() {
            std::fs::remove_file(&old)?;
        }
        let had_target = target.is_file();
        if had_target && let Err(error) = std::fs::rename(&target, &old) {
            restore_replacements(&applied);
            return Err(GeoError::Io(error));
        }
        if let Err(error) = std::fs::rename(staging.join(asset.name), &target) {
            if had_target {
                let _ = std::fs::rename(&old, &target);
            }
            restore_replacements(&applied);
            return Err(GeoError::Io(error));
        }
        applied.push((target, had_target.then_some(old)));
    }
    Ok(())
}

fn restore_replacements(applied: &[(PathBuf, Option<PathBuf>)]) {
    for (target, old) in applied.iter().rev() {
        let _ = std::fs::remove_file(target);
        if let Some(old) = old {
            let _ = std::fs::rename(old, target);
        }
    }
}

async fn download(client: &Client, asset: &GeoAsset, target: &Path) -> Result<()> {
    let response = client.get(&asset.url).send().await?;
    if !response.status().is_success() {
        return Err(GeoError::Download(format!(
            "{} returned HTTP {}",
            asset.name,
            response.status()
        )));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_GEO_BYTES)
    {
        return Err(GeoError::Download(format!(
            "{} exceeds 256 MiB",
            asset.name
        )));
    }
    let mut file = std::fs::File::create(target)?;
    let mut total = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_GEO_BYTES {
            return Err(GeoError::Download(format!(
                "{} exceeds 256 MiB",
                asset.name
            )));
        }
        file.write_all(&chunk)?;
    }
    file.sync_all()?;
    if total == 0 {
        return Err(GeoError::Download(format!("{} is empty", asset.name)));
    }
    Ok(())
}

impl Daemon {
    pub async fn geo_status(&self) -> GeoStatus {
        let config = self.raw_config().await;
        status(&crate::core_manager::core_home(&self.paths), &config.geo)
    }

    pub async fn update_geo(&self) -> ApiResult<GeoUpdateResult> {
        let _guard = self.geo_lock.lock().await;
        let config = self.raw_config().await;
        if !config.geo.enabled {
            return Err(ApiError::bad_request(
                "enable geo data before downloading it",
            ));
        }
        let core_home = crate::core_manager::core_home(&self.paths);
        let result = update(&core_home, &config.geo).await.map_err(geo_error)?;
        if self.core_status().await.state == CoreState::Running
            && let Err(error) = self.reload_core().await
        {
            if let Err(rollback) = rollback(&core_home, &config.geo) {
                tracing::error!(%rollback, "failed to roll back geo data after reload failure");
            }
            let _ = self.reload_core().await;
            return Err(error);
        }
        self.emit("geo.updated", serde_json::json!({"files": result.updated}));
        Ok(result)
    }

    pub async fn rollback_geo(&self) -> ApiResult<GeoStatus> {
        let _guard = self.geo_lock.lock().await;
        let config = self.raw_config().await;
        let core_home = crate::core_manager::core_home(&self.paths);
        let result = rollback(&core_home, &config.geo).map_err(geo_error)?;
        if self.core_status().await.state == CoreState::Running {
            self.reload_core().await?;
        }
        self.emit("geo.rolled_back", serde_json::json!({}));
        Ok(result)
    }
}

fn geo_error(error: GeoError) -> ApiError {
    let code = match error {
        GeoError::Disabled | GeoError::NoBackup => ErrorCode::BadRequest,
        GeoError::Network(_) | GeoError::Download(_) => ErrorCode::Update,
        GeoError::Io(_) => ErrorCode::Internal,
    };
    ApiError::new(code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::extract::{Path, State};
    use axum::routing::get;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    type FixtureState = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

    fn config(base: &str) -> GeoConfig {
        GeoConfig {
            enabled: true,
            geoip_url: format!("{base}/geoip.dat"),
            geosite_url: format!("{base}/geosite.dat"),
            mmdb_url: format!("{base}/country.mmdb"),
            asn_url: format!("{base}/ASN.mmdb"),
        }
    }

    async fn fixture(State(state): State<FixtureState>, Path(name): Path<String>) -> Vec<u8> {
        state
            .lock()
            .expect("state")
            .get(&name)
            .cloned()
            .unwrap_or_default()
    }

    async fn start_fixture() -> Option<(String, FixtureState)> {
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping geo fixture: {error}");
                return None;
            }
        };
        let address = listener.local_addr().expect("addr");
        let state = Arc::new(Mutex::new(BTreeMap::new()));
        {
            let mut files = state.lock().expect("state");
            for name in ["geoip.dat", "geosite.dat", "country.mmdb", "ASN.mmdb"] {
                files.insert(name.to_string(), format!("v1-{name}").into_bytes());
            }
        }
        let app = Router::new()
            .route("/{name}", get(fixture))
            .with_state(state.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        Some((format!("http://{address}"), state))
    }

    #[tokio::test]
    async fn updates_replaces_and_rolls_back_all_geo_files() {
        let Some((base, state)) = start_fixture().await else {
            return;
        };
        let root = tempfile::tempdir().expect("temp");
        let home = root.path().join("core-home");
        let config = config(&base);
        let result = update(&home, &config).await.expect("update");
        assert!(result.status.all_present);
        assert_eq!(
            std::fs::read(home.join("geoip.dat")).expect("geoip"),
            b"v1-geoip.dat"
        );
        {
            let mut files = state.lock().expect("state");
            files.insert("geoip.dat".into(), b"v2-geoip.dat".to_vec());
        }
        update(&home, &config).await.expect("second update");
        assert_eq!(
            std::fs::read(home.join("geoip.dat")).expect("geoip"),
            b"v2-geoip.dat"
        );
        assert!(home.join("geoip.dat.old").is_file());
        let status = rollback(&home, &config).expect("rollback");
        assert!(status.all_present);
        assert_eq!(
            std::fs::read(home.join("geoip.dat")).expect("geoip"),
            b"v1-geoip.dat"
        );
    }

    #[tokio::test]
    async fn rejects_empty_geo_download_without_replacing_files() {
        let Some((base, state)) = start_fixture().await else {
            return;
        };
        let root = tempfile::tempdir().expect("temp");
        let home = root.path().join("core-home");
        let config = config(&base);
        update(&home, &config).await.expect("initial update");
        {
            let mut files = state.lock().expect("state");
            files.insert("geosite.dat".into(), Vec::new());
        }
        let error = update(&home, &config).await.expect_err("empty file");
        assert!(matches!(error, GeoError::Download(_)));
        assert_eq!(
            std::fs::read(home.join("geosite.dat")).expect("geosite"),
            b"v1-geosite.dat"
        );
    }
}
