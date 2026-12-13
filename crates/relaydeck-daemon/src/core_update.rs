use relaydeck_protocol::{
    ApiError, ApiResult, CoreConfig, CoreInstallRequest, CoreKind, CoreRollbackRequest, CoreState,
    CoreUpdateStatus, ErrorCode, TunPermissionStatus, UpdateState,
};

use crate::Daemon;
use crate::core_manager::{self, CoreManagerError};

impl Daemon {
    pub async fn core_update_status(&self) -> CoreUpdateStatus {
        let config = self.raw_config().await;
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
        let _guard = self.core_update_lock.lock().await;
        let config = self.raw_config().await;
        {
            let mut status = self.core_update_status.write().await;
            status.state = UpdateState::Downloading;
            status.error = None;
        }
        match core_manager::install(&self.paths, &config.core, request.version, request.force).await
        {
            Ok(status) => {
                *self.core_update_status.write().await = status.clone();
                self.emit(
                    "core.installed",
                    serde_json::json!({"version": status.current_version}),
                );
                self.restart_core_after_core_change(&config).await?;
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
        let _guard = self.core_update_lock.lock().await;
        let config = self.raw_config().await;
        match core_manager::rollback(&self.paths, &config.core, request.version.as_deref()) {
            Ok(status) => {
                *self.core_update_status.write().await = status.clone();
                self.emit(
                    "core.rolled_back",
                    serde_json::json!({"version": status.current_version}),
                );
                self.restart_core_after_core_change(&config).await?;
                Ok(status)
            }
            Err(error) => Err(core_error(error)),
        }
    }

    pub async fn tun_permission(&self) -> TunPermissionStatus {
        let config = self.raw_config().await;
        core_manager::tun_permission(&self.paths, &config.core)
    }

    pub(crate) async fn ensure_core_available(
        &self,
        config: &relaydeck_protocol::AppConfig,
    ) -> ApiResult<CoreConfig> {
        if config.core.kind != CoreKind::Mihomo {
            return Ok(config.core.clone());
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
    ) -> ApiResult<()> {
        if config.core.kind != CoreKind::Mihomo {
            return Ok(());
        }
        if self.core_status().await.state != CoreState::Running {
            return Ok(());
        }
        let effective = core_manager::effective_core_config(&self.paths, &config.core);
        self.reload_core_with_effective(config, &effective).await?;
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
