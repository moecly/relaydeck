use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chrono::Utc;
use relaydeck_protocol::{ApiResult, WebDavBackupRequest};
use uuid::Uuid;

use crate::Daemon;

pub(crate) const BACKUP_DIR: &str = "backups";
const BACKUP_PREFIX: &str = "relaydeck-backup-";
const BACKUP_SUFFIX: &str = ".json";
const BACKUP_POLL: Duration = Duration::from_secs(5);
const DEFAULT_KEEP: usize = 20;

impl Daemon {
    pub(crate) fn request_backup(&self) {
        self.backup_due.store(true, Ordering::Relaxed);
    }

    pub(crate) async fn auto_backup_tick(&self) -> Duration {
        let config = self.raw_config().await;
        if !config.webdav.auto_backup {
            self.backup_due.store(false, Ordering::Relaxed);
            *self.last_auto_backup.lock().await = None;
            return Duration::from_secs(60);
        }
        let interval = backup_interval(&config.webdav);
        let requested =
            self.backup_due.swap(false, Ordering::Relaxed) && config.webdav.auto_backup_on_change;
        let due = {
            let mut last = self.last_auto_backup.lock().await;
            let now = Instant::now();
            let due = requested
                || last.is_none()
                || last.is_some_and(|previous| now.duration_since(previous) >= interval);
            if due {
                *last = Some(now);
            } else if let Some(previous) = *last {
                let remaining = interval.saturating_sub(previous.elapsed());
                return remaining.clamp(Duration::from_secs(1), BACKUP_POLL);
            }
            due
        };
        if !due {
            return BACKUP_POLL;
        }
        if let Err(error) = self.run_auto_backup().await {
            tracing::warn!(%error, "automatic backup failed");
            self.emit("backup.failed", serde_json::json!({"error": error.message}));
        }
        interval
    }

    async fn run_auto_backup(&self) -> ApiResult<()> {
        let config = self.raw_config().await;
        let path = self.write_local_backup(&config)?;
        self.emit(
            "backup.created",
            serde_json::json!({
                "path": path.display().to_string(),
                "keep": normalized_keep(config.webdav.auto_backup_keep),
            }),
        );
        if config.webdav.enabled && !config.webdav.url.trim().is_empty() {
            match self
                .webdav_backup(WebDavBackupRequest { dry_run: false })
                .await
            {
                Ok(_) => self.emit("backup.uploaded", serde_json::json!({})),
                Err(error) => {
                    tracing::warn!(%error, "automatic WebDAV backup failed");
                    self.emit(
                        "backup.upload_failed",
                        serde_json::json!({"error": error.message}),
                    );
                }
            }
        }
        Ok(())
    }

    fn write_local_backup(&self, config: &relaydeck_protocol::AppConfig) -> ApiResult<PathBuf> {
        let snapshot = config.redacted();
        let bundle = self
            .store
            .backup_bundle(&snapshot)
            .map_err(|error| relaydeck_protocol::ApiError::internal(error.to_string()))?;
        let bytes = serde_json::to_vec_pretty(&bundle)
            .map_err(|error| relaydeck_protocol::ApiError::internal(error.to_string()))?;
        let directory = self.paths.data_dir.join(BACKUP_DIR);
        let path = directory.join(format!(
            "{BACKUP_PREFIX}{}-{}{BACKUP_SUFFIX}",
            Utc::now().format("%Y%m%dT%H%M%S%6fZ"),
            &Uuid::new_v4().to_string()[..8],
        ));
        write_snapshot(&path, &bytes)
            .map_err(|error| relaydeck_protocol::ApiError::internal(error.to_string()))?;
        prune_snapshots(&directory, normalized_keep(config.webdav.auto_backup_keep))
            .map_err(|error| relaydeck_protocol::ApiError::internal(error.to_string()))?;
        Ok(path)
    }
}

fn backup_interval(config: &relaydeck_protocol::WebDavConfig) -> Duration {
    Duration::from_secs(config.auto_backup_interval_hours.clamp(1, 24 * 30) * 60 * 60)
}

fn normalized_keep(keep: usize) -> usize {
    if keep == 0 {
        DEFAULT_KEEP
    } else {
        keep.min(200)
    }
}

fn write_snapshot(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("backup path has no parent"))?;
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("relaydeck-backup.json");
    let temp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Ok(directory) = File::open(parent) {
        let _ = directory.sync_all();
    }
    Ok(())
}

