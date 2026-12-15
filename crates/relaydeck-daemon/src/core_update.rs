use relaydeck_protocol::{
    ApiError, ApiResult, CoreConfig, CoreInstallRequest, CoreKind, CoreRollbackRequest, CoreState,
    CoreUpdateStatus, ErrorCode, TunPermissionStatus, UpdateState,
};

use crate::Daemon;
use crate::core_manager::{self, CoreManagerError};

impl Daemon {
    pub async fn core_update_status(&self) -> CoreUpdateStatus {
        let config = self.raw_config().await;
        if let Some(service) = &self.core_service {
            let mut status = self.core_update_status.read().await.clone();
            status.managed = false;
            status.channel = config.core.channel.clone();
            status.source = "systemd".to_string();
            status.binary = Some(service.binary.display().to_string());
            return status;
        }
        let previous = self.core_update_status.read().await.clone();
        let status = core_manager::update_status(
            &self.paths,
            &config.core,
            previous.last_checked,
            previous.available_version,
            previous.error,
        )
        .await;
        *self.core_update_status.write().await = status.clone();
        status
    }

    pub async fn check_core_update(&self) -> ApiResult<CoreUpdateStatus> {
        self.reject_managed_core_operation("check")?;
        let _guard = self.core_update_lock.lock().await;
        let config = self.raw_config().await;
        {
            let mut status = self.core_update_status.write().await;
            status.state = UpdateState::Checking;
            status.error = None;
        }
        match core_manager::check_latest_status(&self.paths, &config.core).await {
            Ok(status) => {
                *self.core_update_status.write().await = status.clone();
                self.emit(
                    "core.update_checked",
                    serde_json::json!({
                        "state": format!("{:?}", status.state).to_lowercase(),
                        "available": status.available_version,
                    }),
                );
                Ok(status)
            }
            Err(error) => {
                let mut status = self.core_update_status.write().await;
                status.state = UpdateState::Failed;
                status.error = Some(error.to_string());
                status.last_checked = Some(chrono::Utc::now());
                Err(core_error(error))
            }
        }
    }

    pub async fn install_core(&self, request: CoreInstallRequest) -> ApiResult<CoreUpdateStatus> {
        self.reject_managed_core_operation("install")?;
        let _guard = self.core_update_lock.lock().await;
        let config = self.raw_config().await;
        let previous_version = core_manager::current_version(&self.paths);
        {
            let mut status = self.core_update_status.write().await;
            status.state = UpdateState::Downloading;
            status.error = None;
        }
        match core_manager::install(&self.paths, &config.core, request.version, request.force).await
        {
            Ok(status) => {
                if let Err(error) = self
                    .restart_core_after_core_change(&config, previous_version)
                    .await
                {
                    self.record_core_change_failure(
                        &config.core,
                        &error,
                        status.available_version.clone(),
                    )
                    .await;
                    return Err(error);
                }
                *self.core_update_status.write().await = status.clone();
                self.emit(
                    "core.installed",
                    serde_json::json!({"version": status.current_version}),
                );
                Ok(status)
            }
            Err(error) => {
                let mut status = self.core_update_status.write().await;
                status.state = UpdateState::Failed;
                status.error = Some(error.to_string());
                Err(core_error(error))
            }
        }
    }

    pub async fn rollback_core(&self, request: CoreRollbackRequest) -> ApiResult<CoreUpdateStatus> {
        self.reject_managed_core_operation("rollback")?;
        let _guard = self.core_update_lock.lock().await;
        let config = self.raw_config().await;
        let previous_version = core_manager::current_version(&self.paths);
        match core_manager::rollback(&self.paths, &config.core, request.version.as_deref()) {
            Ok(status) => {
                if let Err(error) = self
                    .restart_core_after_core_change(&config, previous_version)
                    .await
                {
                    self.record_core_change_failure(
                        &config.core,
                        &error,
                        status.available_version.clone(),
                    )
                    .await;
                    return Err(error);
                }
                *self.core_update_status.write().await = status.clone();
                self.emit(
                    "core.rolled_back",
                    serde_json::json!({"version": status.current_version}),
                );
                Ok(status)
            }
            Err(error) => {
                let error = core_error(error);
                self.record_core_change_failure(&config.core, &error, None)
                    .await;
                Err(error)
            }
        }
    }

    pub async fn tun_permission(&self) -> TunPermissionStatus {
        let config = self.raw_config().await;
        match &self.core_service {
            Some(service) => core_manager::tun_permission_for_binary(&service.binary),
            None => core_manager::tun_permission(&self.paths, &config.core),
        }
    }

    pub(crate) async fn ensure_core_available(
        &self,
        config: &relaydeck_protocol::AppConfig,
    ) -> ApiResult<CoreConfig> {
        if config.core.kind != CoreKind::Mihomo {
            return Ok(config.core.clone());
        }
        if let Some(service) = &self.core_service {
            if !service.binary.is_file() {
                return Err(ApiError::new(
                    ErrorCode::Core,
                    format!(
                        "core service binary does not exist: {}",
                        service.binary.display()
                    ),
                ));
            }
            let mut effective = config.core.clone();
            effective.binary = service.binary.display().to_string();
            effective.managed = false;
            return Ok(effective);
        }
        if core_manager::resolve_core(&self.paths, &config.core).is_some() {
            return Ok(core_manager::effective_core_config(
                &self.paths,
                &config.core,
            ));
        }
        if config.core.managed && config.core.auto_install {
            self.install_core(CoreInstallRequest {
                version: None,
                force: false,
            })
            .await?;
            if core_manager::resolve_core(&self.paths, &config.core).is_some() {
                return Ok(core_manager::effective_core_config(
                    &self.paths,
                    &config.core,
                ));
            }
        }
        Err(ApiError::new(
            ErrorCode::Core,
            "mihomo is not installed; install the managed core or set core.binary",
        ))
    }

    async fn restart_core_after_core_change(
        &self,
        config: &relaydeck_protocol::AppConfig,
        previous_version: Option<String>,
    ) -> ApiResult<()> {
        if config.core.kind != CoreKind::Mihomo {
            return Ok(());
        }
        if self.core_status().await.state != CoreState::Running {
            return Ok(());
        }
        let effective = core_manager::effective_core_config(&self.paths, &config.core);
        match self.reload_core_with_effective(config, &effective).await {
            Ok(_) => Ok(()),
            Err(error) => {
                match self
                    .restore_core_version(config, previous_version.as_deref())
                    .await
                {
                    Ok(()) => {
                        tracing::warn!(%error, "restored previous core version after reload failure");
                    }
                    Err(restore) => {
                        tracing::error!(
                            %error,
                            %restore,
                            "failed to restore previous core version after reload failure"
                        );
                    }
                }
                Err(error)
            }
        }
    }

    async fn restore_core_version(
        &self,
        config: &relaydeck_protocol::AppConfig,
        previous_version: Option<&str>,
    ) -> ApiResult<()> {
        match previous_version {
            Some(version) => {
                core_manager::activate_version(&self.paths, version).map_err(core_error)?
            }
            None => core_manager::deactivate_current(&self.paths).map_err(core_error)?,
        }
        let effective = core_manager::effective_core_config(&self.paths, &config.core);
        self.reload_core_with_effective(config, &effective)
            .await
            .map(|_| ())
    }

    async fn record_core_change_failure(
        &self,
        config: &CoreConfig,
        error: &ApiError,
        available_version: Option<String>,
    ) {
        let status = core_manager::update_status(
            &self.paths,
            config,
            Some(chrono::Utc::now()),
            available_version,
            Some(error.message.clone()),
        )
        .await;
        *self.core_update_status.write().await = status;
        self.emit(
            "core.change_failed",
            serde_json::json!({"error": error.message}),
        );
    }

    fn reject_managed_core_operation(&self, operation: &str) -> ApiResult<()> {
        if let Some(service) = &self.core_service {
            return Err(ApiError::new(
                ErrorCode::Core,
                format!(
                    "core {operation} is unavailable because mihomo is managed by systemd unit {}; update the RelayDeck package instead",
                    service.unit
                ),
            ));
        }
        Ok(())
    }
}