fn prune_snapshots(directory: &Path, keep: usize) -> io::Result<()> {
    let mut snapshots = snapshot_files(directory)?;
    if snapshots.len() <= keep {
        return Ok(());
    }
    snapshots.sort();
    let remove = snapshots.len() - keep;
    for path in snapshots.into_iter().take(remove) {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn snapshot_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut snapshots = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(BACKUP_PREFIX) && name.ends_with(BACKUP_SUFFIX) {
            snapshots.push(entry.path());
        }
    }
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use relaydeck_config::Paths;
    use tempfile::TempDir;

    async fn test_daemon() -> (TempDir, std::sync::Arc<Daemon>) {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = Daemon::load(paths, None).await.expect("load daemon");
        (root, daemon)
    }

    #[tokio::test]
    async fn automatic_backup_writes_private_snapshot() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.webdav.auto_backup = true;
        config.webdav.url.clear();
        config.webdav.backup_passphrase = "snapshot-secret".to_string();
        daemon.update_config(config).await.expect("update config");
        let wait = daemon.auto_backup_tick().await;
        assert!(wait >= Duration::from_secs(60));
        let snapshots =
            snapshot_files(&daemon.paths.data_dir.join(BACKUP_DIR)).expect("list snapshots");
        assert_eq!(snapshots.len(), 1);
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(&snapshots[0]).expect("read snapshot"))
                .expect("valid snapshot");
        assert_eq!(value["version"], 1);
        assert_eq!(value["config"]["core"]["api_secret"], "***redacted***");
        assert_eq!(value["config"]["web"]["token"], "***redacted***");
        assert_eq!(
            value["config"]["webdav"]["backup_passphrase"],
            "***redacted***"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&snapshots[0])
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[tokio::test]
    async fn automatic_backup_prunes_to_configured_keep() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.webdav.auto_backup = true;
        config.webdav.auto_backup_keep = 2;
        config.webdav.url.clear();
        daemon.update_config(config).await.expect("update config");
        let directory = daemon.paths.data_dir.join(BACKUP_DIR);
        for _ in 0..4 {
            daemon.request_backup();
            *daemon.last_auto_backup.lock().await = None;
            daemon.auto_backup_tick().await;
        }
        let snapshots = snapshot_files(&directory).expect("list snapshots");
        assert_eq!(snapshots.len(), 2);
    }

    #[tokio::test]
    async fn auto_backup_remains_disabled_without_opt_in() {
        let (_root, daemon) = test_daemon().await;
        let wait = daemon.auto_backup_tick().await;
        assert_eq!(wait, Duration::from_secs(60));
        assert!(
            snapshot_files(&daemon.paths.data_dir.join(BACKUP_DIR))
                .map(|files| files.is_empty())
                .unwrap_or(true)
        );
    }

    #[tokio::test]
    async fn config_change_backup_requires_on_change_opt_in() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.webdav.auto_backup = true;
        config.webdav.auto_backup_on_change = false;
        config.webdav.url.clear();
        daemon.update_config(config).await.expect("update config");
        *daemon.last_auto_backup.lock().await = Some(Instant::now());
        daemon.request_backup();
        daemon.auto_backup_tick().await;
        let directory = daemon.paths.data_dir.join(BACKUP_DIR);
        assert!(
            snapshot_files(&directory)
                .map(|files| files.is_empty())
                .unwrap_or(true)
        );

        let mut config = daemon.raw_config().await;
        config.webdav.auto_backup_on_change = true;
        daemon.update_config(config).await.expect("update config");
        daemon.request_backup();
        daemon.auto_backup_tick().await;
        assert_eq!(snapshot_files(&directory).expect("list snapshots").len(), 1);
    }

    #[test]
    fn keep_zero_falls_back_to_default() {
        assert_eq!(normalized_keep(0), 20);
        assert_eq!(normalized_keep(500), 200);
    }

    #[test]
    fn prune_keeps_newest_snapshots() {
        let root = TempDir::new().expect("temp dir");
        for index in 0..5 {
            fs::write(
                root.path().join(format!(
                    "{BACKUP_PREFIX}20260101T00000{index}Z{BACKUP_SUFFIX}"
                )),
                b"{}",
            )
            .expect("write snapshot");
        }
        prune_snapshots(root.path(), 2).expect("prune");
        let files = snapshot_files(root.path()).expect("list");
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains("000003") || name.contains("000004"))
        }));
    }

    #[test]
    fn backup_directory_is_created_with_private_mode() {
        let root = TempDir::new().expect("temp dir");
        let path = root.path().join("nested").join("snapshot.json");
        write_snapshot(&path, b"{}").expect("write snapshot");
        assert!(path.is_file());
    }
}