fn core_error(error: CoreManagerError) -> ApiError {
    let code = match error {
        CoreManagerError::ManagedDisabled => ErrorCode::BadRequest,
        CoreManagerError::Checksum { .. } | CoreManagerError::Download(_) => ErrorCode::Update,
        CoreManagerError::Io(_) => ErrorCode::Internal,
        CoreManagerError::Network(_)
        | CoreManagerError::Manifest(_)
        | CoreManagerError::NotInstalled => ErrorCode::Core,
    };
    ApiError::new(code, error.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::get;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use relaydeck_config::Paths;
    use relaydeck_protocol::{ProfileCreateRequest, ProfileKind};
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    fn gzip(payload: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(payload).expect("gzip write");
        encoder.finish().expect("gzip finish")
    }

    fn sha256(payload: &[u8]) -> String {
        format!("{:x}", Sha256::digest(payload))
    }

    fn write_executable(path: &std::path::Path, body: &[u8]) {
        std::fs::write(path, body).expect("write script");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
    }

    async fn test_daemon() -> (tempfile::TempDir, Arc<Daemon>) {
        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = Daemon::load(paths, None).await.expect("daemon");
        (root, daemon)
    }

    #[tokio::test]
    async fn restores_previous_core_version_when_reload_fails() {
        let (root, daemon) = test_daemon().await;
        let archive = gzip(b"#!/bin/sh\necho invalid config >&2\nexit 1\n");
        let digest = sha256(&archive);
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping core update fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let archive = Arc::new(archive);
        let app = Router::new()
            .route(
                "/latest",
                get({
                    let digest = digest.clone();
                    move || {
                        let digest = digest.clone();
                        async move {
                            axum::Json(serde_json::json!({
                                "tag_name": "v2.0.0",
                                "assets": [{
                                    "name": "mihomo-linux-amd64-v2.0.0.gz",
                                    "browser_download_url": format!("http://{address}/asset"),
                                    "digest": format!("sha256:{digest}")
                                }]
                            }))
                        }
                    }
                }),
            )
            .route(
                "/asset",
                get({
                    let archive = archive.clone();
                    move || {
                        let archive = archive.clone();
                        async move { (*archive).clone() }
                    }
                }),
            );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let mut config = daemon.raw_config().await;
        config.core.manifest_url = format!("http://{address}/latest");
        config.core.managed = true;
        config.core.binary = "mihomo".into();
        config.core.validate_config = true;
        daemon.update_config(config).await.expect("update config");
        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "core-update".into(),
                kind: ProfileKind::Local,
                url: None,
                content: Some("proxies: []\nrules:\n  - MATCH,DIRECT\n".into()),
                interval_minutes: None,
            })
            .await
            .expect("create profile");
        daemon
            .select_profile(&profile.id)
            .await
            .expect("select profile");

        let old_dir = core_manager::managed_root(&daemon.paths).join("1.0.0");
        std::fs::create_dir_all(&old_dir).expect("old version dir");
        write_executable(
            &old_dir.join("mihomo"),
            b"#!/bin/sh\ncase \" $* \" in *\" -t \"*) exit 0;; esac\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
        );
        std::os::unix::fs::symlink(&old_dir, core_manager::current_link(&daemon.paths))
            .expect("current symlink");

        daemon.start_core().await.expect("start old core");
        let error = daemon
            .install_core(CoreInstallRequest {
                version: None,
                force: false,
            })
            .await
            .expect_err("new core must fail validation");
        assert!(error.message.contains("mihomo -t"));
        assert_eq!(
            core_manager::current_version(&daemon.paths).as_deref(),
            Some("1.0.0")
        );
        let status = daemon.core_update_status().await;
        assert_eq!(status.state, UpdateState::Failed);
        assert_eq!(status.current_version.as_deref(), Some("1.0.0"));
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        let binary = daemon.core_status().await.binary.expect("core binary");
        assert!(binary.ends_with("1.0.0/mihomo"));

        let _ = daemon.stop_core().await;
        server.abort();
        drop(root);
    }
}
