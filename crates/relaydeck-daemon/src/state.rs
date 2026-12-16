use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use relaydeck_config::{
    ConfigStore, Paths, RenderInputs, normalize_subscription_url, render_mihomo_config,
};
use relaydeck_core::{CoreEngine, MihomoServiceOptions, create_engine_with_service};
use relaydeck_helper::{HelperClient, HelperRequest};
use relaydeck_protocol::{
    ApiError, ApiResult, AppConfig, ApplyReport, ConfigEffect, ConfigEffectKind,
    ConfigUpdateResult, CoreKind, CoreState, CoreStatus, CoreUpdateStatus, DaemonStatus, Event,
    OnboardingStatus, OnboardingStep, PingResult, ProfileContent, ProfileCreateRequest,
    ProfileKind, ProfileUpdateRequest, ProxyControlState, ProxyControlsStatus, RenderRequest,
    RenderResult, Rule, RulesUpdateRequest, RuntimeConnection, SystemProxyConfig, SystemProxyMode,
    SystemProxyUpdateRequest, TunConfig, TunUpdateRequest, UpdateState, UpdateStatus,
    WebRuntimeStatus,
};
use tokio::sync::{Mutex, RwLock, broadcast, watch};
use uuid::Uuid;

use crate::auth::AuthStore;
use crate::server;

pub struct Daemon {
    pub(crate) paths: Paths,
    pub(crate) store: ConfigStore,
    pub(crate) auth: AuthStore,
    pub(crate) config: RwLock<AppConfig>,
    pub(crate) core: Mutex<Box<dyn CoreEngine>>,
    pub(crate) core_service: Option<MihomoServiceOptions>,
    pub(crate) events: broadcast::Sender<Event>,
    pub(crate) event_sequence: AtomicU64,
    pub(crate) started_at: Instant,
    pub(crate) shutdown: watch::Sender<bool>,
    pub(crate) update_status: RwLock<UpdateStatus>,
    pub(crate) update_lock: Mutex<()>,
    pub(crate) core_update_status: RwLock<CoreUpdateStatus>,
    pub(crate) core_update_lock: Mutex<()>,
    pub(crate) tun_lock: Mutex<()>,
    pub(crate) restart_state: Mutex<RestartState>,
    pub(crate) backup_due: AtomicBool,
    pub(crate) last_auto_backup: Mutex<Option<Instant>>,
    pub(crate) pac_url: RwLock<Option<String>>,
    pub(crate) guard_lock: Mutex<()>,
    pub(crate) last_apply: RwLock<Option<ApplyReport>>,
    pub(crate) connections: Mutex<ConnectionTracker>,
    pub(crate) geo_lock: Mutex<()>,
    pub(crate) proxy_controls: RwLock<ProxyControlRuntime>,
    pub(crate) web_dist: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub(crate) struct ProxyControlRuntime {
    pub(crate) system_proxy_applied: bool,
    pub(crate) system_proxy_error: Option<String>,
    pub(crate) tun_applied: bool,
    pub(crate) tun_error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct RestartState {
    pub(crate) failures: u32,
    pub(crate) next_attempt: Option<Instant>,
    pub(crate) started_at: Option<Instant>,
    pub(crate) last_error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ConnectionTracker {
    pub(crate) known: BTreeMap<String, RuntimeConnection>,
    pub(crate) closed: VecDeque<RuntimeConnection>,
}

impl ConnectionTracker {
    pub(crate) fn observe(&mut self, current: &[RuntimeConnection]) -> Vec<RuntimeConnection> {
        let current_ids = current
            .iter()
            .map(|connection| connection.id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let mut newly_closed = self
            .known
            .iter()
            .filter(|(id, _)| !current_ids.contains(*id))
            .map(|(_, connection)| connection.clone())
            .collect::<Vec<_>>();
        newly_closed.sort_by(|left, right| right.start.cmp(&left.start));
        for connection in newly_closed {
            self.closed.push_front(connection);
        }
        while self.closed.len() > 200 {
            self.closed.pop_back();
        }
        self.known = current
            .iter()
            .map(|connection| (connection.id.clone(), connection.clone()))
            .collect();
        self.closed.iter().cloned().collect()
    }
}

impl Daemon {
    pub async fn load(paths: Paths, web_dist: Option<PathBuf>) -> anyhow::Result<Arc<Self>> {
        Self::load_with_core_service(paths, web_dist, None).await
    }

    pub async fn load_with_core_service(
        paths: Paths,
        web_dist: Option<PathBuf>,
        core_service: Option<MihomoServiceOptions>,
    ) -> anyhow::Result<Arc<Self>> {
        paths.ensure()?;
        let store = ConfigStore::new(paths.clone());
        let mut config = store.load_or_create()?;
        let mut changed = false;
        if config.core.api_secret.is_empty() {
            config.core.api_secret = Uuid::new_v4().to_string();
            changed = true;
        }
        if changed {
            store.save(&config)?;
        }
        let (events, _) = broadcast::channel(256);
        let (shutdown, _) = watch::channel(false);
        let core_kind = config.core.kind;
        let proxy_controls = ProxyControlRuntime {
            system_proxy_applied: !config.system_proxy.enabled,
            system_proxy_error: None,
            tun_applied: !config.tun.enabled,
            tun_error: None,
        };
        let core_update = match &core_service {
            Some(service) => CoreUpdateStatus {
                managed: false,
                channel: config.core.channel.clone(),
                source: "systemd".to_string(),
                binary: Some(service.binary.display().to_string()),
                ..CoreUpdateStatus::default()
            },
            None => CoreUpdateStatus {
                managed: config.core.managed,
                channel: config.core.channel.clone(),
                source: crate::core_manager::resolve_core(&paths, &config.core)
                    .map(|value| value.source.label().to_string())
                    .unwrap_or_else(|| "missing".to_string()),
                binary: crate::core_manager::resolve_core(&paths, &config.core)
                    .map(|value| value.binary.display().to_string()),
                current_version: crate::core_manager::current_version(&paths),
                versions: crate::core_manager::installed_versions(&paths),
                ..CoreUpdateStatus::default()
            },
        };
        let daemon = Arc::new(Self {
            auth: AuthStore::load(paths.auth_file.clone())?,
            paths,
            store,
            config: RwLock::new(config),
            core: Mutex::new(create_engine_with_service(core_kind, core_service.as_ref())),
            core_service,
            events,
            event_sequence: AtomicU64::new(1),
            started_at: Instant::now(),
            shutdown,
            update_status: RwLock::new(UpdateStatus::default()),
            update_lock: Mutex::new(()),
            core_update_status: RwLock::new(core_update),
            core_update_lock: Mutex::new(()),
            tun_lock: Mutex::new(()),
            restart_state: Mutex::new(RestartState::default()),
            backup_due: AtomicBool::new(false),
            last_auto_backup: Mutex::new(None),
            pac_url: RwLock::new(None),
            guard_lock: Mutex::new(()),
            last_apply: RwLock::new(None),
            connections: Mutex::new(ConnectionTracker::default()),
            geo_lock: Mutex::new(()),
            proxy_controls: RwLock::new(proxy_controls),
            web_dist,
        });
        daemon.emit(
            "daemon.started",
            serde_json::json!({"version": relaydeck_protocol::DAEMON_VERSION}),
        );
        Ok(daemon)
    }

    pub async fn start_auto(&self) {
        let (auto_start, proxy, tun_enabled, kind, has_profile) = {
            let config = self.config.read().await;
            (
                config.core.auto_start,
                config.system_proxy.clone(),
                config.tun.enabled,
                config.core.kind,
                config.selected_profile().is_some(),
            )
        };
        let needs_core = has_profile && (auto_start || proxy.enabled || tun_enabled);
        if needs_core {
            let available = {
                let config = self.config.read().await;
                kind == CoreKind::Fake
                    || self.core_service.is_some()
                    || crate::core_manager::resolve_core(&self.paths, &config.core).is_some()
            };
            if available {
                if let Err(error) = self.start_core().await {
                    tracing::warn!(%error, "automatic core start failed");
                    self.emit(
                        "core.start_failed",
                        serde_json::json!({"error": error.message}),
                    );
                    if tun_enabled {
                        self.set_tun_state(false, Some(error.message.clone())).await;
                    }
                }
            } else {
                self.emit(
                    "core.install_required",
                    serde_json::json!({
                        "message": "managed mihomo is not installed; open settings or run core.install"
                    }),
                );
                if tun_enabled {
                    self.set_tun_state(false, Some("managed mihomo is not installed".to_string()))
                        .await;
                }
            }
        }
        if proxy.enabled {
            match self.apply_system_proxy_config(&proxy).await {
                Ok(()) => self.set_system_proxy_state(true, None).await,
                Err(error) => {
                    tracing::warn!(%error, "failed to reapply system proxy on startup");
                    self.set_system_proxy_state(false, Some(error.message.clone()))
                        .await;
                    self.emit(
                        "system_proxy.reapply_failed",
                        serde_json::json!({"error": error.message}),
                    );
                }
            }
        }
    }

    pub async fn start_pac_server(self: &Arc<Self>) -> anyhow::Result<()> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let url = format!("http://127.0.0.1:{}/pac", address.port());
        *self.pac_url.write().await = Some(url.clone());
        let app = server::pac_router(self.clone());
        let mut shutdown = self.shutdown_receiver();
        tokio::spawn(async move {
            let result = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    while !*shutdown.borrow() && shutdown.changed().await.is_ok() {}
                })
                .await;
            if let Err(error) = result {
                tracing::warn!(%error, "PAC server failed");
            }
        });
        self.emit("system_proxy.pac_ready", serde_json::json!({"url": url}));
        Ok(())
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown.send(true);
    }

    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    pub async fn shutdown(&self) {
        let _ = self.stop_core().await;
        if let Err(error) = self.auth.flush().await {
            tracing::warn!(%error, "failed to flush auth store during shutdown");
        }
        self.emit("daemon.stopping", serde_json::json!({}));
        self.request_shutdown();
    }

    pub async fn ping(&self) -> PingResult {
        PingResult::new(std::process::id(), self.started_at.elapsed().as_secs())
    }

    pub(crate) async fn record_apply(
        &self,
        operation: &str,
        effects: Vec<ConfigEffect>,
        applied: Vec<String>,
        restart_required: Vec<String>,
    ) {
        *self.last_apply.write().await = Some(ApplyReport {
            operation: operation.to_string(),
            effects,
            applied,
            restart_required,
            at: Utc::now(),
        });
    }

    async fn rollback_config(&self, previous: &AppConfig, core_was_running: bool) {
        *self.config.write().await = previous.clone();
        if let Err(error) = self.store.save(previous) {
            tracing::error!(%error, "failed to persist previous config after apply failure");
        }
        if core_was_running && let Err(error) = self.reload_core().await {
            tracing::error!(%error, "failed to restore previous core after apply failure");
        }
    }

    pub async fn status(&self) -> DaemonStatus {
        let config = self.raw_config().await;
        let mut core = self.core.lock().await;
        let mut core_status = core.status().await;
        self.enrich_core_status(&config, &mut core_status);
        let onboarding = onboarding_status(
            &self.paths,
            &self.store,
            &config,
            self.core_service_available(),
        );
        let web = WebRuntimeStatus {
            enabled: config.web.enabled,
            bind: config.web.bind.clone(),
            port: config.web.port,
            url: format!("http://{}:{}", config.web.bind, config.web.port),
        };
        let last_apply = self.last_apply.read().await.clone();
        DaemonStatus {
            daemon_version: relaydeck_protocol::DAEMON_VERSION.to_string(),
            protocol: relaydeck_protocol::PROTOCOL_VERSION,
            pid: std::process::id(),
            uptime_secs: self.started_at.elapsed().as_secs(),
            config_path: self.paths.config_file.display().to_string(),
            data_dir: self.paths.data_dir.display().to_string(),
            socket_path: self.paths.socket_path.display().to_string(),
            web,
            core: core_status,
            profile_count: config.profiles.len(),
            active_profile: config.active_profile.clone(),
            last_error: None,
            last_apply,
            onboarding,
        }
    }

    pub async fn config_redacted(&self) -> AppConfig {
        self.config.read().await.redacted()
    }

    pub async fn raw_config(&self) -> AppConfig {
        self.config.read().await.clone()
    }

    pub async fn update_config(&self, incoming: AppConfig) -> ApiResult<ConfigUpdateResult> {
        let mut current = self.config.write().await;
        let previous = current.clone();
        let mut incoming = incoming;
        incoming.preserve_local_secrets(&current);
        let active_valid = incoming
            .active_profile
            .as_ref()
            .is_some_and(|id| incoming.profiles.iter().any(|profile| &profile.id == id));
        if !active_valid {
            incoming.active_profile = incoming
                .profiles
                .iter()
                .find(|profile| profile.selected)
                .or_else(|| incoming.profiles.first())
                .map(|profile| profile.id.clone());
        }
        if !matches!(incoming.network.mode.as_str(), "rule" | "global" | "direct") {
            return Err(ApiError::bad_request(format!(
                "unsupported network.mode: {}; expected rule, global or direct",
                incoming.network.mode
            )));
        }
        if !matches!(
            incoming.network.log_level.as_str(),
            "silent" | "error" | "warning" | "info" | "debug"
        ) {
            return Err(ApiError::bad_request(format!(
                "unsupported network.log_level: {}; expected silent, error, warning, info or debug",
                incoming.network.log_level
            )));
        }
        if incoming.tun != current.tun {
            return Err(ApiError::bad_request(
                "TUN changes must use tun.update so helper verification and rollback run",
            ));
        }
        if incoming.system_proxy != current.system_proxy {
            return Err(ApiError::bad_request(
                "system proxy changes must use system_proxy.update so the helper applies them",
            ));
        }
        if incoming.dns.enabled || incoming.tun.enabled {
            relaydeck_config::validate_dns_fields(&incoming.dns)
                .map_err(|error| ApiError::bad_request(error.to_string()))?;
        }
        relaydeck_config::validate_geo(&incoming.geo)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let mut effects = Vec::new();
        let mut applied = vec!["config.saved".to_string()];
        let mut restart_required = Vec::new();
        if incoming.web.bind != current.web.bind {
            effects.push(ConfigEffect {
                field: "web.bind".to_string(),
                effect: ConfigEffectKind::DaemonRestart,
            });
            restart_required.push("web.bind".to_string());
        }
        if incoming.web.port != current.web.port {
            effects.push(ConfigEffect {
                field: "web.port".to_string(),
                effect: ConfigEffectKind::DaemonRestart,
            });
            restart_required.push("web.port".to_string());
        }
        if incoming.web.enabled != current.web.enabled {
            effects.push(ConfigEffect {
                field: "web.enabled".to_string(),
                effect: ConfigEffectKind::DaemonRestart,
            });
            restart_required.push("web.enabled".to_string());
        }
        if incoming.web.allowed_origins != current.web.allowed_origins {
            effects.push(ConfigEffect {
                field: "web.allowed_origins".to_string(),
                effect: ConfigEffectKind::Immediate,
            });
            applied.push("web.allowed_origins".to_string());
        }
        if incoming.webdav != current.webdav {
            effects.push(ConfigEffect {
                field: "webdav".to_string(),
                effect: ConfigEffectKind::Immediate,
            });
            applied.push("webdav.config".to_string());
        }
        if incoming.updates != current.updates {
            effects.push(ConfigEffect {
                field: "updates".to_string(),
                effect: ConfigEffectKind::Immediate,
            });
            applied.push("updates.scheduler".to_string());
        }
        self.store
            .save(&incoming)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let core_changed = current.core.kind != incoming.core.kind;
        let core_process_changed = core_process_changed(&current, &incoming);
        let apply_needed = core_reload_relevant(&current) != core_reload_relevant(&incoming);
        let core_policy_changed =
            !core_changed && !core_process_changed && current.core != incoming.core;
        *current = incoming.clone();
        drop(current);
        let core_was_running = self.core_status().await.state == CoreState::Running;
        if core_changed {
            let _ = self.replace_engine(incoming.core.kind).await;
            effects.push(ConfigEffect {
                field: "core.kind".to_string(),
                effect: ConfigEffectKind::CoreRestart,
            });
            if core_was_running {
                if let Err(error) = self.start_core().await {
                    *self.config.write().await = previous.clone();
                    if let Err(rollback) = self.store.save(&previous) {
                        tracing::error!(
                            %rollback,
                            "failed to persist previous config after core switch failure"
                        );
                    }
                    self.replace_engine(previous.core.kind).await;
                    if let Err(rollback) = self.start_core().await {
                        tracing::error!(
                            %rollback,
                            "failed to restart previous core after core switch failure"
                        );
                    }
                    self.emit(
                        "config.apply_failed",
                        serde_json::json!({"error": error.message}),
                    );
                    return Err(error);
                }
                applied.push("core.restarted".to_string());
            } else {
                applied.push("core.engine_replaced".to_string());
            }
        } else if core_process_changed {
            effects.push(ConfigEffect {
                field: "core.process".to_string(),
                effect: ConfigEffectKind::CoreRestart,
            });
            if self.core_status().await.state == CoreState::Running {
                if let Err(error) = self.reload_core().await {
                    self.rollback_config(&previous, core_was_running).await;
                    self.emit(
                        "config.apply_failed",
                        serde_json::json!({"error": error.message}),
                    );
                    return Err(error);
                }
                applied.push("core.restarted".to_string());
            } else {
                applied.push("core.next_start".to_string());
            }
        } else if apply_needed {
            match self.apply_runtime_config_mode().await {
                Ok(mode) => {
                    effects.push(ConfigEffect {
                        field: "core/network/rules/profile".to_string(),
                        effect: ConfigEffectKind::CoreReload,
                    });
                    applied.push(mode);
                }
                Err(error) => {
                    self.rollback_config(&previous, core_was_running).await;
                    self.emit(
                        "config.apply_failed",
                        serde_json::json!({"error": error.message}),
                    );
                    return Err(error);
                }
            }
        } else if core_policy_changed {
            effects.push(ConfigEffect {
                field: "core.policy".to_string(),
                effect: ConfigEffectKind::Immediate,
            });
            applied.push("core.policy".to_string());
        }
        self.emit(
            "config.updated",
            serde_json::json!({"version": incoming.version}),
        );
        self.request_backup();
        self.record_apply(
            "config.update",
            effects.clone(),
            applied.clone(),
            restart_required.clone(),
        )
        .await;
        Ok(ConfigUpdateResult {
            config: incoming.redacted(),
            effects,
            applied,
            restart_required,
        })
    }

    pub async fn render(&self, request: RenderRequest) -> ApiResult<RenderResult> {
        let config = self.config.read().await.clone();
        self.render_with_config(&config, request.profile_id.as_deref())
    }

    pub(crate) fn render_with_config(
        &self,
        config: &AppConfig,
        profile_id: Option<&str>,
    ) -> ApiResult<RenderResult> {
        let profile = match profile_id {
            Some(id) => config
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .cloned()
                .ok_or_else(|| ApiError::not_found(format!("profile {id}")))?,
            None => config.selected_profile().cloned().ok_or_else(|| {
                ApiError::bad_request("no active profile is selected; import a subscription first")
            })?,
        };
        if matches!(profile.kind, ProfileKind::Merge | ProfileKind::Script) {
            return Err(ApiError::bad_request(
                "select a base profile, not the Merge or Script helper profile",
            ));
        }
        let base_file = profile
            .file
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("profile has no file"))?;
        let base_yaml = self
            .store
            .read_profile(base_file)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let merge_yaml = config
            .merge_profile()
            .and_then(|profile| profile.file.as_deref())
            .and_then(|file| self.store.read_profile(file).ok())
            .unwrap_or_else(|| "{}\n".to_string());
        let script = config
            .script_profile()
            .and_then(|profile| profile.file.as_deref())
            .and_then(|file| self.store.read_profile(file).ok())
            .unwrap_or_default();
        let rendered = render_mihomo_config(&RenderInputs {
            app: config.clone(),
            profile: profile.clone(),
            base_yaml,
            merge_yaml,
            script,
        })
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
        Ok(RenderResult {
            profile_id: profile.id,
            profile_name: profile.name,
            yaml: rendered.yaml,
            warnings: rendered.warnings,
        })
    }

    pub async fn start_core(&self) -> ApiResult<CoreStatus> {
        let config = self.config.read().await.clone();
        self.start_core_with_config(&config).await
    }

    pub(crate) async fn start_core_with_config(&self, config: &AppConfig) -> ApiResult<CoreStatus> {
        let effective = self.ensure_core_available(config).await?;
        let rendered = self.render_with_config(config, None)?;
        let mut validate_config = (*config).clone();
        validate_config.core = effective.clone();
        self.validate_rendered_config(&rendered.yaml, &validate_config)
            .await?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let mut core = self.core.lock().await;
        let result = core.start(&self.paths.runtime_config, &effective).await;
        drop(core);
        match result {
            Ok(status) => {
                {
                    let mut restart = self.restart_state.lock().await;
                    *restart = RestartState::default();
                }
                if config.tun.enabled {
                    match self
                        .call_helper(HelperRequest::Tun {
                            enabled: true,
                            config: config.tun.clone(),
                        })
                        .await
                    {
                        Ok(()) => self.set_tun_state(true, None).await,
                        Err(error) => {
                            if let Err(stop_error) = self.stop_core().await {
                                tracing::warn!(
                                    %stop_error,
                                    "failed to stop core after TUN verification failure"
                                );
                            }
                            self.set_tun_state(false, Some(error.message.clone())).await;
                            self.emit(
                                "core.start_failed",
                                serde_json::json!({"error": error.message}),
                            );
                            return Err(error);
                        }
                    }
                }
                self.replay_proxy_selections().await;
                self.emit("core.started", serde_json::json!({"status": status}));
                Ok(status)
            }
            Err(error) => {
                let error = ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string());
                self.emit(
                    "core.start_failed",
                    serde_json::json!({"error": error.message}),
                );
                Err(error)
            }
        }
    }

    pub async fn stop_core(&self) -> ApiResult<CoreStatus> {
        let mut core = self.core.lock().await;
        let status = core.stop().await.map_err(|error| {
            ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
        })?;
        drop(core);
        self.emit("core.stopped", serde_json::json!({"status": status}));
        Ok(status)
    }

    pub async fn reload_core(&self) -> ApiResult<CoreStatus> {
        let config = self.config.read().await.clone();
        let effective = self.ensure_core_available(&config).await?;
        self.reload_core_with_effective(&config, &effective).await
    }

    pub(crate) async fn reload_core_with_effective(
        &self,
        config: &AppConfig,
        effective: &relaydeck_protocol::CoreConfig,
    ) -> ApiResult<CoreStatus> {
        let rendered = self
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await?;
        let mut validate_config = config.clone();
        validate_config.core = effective.clone();
        self.validate_rendered_config(&rendered.yaml, &validate_config)
            .await?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let mut core = self.core.lock().await;
        let status = core
            .reload(&self.paths.runtime_config, effective)
            .await
            .map_err(|error| {
                ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
            })?;
        drop(core);
        self.replay_proxy_selections().await;
        self.emit("core.reloaded", serde_json::json!({"status": status}));
        Ok(status)
    }

    pub(crate) async fn apply_runtime_config(&self) -> ApiResult<()> {
        self.apply_runtime_config_mode().await.map(|_| ())
    }

    async fn apply_runtime_config_mode(&self) -> ApiResult<String> {
        if self.core_status().await.state != CoreState::Running {
            return Ok("core.next_start".to_string());
        }
        let config = self.raw_config().await;
        let effective = self.ensure_core_available(&config).await?;
        let rendered = self
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await?;
        let mut validate_config = config.clone();
        validate_config.core = effective;
        self.validate_rendered_config(&rendered.yaml, &validate_config)
            .await?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        match self.runtime_client(&config) {
            Ok(client) => match client
                .reload_config(&self.paths.runtime_config.display().to_string())
                .await
            {
                Ok(()) => {
                    self.replay_proxy_selections().await;
                    self.emit("config.applied", serde_json::json!({"mode": "reload"}));
                    return Ok("core.reload".to_string());
                }
                Err(error) => {
                    tracing::warn!(%error, "mihomo rejected runtime config; restarting core");
                }
            },
            Err(error) => {
                tracing::debug!(%error, "runtime controller unavailable; restarting core");
            }
        }
        let status = self.reload_core().await?;
        self.emit(
            "config.applied",
            serde_json::json!({"mode": "restart", "status": status}),
        );
        Ok("core.restart".to_string())
    }

    pub(crate) async fn validate_rendered_config(
        &self,
        yaml: &str,
        config: &AppConfig,
    ) -> ApiResult<()> {
        if config.core.kind != CoreKind::Mihomo || !config.core.validate_config {
            return Ok(());
        }
        let path = self
            .paths
            .runtime_config
            .with_file_name(format!("config.validate-{}.yaml", uuid::Uuid::new_v4()));
        std::fs::write(&path, yaml).map_err(|error| {
            ApiError::internal(format!("cannot write validation config: {error}"))
        })?;
        let result = {
            let mut core = self.core.lock().await;
            core.validate(&path, &config.core).await
        };
        let _ = std::fs::remove_file(&path);
        result.map_err(|error| {
            self.emit(
                "core.config_rejected",
                serde_json::json!({"error": error.to_string()}),
            );
            ApiError::bad_request(error.to_string())
        })
    }

    pub(crate) async fn apply_runtime_config_with_effect(&self) -> ApiResult<String> {
        self.apply_runtime_config_mode().await
    }

    pub async fn core_status(&self) -> CoreStatus {
        let config = self.raw_config().await;
        let mut core = self.core.lock().await;
        let mut status = core.status().await;
        self.enrich_core_status(&config, &mut status);
        status
    }

    pub async fn replace_engine(&self, kind: CoreKind) -> bool {
        let mut core = self.core.lock().await;
        let was_running = core.status().await.state == CoreState::Running;
        let _ = core.stop().await;
        *core = create_engine_with_service(kind, self.core_service.as_ref());
        was_running
    }

    pub(crate) fn core_service_available(&self) -> bool {
        self.core_service
            .as_ref()
            .is_some_and(|service| service.binary.is_file())
    }

    fn enrich_core_status(&self, config: &AppConfig, status: &mut CoreStatus) {
        if let Some(service) = &self.core_service {
            status.binary = Some(service.binary.display().to_string());
            status.managed = false;
            status.channel = config.core.channel.clone();
        } else {
            crate::core_manager::enrich_status(&self.paths, &config.core, status);
        }
    }

    pub async fn list_profiles(&self) -> Vec<relaydeck_protocol::Profile> {
        self.config.read().await.profiles.clone()
    }

    pub async fn create_profile(
        &self,
        request: ProfileCreateRequest,
    ) -> ApiResult<relaydeck_protocol::Profile> {
        if matches!(request.kind, ProfileKind::Merge | ProfileKind::Script) {
            return Err(ApiError::bad_request(
                "only local and subscription profiles can be created",
            ));
        }
        if request.name.trim().is_empty() {
            return Err(ApiError::bad_request("profile name must not be empty"));
        }
        if matches!(request.kind, ProfileKind::Subscription)
            && request
                .url
                .as_deref()
                .is_none_or(|url| url.trim().is_empty())
        {
            return Err(ApiError::bad_request("subscription profile requires a URL"));
        }
        if request.interval_minutes == Some(0) {
            return Err(ApiError::bad_request(
                "profile interval must be greater than zero",
            ));
        }
        let subscription_url = request.url.as_deref().map(normalize_subscription_url);
        let extension = match request.kind {
            ProfileKind::Subscription => "yaml",
            _ => "yaml",
        };
        let slug = slugify(&request.name);
        let file = format!("{slug}-{}.{}", &Uuid::new_v4().to_string()[..8], extension);
        let mut profile = match request.kind {
            ProfileKind::Subscription => relaydeck_protocol::Profile::subscription(
                request.name,
                subscription_url.unwrap_or_default(),
                file.clone(),
            ),
            _ => relaydeck_protocol::Profile::local(request.name, file.clone()),
        };
        if let Some(interval) = request.interval_minutes {
            profile.interval_minutes = interval;
        }
        let content = request
            .content
            .unwrap_or_else(|| "proxies: []\n".to_string());
        self.store
            .write_profile(&file, &content)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let mut config = self.config.write().await;
        config.profiles.push(profile.clone());
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        self.emit("profile.created", serde_json::json!({"id": profile.id}));
        Ok(profile)
    }

    pub async fn update_profile(
        &self,
        request: ProfileUpdateRequest,
    ) -> ApiResult<relaydeck_protocol::Profile> {
        let mut config = self.config.write().await;
        let profile = config
            .profiles
            .iter_mut()
            .find(|profile| profile.id == request.id)
            .ok_or_else(|| ApiError::not_found(format!("profile {}", request.id)))?;
        if let Some(name) = request.name {
            if name.trim().is_empty() {
                return Err(ApiError::bad_request("profile name must not be empty"));
            }
            profile.name = name;
        }
        if let Some(url) = request.url {
            if matches!(profile.kind, ProfileKind::Subscription) && url.trim().is_empty() {
                return Err(ApiError::bad_request("subscription profile requires a URL"));
            }
            profile.url = Some(if profile.kind == ProfileKind::Subscription {
                normalize_subscription_url(&url)
            } else {
                url
            });
        }
        if let Some(interval) = request.interval_minutes {
            if interval == 0 {
                return Err(ApiError::bad_request(
                    "profile interval must be greater than zero",
                ));
            }
            profile.interval_minutes = interval;
        }
        if let Some(auto_update) = request.auto_update {
            profile.auto_update = auto_update;
        }
        let updated = profile.clone();
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        Ok(updated)
    }

    pub async fn delete_profile(&self, id: &str) -> ApiResult<()> {
        let mut config = self.config.write().await;
        let index = config
            .profiles
            .iter()
            .position(|profile| profile.id == id)
            .ok_or_else(|| ApiError::not_found(format!("profile {id}")))?;
        let profile = &config.profiles[index];
        if profile.selected {
            return Err(ApiError::bad_request("cannot delete the selected profile"));
        }
        if matches!(profile.kind, ProfileKind::Merge | ProfileKind::Script) {
            return Err(ApiError::bad_request(
                "cannot delete Merge or Script profile",
            ));
        }
        let file = profile.file.clone();
        config.profiles.remove(index);
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        if let Some(file) = file {
            let _ = self.store.delete_profile(&file);
        }
        self.emit("profile.deleted", serde_json::json!({"id": id}));
        Ok(())
    }

    pub async fn select_profile(&self, id: &str) -> ApiResult<()> {
        let mut config = self.config.write().await;
        if !config.select_profile(id) {
            return Err(ApiError::not_found(format!("profile {id}")));
        }
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        drop(config);
        let applied = self.apply_runtime_config_with_effect().await?;
        self.request_backup();
        self.emit("profile.selected", serde_json::json!({"id": id}));
        self.record_apply(
            "profile.select",
            vec![ConfigEffect {
                field: "active_profile".to_string(),
                effect: ConfigEffectKind::CoreReload,
            }],
            vec![applied],
            Vec::new(),
        )
        .await;
        Ok(())
    }

    pub async fn profile_content(&self, id: &str) -> ApiResult<ProfileContent> {
        let config = self.config.read().await;
        let profile = config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| ApiError::not_found(format!("profile {id}")))?;
        let file = profile
            .file
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("profile has no file"))?;
        let content = self
            .store
            .read_profile(file)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        Ok(ProfileContent {
            id: id.to_string(),
            content,
        })
    }

    pub async fn update_profile_content(
        &self,
        id: &str,
        content: String,
    ) -> ApiResult<ProfileContent> {
        let config = self.config.read().await;
        let active = config.selected_profile().is_some_and(|p| p.id == id);
        let profile = config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| ApiError::not_found(format!("profile {id}")))?;
        let file = profile
            .file
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("profile has no file"))?;
        if content.len() > 10 * 1024 * 1024 {
            return Err(ApiError::bad_request("profile content exceeds 10 MiB"));
        }
        self.store
            .write_profile(file, &content)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        drop(config);
        let applied = if active {
            vec![self.apply_runtime_config_with_effect().await?]
        } else {
            vec!["profile.content".to_string()]
        };
        self.request_backup();
        self.emit("profile.content_updated", serde_json::json!({"id": id}));
        self.record_apply(
            "profile.content.update",
            vec![ConfigEffect {
                field: "profile.content".to_string(),
                effect: if active {
                    ConfigEffectKind::CoreReload
                } else {
                    ConfigEffectKind::Immediate
                },
            }],
            applied,
            Vec::new(),
        )
        .await;
        Ok(ProfileContent {
            id: id.to_string(),
            content,
        })
    }

    pub async fn get_rules(&self) -> Vec<Rule> {
        self.config.read().await.rules.rules.clone()
    }

    pub async fn update_rules(&self, request: RulesUpdateRequest) -> ApiResult<Vec<Rule>> {
        if request
            .rules
            .iter()
            .chain(&request.prepend)
            .chain(&request.append)
            .any(|rule| rule.value.trim().is_empty())
        {
            return Err(ApiError::bad_request("rule value must not be empty"));
        }
        if request.delete.iter().any(|value| value.trim().is_empty()) {
            return Err(ApiError::bad_request(
                "deleted rule value must not be empty",
            ));
        }
        let mut config = self.config.write().await;
        config.rules.rules = request.rules.clone();
        config.rules.prepend = request.prepend;
        config.rules.append = request.append;
        config.rules.delete = request
            .delete
            .iter()
            .map(|value| value.trim().to_string())
            .collect();
        let total = config.rules.rules.len()
            + config.rules.prepend.len()
            + config.rules.append.len()
            + config.rules.delete.len();
        let updated_rules = config.rules.rules.clone();
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        drop(config);
        let applied = self.apply_runtime_config_with_effect().await?;
        self.request_backup();
        self.emit("rules.updated", serde_json::json!({"count": total}));
        self.record_apply(
            "rules.update",
            vec![ConfigEffect {
                field: "rules".to_string(),
                effect: ConfigEffectKind::CoreReload,
            }],
            vec![applied],
            Vec::new(),
        )
        .await;
        Ok(updated_rules)
    }

    pub async fn update_tun(&self, request: TunUpdateRequest) -> ApiResult<TunConfig> {
        let _guard = self.tun_lock.lock().await;
        let previous = self.raw_config().await;
        let was_applied = self.proxy_controls.read().await.tun_applied;
        let mut candidate = previous.clone();
        if let Some(tun) = request.config {
            candidate.tun = tun;
        }
        candidate.tun.enabled = request.enabled;
        let result = if candidate.tun.enabled {
            self.enable_tun(&previous, &candidate).await
        } else {
            self.disable_tun(&previous, &candidate).await
        };
        if let Err(error) = &result {
            self.set_tun_state(was_applied, Some(error.message.clone()))
                .await;
        }
        result
    }

    async fn enable_tun(
        &self,
        previous: &AppConfig,
        candidate: &AppConfig,
    ) -> ApiResult<TunConfig> {
        let tun = candidate.tun.clone();
        self.ensure_helper_available().await?;
        if previous.selected_profile().is_none() {
            return Err(ApiError::bad_request(
                "select a profile before enabling TUN",
            ));
        }
        if previous.core.kind != CoreKind::Mihomo {
            return Err(ApiError::bad_request(
                "TUN requires core.kind=mihomo; switch to mihomo first",
            ));
        }
        if let Some(error) = self.tun_capability_error().await {
            return Err(error);
        }

        let previous_runtime = std::fs::read_to_string(&self.paths.runtime_config).ok();
        let core_state = self.core_status().await.state;
        if core_state == CoreState::Running {
            let effective = self.ensure_core_available(candidate).await?;
            let rendered = self.render_with_config(candidate, None)?;
            let mut validate_config = candidate.clone();
            validate_config.core = effective.clone();
            self.validate_rendered_config(&rendered.yaml, &validate_config)
                .await?;
            self.store
                .write_runtime_config(&rendered.yaml)
                .map_err(|error| ApiError::internal(error.to_string()))?;
            let reload_result = {
                let mut core = self.core.lock().await;
                core.reload(&self.paths.runtime_config, &effective)
                    .await
                    .map_err(|error| {
                        ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
                    })
            };
            if let Err(error) = reload_result {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
                return Err(error);
            }
            if let Err(error) = self
                .call_helper(HelperRequest::Tun {
                    enabled: true,
                    config: tun.clone(),
                })
                .await
            {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
                return Err(error);
            }
            if let Err(error) = self.save_config_and_replace(candidate).await {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
                return Err(error);
            }
            self.set_tun_state(true, None).await;
            self.emit("tun.updated", serde_json::json!({"enabled": true}));
            self.request_backup();
            self.record_apply(
                "tun.update",
                vec![ConfigEffect {
                    field: "tun".to_string(),
                    effect: ConfigEffectKind::CoreRestart,
                }],
                vec!["tun.verified".to_string(), "core.restart".to_string()],
                Vec::new(),
            )
            .await;
            return Ok(tun);
        }

        if matches!(core_state, CoreState::Starting | CoreState::Stopping) {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Core,
                "core is transitioning; retry TUN enable",
            ));
        }

        if let Err(error) = self.start_core_with_config(candidate).await {
            self.restore_runtime_file(previous_runtime.as_deref(), previous)
                .await;
            return Err(error);
        }
        if let Err(error) = self.save_config_and_replace(candidate).await {
            if let Err(stop_error) = self.stop_core().await {
                tracing::warn!(%stop_error, "failed to stop core after TUN config save failure");
            }
            self.restore_runtime_file(previous_runtime.as_deref(), previous)
                .await;
            return Err(error);
        }
        self.set_tun_state(true, None).await;
        self.emit("tun.updated", serde_json::json!({"enabled": true}));
        self.request_backup();
        self.record_apply(
            "tun.update",
            vec![ConfigEffect {
                field: "tun".to_string(),
                effect: ConfigEffectKind::CoreReload,
            }],
            vec!["tun.verified".to_string(), "core.started".to_string()],
            Vec::new(),
        )
        .await;
        Ok(tun)
    }

    async fn disable_tun(
        &self,
        previous: &AppConfig,
        candidate: &AppConfig,
    ) -> ApiResult<TunConfig> {
        let tun = candidate.tun.clone();
        let core_state = self.core_status().await.state;
        if matches!(core_state, CoreState::Starting | CoreState::Stopping) {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Core,
                "core is transitioning; retry TUN disable",
            ));
        }
        let previous_runtime = std::fs::read_to_string(&self.paths.runtime_config).ok();
        let core_was_running = core_state == CoreState::Running;
        if core_was_running {
            let effective = self.ensure_core_available(candidate).await?;
            let rendered = self.render_with_config(candidate, None)?;
            let mut validate_config = candidate.clone();
            validate_config.core = effective.clone();
            self.validate_rendered_config(&rendered.yaml, &validate_config)
                .await?;
            self.store
                .write_runtime_config(&rendered.yaml)
                .map_err(|error| ApiError::internal(error.to_string()))?;
            let reload_result = {
                let mut core = self.core.lock().await;
                core.reload(&self.paths.runtime_config, &effective)
                    .await
                    .map_err(|error| {
                        ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
                    })
            };
            if let Err(error) = reload_result {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
                return Err(error);
            }
        }
        if let Err(error) = self
            .call_helper(HelperRequest::Tun {
                enabled: false,
                config: tun.clone(),
            })
            .await
        {
            if core_was_running {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
            }
            return Err(error);
        }
        if let Err(error) = self.save_config_and_replace(candidate).await {
            if core_was_running {
                self.restore_runtime(previous_runtime.as_deref(), previous)
                    .await;
            }
            return Err(error);
        }
        self.set_tun_state(true, None).await;
        self.emit("tun.updated", serde_json::json!({"enabled": false}));
        self.request_backup();
        self.record_apply(
            "tun.update",
            vec![ConfigEffect {
                field: "tun".to_string(),
                effect: if core_was_running {
                    ConfigEffectKind::CoreRestart
                } else {
                    ConfigEffectKind::Immediate
                },
            }],
            vec![if core_was_running {
                "tun.verified".to_string()
            } else {
                "tun.cleaned".to_string()
            }],
            Vec::new(),
        )
        .await;
        Ok(tun)
    }

    pub async fn update_system_proxy(
        &self,
        request: SystemProxyUpdateRequest,
    ) -> ApiResult<SystemProxyConfig> {
        let previous = self.raw_config().await;
        let was_applied = self.proxy_controls.read().await.system_proxy_applied;
        let mut candidate = previous.clone();
        if let Some(proxy) = request.config {
            candidate.system_proxy = proxy;
        }
        candidate.system_proxy.enabled = request.enabled;
        let proxy = candidate.system_proxy.clone();
        let result = if proxy.enabled {
            self.enable_system_proxy(&previous, &candidate).await
        } else {
            self.disable_system_proxy(&candidate).await
        };
        if let Err(error) = &result {
            self.set_system_proxy_state(was_applied, Some(error.message.clone()))
                .await;
            return Err(error.clone());
        }
        self.set_system_proxy_state(true, None).await;
        self.emit(
            "system_proxy.updated",
            serde_json::json!({"enabled": proxy.enabled}),
        );
        self.request_backup();
        self.record_apply(
            "system_proxy.update",
            vec![ConfigEffect {
                field: "system_proxy".to_string(),
                effect: ConfigEffectKind::Immediate,
            }],
            vec!["helper.system_proxy".to_string()],
            Vec::new(),
        )
        .await;
        Ok(proxy)
    }

    async fn enable_system_proxy(
        &self,
        previous: &AppConfig,
        candidate: &AppConfig,
    ) -> ApiResult<()> {
        self.ensure_helper_available().await?;
        if previous.selected_profile().is_none() {
            return Err(ApiError::bad_request(
                "select a profile before enabling the system proxy",
            ));
        }
        let started_core = self.ensure_core_running().await?;
        if previous.core.kind == CoreKind::Mihomo
            && let Err(error) = self.wait_for_controller_ready().await
        {
            if started_core {
                let _ = self.stop_core().await;
            }
            return Err(error);
        }
        if let Err(error) = self
            .apply_system_proxy_config(&candidate.system_proxy)
            .await
        {
            if started_core {
                let _ = self.stop_core().await;
            }
            return Err(error);
        }
        if let Err(error) = self.save_config_and_replace(candidate).await {
            if started_core {
                let _ = self.stop_core().await;
            }
            let _ = self.apply_system_proxy_config(&previous.system_proxy).await;
            return Err(error);
        }
        Ok(())
    }

    async fn disable_system_proxy(&self, candidate: &AppConfig) -> ApiResult<()> {
        self.apply_system_proxy_config(&candidate.system_proxy)
            .await?;
        self.save_config_and_replace(candidate).await
    }

    pub(crate) async fn apply_system_proxy_config(
        &self,
        proxy: &SystemProxyConfig,
    ) -> ApiResult<()> {
        let pac_url = if proxy.enabled && proxy.mode == SystemProxyMode::Auto {
            self.pac_url.read().await.clone()
        } else {
            None
        };
        if proxy.enabled && proxy.mode == SystemProxyMode::Auto && pac_url.is_none() {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                "PAC server is not running",
            ));
        }
        self.call_helper(HelperRequest::SystemProxy {
            enabled: proxy.enabled,
            config: effective_proxy_config(proxy),
            pac_url,
        })
        .await
    }

    pub async fn proxy_controls_status(&self) -> ProxyControlsStatus {
        let config = self.raw_config().await;
        let (system_proxy_applied, system_proxy_error, tun_applied, tun_error) = {
            let runtime = self.proxy_controls.read().await;
            (
                runtime.system_proxy_applied,
                runtime.system_proxy_error.clone(),
                runtime.tun_applied,
                runtime.tun_error.clone(),
            )
        };
        let core_running = self.core_status().await.state == CoreState::Running;
        let tun_applied = tun_applied && (!config.tun.enabled || core_running);
        ProxyControlsStatus {
            system_proxy: ProxyControlState {
                configured: config.system_proxy.enabled,
                applied: system_proxy_applied,
                last_error: system_proxy_error,
            },
            tun: ProxyControlState {
                configured: config.tun.enabled,
                applied: tun_applied,
                last_error: tun_error,
            },
            core_running,
            profile_selected: config.selected_profile().is_some(),
        }
    }

    pub(crate) async fn set_system_proxy_state(&self, applied: bool, error: Option<String>) {
        let mut runtime = self.proxy_controls.write().await;
        runtime.system_proxy_applied = applied;
        runtime.system_proxy_error = error;
    }

    pub(crate) async fn set_tun_state(&self, applied: bool, error: Option<String>) {
        let mut runtime = self.proxy_controls.write().await;
        runtime.tun_applied = applied;
        runtime.tun_error = error;
    }

    async fn ensure_helper_available(&self) -> ApiResult<()> {
        let client = HelperClient::new(&self.paths.helper_socket);
        match client.call(&HelperRequest::Status).await {
            Ok(response) if response.ok => Ok(()),
            Ok(response) => Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Privileged,
                response.message,
            )),
            Err(error) => Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Privileged,
                format!(
                    "privileged helper is unavailable at {}: {error}",
                    self.paths.helper_socket.display()
                ),
            )),
        }
    }

    async fn ensure_core_running(&self) -> ApiResult<bool> {
        match self.core_status().await.state {
            CoreState::Running => Ok(false),
            CoreState::Stopping => Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Core,
                "core is stopping; retry the proxy toggle",
            )),
            CoreState::Starting => {
                for _ in 0..100 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    match self.core_status().await.state {
                        CoreState::Running => return Ok(false),
                        CoreState::Starting => continue,
                        CoreState::Stopping => {
                            return Err(ApiError::new(
                                relaydeck_protocol::ErrorCode::Core,
                                "core is stopping; retry the proxy toggle",
                            ));
                        }
                        CoreState::Stopped | CoreState::Failed => {
                            return Err(ApiError::new(
                                relaydeck_protocol::ErrorCode::Core,
                                "core stopped before becoming ready",
                            ));
                        }
                    }
                }
                Err(ApiError::new(
                    relaydeck_protocol::ErrorCode::Core,
                    "timed out waiting for the core to start",
                ))
            }
            CoreState::Stopped | CoreState::Failed => {
                self.start_core().await?;
                Ok(true)
            }
        }
    }

    pub(crate) async fn wait_for_controller_ready(&self) -> ApiResult<()> {
        for _ in 0..50 {
            if let Ok(health) = self.runtime_health().await
                && health.ready
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(ApiError::new(
            relaydeck_protocol::ErrorCode::Core,
            "mihomo external-controller is not ready; check the API address and secret",
        ))
    }

    async fn tun_capability_error(&self) -> Option<ApiError> {
        if self.core_service.is_some() {
            return None;
        }
        let permission = self.tun_permission().await;
        if !permission.supported {
            return Some(ApiError::new(
                relaydeck_protocol::ErrorCode::Privileged,
                "TUN is only supported on Linux",
            ));
        }
        if permission.root || (permission.cap_net_admin && permission.cap_net_raw) {
            return None;
        }
        if permission.binary.is_none()
            || permission.command.is_none()
            || !crate::core_manager::capability_check_available()
        {
            return None;
        }
        Some(ApiError::new(
            relaydeck_protocol::ErrorCode::Privileged,
            permission.message,
        ))
    }

    async fn restore_runtime_file(&self, previous_runtime: Option<&str>, previous: &AppConfig) {
        if let Some(yaml) = previous_runtime {
            if let Err(error) = self.store.write_runtime_config(yaml) {
                tracing::error!(%error, "failed to restore previous runtime config");
            }
            return;
        }
        match self.render_with_config(previous, None) {
            Ok(rendered) => {
                if let Err(error) = self.store.write_runtime_config(&rendered.yaml) {
                    tracing::error!(%error, "failed to restore previous runtime config");
                }
            }
            Err(error) => {
                tracing::error!(%error, "failed to re-render previous runtime config");
            }
        }
    }

    async fn save_config_and_replace(&self, candidate: &AppConfig) -> ApiResult<()> {
        self.store
            .save(candidate)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        *self.config.write().await = candidate.clone();
        Ok(())
    }

    async fn restore_runtime(&self, previous_runtime: Option<&str>, previous: &AppConfig) {
        let yaml = match previous_runtime {
            Some(yaml) => yaml.to_string(),
            None => match self.render_with_config(previous, None) {
                Ok(rendered) => rendered.yaml,
                Err(error) => {
                    tracing::error!(%error, "failed to re-render previous runtime config");
                    return;
                }
            },
        };
        if let Err(error) = self.store.write_runtime_config(&yaml) {
            tracing::error!(%error, "failed to restore previous runtime config");
            return;
        }
        let mut core = self.core.lock().await;
        if let Err(error) = core
            .reload(&self.paths.runtime_config, &previous.core)
            .await
        {
            tracing::error!(%error, "failed to reload previous core configuration");
        }
    }

    pub(crate) async fn call_helper(&self, request: HelperRequest) -> ApiResult<()> {
        let client = HelperClient::new(&self.paths.helper_socket);
        match client.call(&request).await {
            Ok(response) if response.ok => Ok(()),
            Ok(response) => Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Privileged,
                response.message,
            )),
            Err(error) => Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Privileged,
                format!(
                    "privileged helper is unavailable at {}: {error}",
                    self.paths.helper_socket.display()
                ),
            )),
        }
    }

    pub async fn helper_status(&self) -> relaydeck_protocol::HelperStatus {
        let client = HelperClient::new(&self.paths.helper_socket);
        match client.call(&HelperRequest::Status).await {
            Ok(response) => relaydeck_protocol::HelperStatus {
                available: response.ok,
                socket_path: self.paths.helper_socket.display().to_string(),
                tun_supported: cfg!(target_os = "linux"),
                system_proxy_supported: cfg!(target_os = "linux"),
                message: response.message,
            },
            Err(error) => relaydeck_protocol::HelperStatus {
                available: false,
                socket_path: self.paths.helper_socket.display().to_string(),
                tun_supported: false,
                system_proxy_supported: false,
                message: error.to_string(),
            },
        }
    }

    pub async fn update_status(&self) -> UpdateStatus {
        self.update_status.read().await.clone()
    }

    pub fn emit(&self, kind: impl Into<String>, payload: serde_json::Value) {
        let event = Event {
            sequence: self.event_sequence.fetch_add(1, Ordering::Relaxed),
            kind: kind.into(),
            timestamp: Utc::now(),
            payload,
        };
        let _ = self.events.send(event);
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub async fn run_servers(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut unix = tokio::spawn(server::serve_unix(self.clone(), self.shutdown_receiver()));
        let mut http = tokio::spawn(server::serve_http(self.clone(), self.shutdown_receiver()));
        let mut shutdown = self.shutdown_receiver();
        tokio::select! {
            _ = shutdown.changed() => {
                unix.abort();
                http.abort();
            }
            result = &mut unix => {
                http.abort();
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err(error),
                    Err(error) => return Err(anyhow::anyhow!("Unix RPC server failed: {error}")),
                }
            }
            result = &mut http => {
                unix.abort();
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err(error),
                    Err(error) => return Err(anyhow::anyhow!("HTTP server failed: {error}")),
                }
            }
        }
        Ok(())
    }

    pub async fn run_scheduler(self: Arc<Self>) {
        let mut next_subscription = Instant::now() + Duration::from_secs(60);
        let mut next_watchdog = Instant::now() + Duration::from_secs(2);
        let mut next_update_check = Instant::now() + Duration::from_secs(10);
        let mut next_backup = Instant::now();
        let mut next_guard = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if *self.shutdown_receiver().borrow() {
                break;
            }
            let now = Instant::now();
            if now >= next_watchdog {
                self.watchdog_tick().await;
                next_watchdog = now + Duration::from_secs(2);
            }
            if now >= next_subscription {
                if let Err(error) = self.update_due_subscriptions().await {
                    tracing::warn!(%error, "scheduled subscription update failed");
                }
                next_subscription = now + Duration::from_secs(60);
            }
            if now >= next_update_check {
                let updates = self.raw_config().await.updates;
                if updates.enabled && updates.auto_check && !updates.manifest_url.trim().is_empty()
                {
                    if let Err(error) = self.check_for_update().await {
                        tracing::warn!(%error, "automatic update check failed");
                        self.emit(
                            "update.check_failed",
                            serde_json::json!({"error": error.message}),
                        );
                    }
                    next_update_check = now + Duration::from_secs(24 * 60 * 60);
                } else {
                    next_update_check = now + Duration::from_secs(10);
                }
            }
            if now >= next_backup {
                next_backup = now + self.auto_backup_tick().await;
            }
            if now >= next_guard {
                next_guard = now + self.proxy_guard_tick().await;
            }
        }
    }

    async fn watchdog_tick(&self) {
        let config = self.raw_config().await;
        if !config.core.auto_restart {
            return;
        }
        let status = self.core_status().await;
        if status.state == CoreState::Running {
            let mut restart = self.restart_state.lock().await;
            if restart.failures > 0 {
                restart.failures = 0;
                restart.next_attempt = None;
                restart.last_error = None;
            }
            return;
        }
        if status.state != CoreState::Failed {
            return;
        }
        let mut restart = self.restart_state.lock().await;
        if restart.failures >= MAX_CORE_RESTARTS {
            return;
        }
        if restart
            .next_attempt
            .is_some_and(|next| Instant::now() < next)
        {
            return;
        }
        restart.failures += 1;
        restart.started_at = Some(Instant::now());
        restart.next_attempt = None;
        restart.last_error = status.last_error.clone();
        let attempt = restart.failures;
        drop(restart);
        self.emit(
            "core.restarting",
            serde_json::json!({"attempt": attempt, "error": status.last_error}),
        );
        if let Err(error) = self.start_core().await {
            let mut restart = self.restart_state.lock().await;
            restart.next_attempt = Some(Instant::now() + CORE_RESTART_DELAY);
            restart.last_error = Some(error.message.clone());
            let exhausted = restart.failures >= MAX_CORE_RESTARTS;
            drop(restart);
            self.emit(
                "core.restart_failed",
                serde_json::json!({"attempt": attempt, "error": error.message}),
            );
            if exhausted {
                self.emit(
                    "core.restart_exhausted",
                    serde_json::json!({"attempts": attempt}),
                );
            }
        }
    }

    pub(crate) async fn proxy_guard_tick(&self) -> Duration {
        let proxy = self.raw_config().await.system_proxy;
        if !proxy.enabled || !proxy.guard_enabled {
            return Duration::from_secs(15);
        }
        let interval = Duration::from_secs(proxy.guard_interval_secs.clamp(10, 3600));
        let Ok(_guard) = self.guard_lock.try_lock() else {
            return Duration::from_secs(1);
        };
        if let Err(error) = self.apply_system_proxy_config(&proxy).await {
            tracing::warn!(%error, "system proxy guard failed");
            self.set_system_proxy_state(false, Some(error.message.clone()))
                .await;
            self.emit(
                "system_proxy.guard_failed",
                serde_json::json!({"error": error.message}),
            );
        } else {
            self.set_system_proxy_state(true, None).await;
        }
        interval
    }
}

const CORE_RESTART_DELAY: Duration = Duration::from_secs(3);
const MAX_CORE_RESTARTS: u32 = 5;
const DEFAULT_PROXY_BYPASS: &[&str] = &[
    "localhost",
    "127.0.0.1",
    "192.168.0.0/16",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "::1",
];

fn effective_proxy_config(proxy: &SystemProxyConfig) -> SystemProxyConfig {
    let mut effective = proxy.clone();
    if effective.use_default_bypass {
        for entry in DEFAULT_PROXY_BYPASS {
            if !effective
                .bypass
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(entry))
            {
                effective.bypass.push((*entry).to_string());
            }
        }
    }
    effective
}

fn slugify(value: &str) -> String {
    let mut slug = String::new();
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "profile".to_string()
    } else {
        slug.to_string()
    }
}

fn core_process_changed(current: &AppConfig, incoming: &AppConfig) -> bool {
    current.core.binary != incoming.core.binary
        || current.core.managed != incoming.core.managed
        || current.core.api_host != incoming.core.api_host
        || current.core.api_port != incoming.core.api_port
        || current.core.api_secret != incoming.core.api_secret
        || current.core.unix_socket != incoming.core.unix_socket
        || current.core.args != incoming.core.args
}

fn core_reload_relevant(config: &AppConfig) -> serde_json::Value {
    serde_json::json!({
        "network": config.network,
        "dns": config.dns,
        "geo": config.geo,
        "rules": config.rules,
        "profiles": config.profiles,
        "active_profile": config.active_profile,
        "proxy_selections": config.proxy_selections,
    })
}

fn onboarding_status(
    paths: &Paths,
    store: &ConfigStore,
    config: &AppConfig,
    core_service_available: bool,
) -> OnboardingStatus {
    let core_done = config.core.kind == CoreKind::Fake
        || core_service_available
        || crate::core_manager::resolve_core(paths, &config.core).is_some();
    let profile_done = config
        .selected_profile()
        .and_then(|profile| profile.file.as_deref())
        .and_then(|file| store.read_profile(file).ok())
        .is_some_and(|content| profile_has_nodes(&content));
    let steps = vec![
        OnboardingStep {
            id: "core".to_string(),
            title: "准备 mihomo 内核".to_string(),
            done: core_done,
            hint: if core_done {
                "内核已可用".to_string()
            } else {
                "在设置中安装托管 mihomo，或指定外部 binary".to_string()
            },
        },
        OnboardingStep {
            id: "profile".to_string(),
            title: "导入并选中订阅".to_string(),
            done: profile_done,
            hint: if profile_done {
                "当前 profile 已包含节点".to_string()
            } else {
                "导入订阅并选中包含 proxies 或 proxy-providers 的 profile".to_string()
            },
        },
    ];
    OnboardingStatus {
        completed: steps.iter().all(|step| step.done),
        steps,
    }
}

fn profile_has_nodes(content: &str) -> bool {
    let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(content) else {
        return false;
    };
    ["proxies", "proxy-providers"].iter().any(|key| {
        value
            .get(*key)
            .and_then(|value| value.as_mapping())
            .is_some_and(|mapping| !mapping.is_empty())
            || value
                .get(*key)
                .and_then(|value| value.as_sequence())
                .is_some_and(|sequence| !sequence.is_empty())
    })
}

pub(crate) fn update_state_label(state: UpdateState) -> &'static str {
    match state {
        UpdateState::Idle => "idle",
        UpdateState::Checking => "checking",
        UpdateState::Available => "available",
        UpdateState::Downloading => "downloading",
        UpdateState::Ready => "ready",
        UpdateState::UpToDate => "up_to_date",
        UpdateState::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    struct MockHelper {
        calls: Arc<Mutex<Vec<serde_json::Value>>>,
        fail_tun: Arc<AtomicBool>,
        fail_system_proxy: Arc<AtomicBool>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl MockHelper {
        fn start(socket_path: std::path::PathBuf) -> Self {
            if let Some(parent) = socket_path.parent() {
                std::fs::create_dir_all(parent).expect("create helper socket dir");
            }
            let listener = tokio::net::UnixListener::bind(&socket_path).expect("bind mock helper");
            let calls = Arc::new(Mutex::new(Vec::new()));
            let fail_tun = Arc::new(AtomicBool::new(false));
            let fail_system_proxy = Arc::new(AtomicBool::new(false));
            let handle = {
                let calls = calls.clone();
                let fail_tun = fail_tun.clone();
                let fail_system_proxy = fail_system_proxy.clone();
                tokio::spawn(async move {
                    loop {
                        let Ok((stream, _)) = listener.accept().await else {
                            break;
                        };
                        let calls = calls.clone();
                        let fail_tun = fail_tun.clone();
                        let fail_system_proxy = fail_system_proxy.clone();
                        tokio::spawn(async move {
                            let (read_half, mut write_half) = stream.into_split();
                            let mut reader = tokio::io::BufReader::new(read_half);
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                                return;
                            }
                            let Ok(request) = serde_json::from_str::<serde_json::Value>(&line)
                            else {
                                return;
                            };
                            let operation = request
                                .get("operation")
                                .and_then(|value| value.as_str())
                                .unwrap_or_default()
                                .to_string();
                            calls.lock().await.push(request);
                            let failed = match operation.as_str() {
                                "tun" => fail_tun.load(Ordering::Relaxed),
                                "system_proxy" => fail_system_proxy.load(Ordering::Relaxed),
                                _ => false,
                            };
                            let response = if failed {
                                serde_json::json!({
                                    "ok": false,
                                    "message": format!("{operation} failed in test"),
                                    "changed": false
                                })
                            } else {
                                serde_json::json!({
                                    "ok": true,
                                    "message": "ok",
                                    "changed": operation != "status"
                                })
                            };
                            let mut payload =
                                serde_json::to_vec(&response).expect("serialize helper response");
                            payload.push(b'\n');
                            let _ = write_half.write_all(&payload).await;
                            let _ = write_half.flush().await;
                        });
                    }
                })
            };
            Self {
                calls,
                fail_tun,
                fail_system_proxy,
                handle,
            }
        }

        async fn calls(&self) -> Vec<serde_json::Value> {
            self.calls.lock().await.clone()
        }
    }

    impl Drop for MockHelper {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    async fn test_daemon() -> (TempDir, Arc<Daemon>) {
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

    async fn add_test_profile(daemon: &Arc<Daemon>, content: &str) -> String {
        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "test".to_string(),
                kind: ProfileKind::Local,
                url: None,
                content: Some(content.to_string()),
                interval_minutes: None,
            })
            .await
            .expect("create profile");
        daemon
            .select_profile(&profile.id)
            .await
            .expect("select profile");
        profile.id
    }

    #[tokio::test]
    async fn fresh_daemon_starts_without_profiles_or_core() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        config.core.auto_start = true;
        daemon
            .update_config(config)
            .await
            .expect("select fake core");

        daemon.start_auto().await;

        assert!(daemon.list_profiles().await.is_empty());
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
    }

    #[tokio::test]
    async fn start_auto_starts_after_a_profile_is_selected() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        config.core.auto_start = true;
        daemon
            .update_config(config)
            .await
            .expect("select fake core");
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;

        daemon.start_auto().await;

        assert_eq!(daemon.core_status().await.state, CoreState::Running);
    }

    #[tokio::test]
    async fn update_config_accepts_an_empty_profile_list() {
        let (_root, daemon) = test_daemon().await;
        let mut incoming = daemon.raw_config().await;
        incoming.profiles.clear();
        incoming.active_profile = Some("missing".to_string());

        let updated = daemon.update_config(incoming).await.expect("update config");

        assert!(updated.config.profiles.is_empty());
        assert!(updated.config.active_profile.is_none());
        assert!(daemon.raw_config().await.profiles.is_empty());
    }

    #[tokio::test]
    async fn core_service_uses_fixed_binary_and_disables_managed_updates() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let binary = root.path().join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nexit 0\n").expect("write binary");
        let daemon = Daemon::load_with_core_service(
            paths,
            None,
            Some(MihomoServiceOptions {
                unit: "relaydeck-mihomo.service".to_string(),
                binary: binary.clone(),
                validate_binary: None,
            }),
        )
        .await
        .expect("load daemon");

        let config = daemon.raw_config().await;
        let effective = daemon
            .ensure_core_available(&config)
            .await
            .expect("service core");
        assert_eq!(effective.binary, binary.display().to_string());
        assert!(!effective.managed);
        assert!(daemon.core_service_available());

        let error = daemon
            .check_core_update()
            .await
            .expect_err("managed core update must be rejected");
        assert!(error.message.contains("relaydeck-mihomo.service"));
    }

    #[test]
    fn connection_tracker_keeps_recent_closed_connections() {
        let mut tracker = ConnectionTracker::default();
        let connection = |id: &str, start: &str| RuntimeConnection {
            id: id.to_string(),
            start: start.to_string(),
            ..RuntimeConnection::default()
        };
        tracker.observe(&[connection("a", "1"), connection("b", "2")]);
        let closed = tracker.observe(&[connection("b", "2")]);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].id, "a");
        let closed = tracker.observe(&[]);
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0].id, "b");
    }

    #[test]
    fn profile_nodes_accept_sequences_and_provider_maps() {
        assert!(profile_has_nodes("proxies:\n  - name: node\n"));
        assert!(profile_has_nodes(
            "proxy-providers:\n  remote:\n    type: http\n"
        ));
        assert!(!profile_has_nodes("proxies: []\n"));
        assert!(!profile_has_nodes("not yaml: ["));
    }

    #[tokio::test]
    async fn update_config_preserves_redacted_secrets() {
        let (_root, daemon) = test_daemon().await;
        let original = daemon.raw_config().await;
        let mut incoming = original.redacted();
        incoming.network.mixed_port = 7899;
        let updated = daemon.update_config(incoming).await.expect("update config");
        assert_eq!(updated.config.network.mixed_port, 7899);
        let raw = daemon.raw_config().await;
        assert_eq!(raw.core.api_secret, original.core.api_secret);
        assert_eq!(raw.webdav.password, original.webdav.password);
    }

    #[tokio::test]
    async fn update_config_rejects_unsupported_network_mode() {
        let (_root, daemon) = test_daemon().await;
        let mut incoming = daemon.raw_config().await.redacted();
        incoming.network.mode = "turbo".to_string();
        let error = daemon
            .update_config(incoming)
            .await
            .expect_err("reject mode");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::BadRequest);
        assert_eq!(daemon.raw_config().await.network.mode, "rule");
    }

    #[tokio::test]
    async fn profile_metadata_rejects_empty_subscription_url_and_zero_interval() {
        let (_root, daemon) = test_daemon().await;
        let invalid_url = daemon
            .create_profile(ProfileCreateRequest {
                name: "Subscription".to_string(),
                kind: ProfileKind::Subscription,
                url: None,
                content: None,
                interval_minutes: None,
            })
            .await
            .expect_err("empty subscription URL");
        assert_eq!(invalid_url.code, relaydeck_protocol::ErrorCode::BadRequest);
        let invalid_interval = daemon
            .create_profile(ProfileCreateRequest {
                name: "Subscription".to_string(),
                kind: ProfileKind::Subscription,
                url: Some("https://example.com/sub.yaml".to_string()),
                content: None,
                interval_minutes: Some(0),
            })
            .await
            .expect_err("zero interval");
        assert_eq!(
            invalid_interval.code,
            relaydeck_protocol::ErrorCode::BadRequest
        );
        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "Subscription".to_string(),
                kind: ProfileKind::Subscription,
                url: Some("https://example.com/sub.yaml".to_string()),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create subscription");
        let empty_url = daemon
            .update_profile(ProfileUpdateRequest {
                id: profile.id.clone(),
                name: None,
                url: Some(String::new()),
                interval_minutes: None,
                auto_update: None,
            })
            .await
            .expect_err("clear subscription URL");
        assert_eq!(empty_url.code, relaydeck_protocol::ErrorCode::BadRequest);
        let zero_interval = daemon
            .update_profile(ProfileUpdateRequest {
                id: profile.id.clone(),
                name: None,
                url: None,
                interval_minutes: Some(0),
                auto_update: None,
            })
            .await
            .expect_err("zero interval");
        assert_eq!(
            zero_interval.code,
            relaydeck_protocol::ErrorCode::BadRequest
        );
        let updated = daemon
            .update_profile(ProfileUpdateRequest {
                id: profile.id,
                name: None,
                url: Some("https://example.com/sub2.yaml".to_string()),
                interval_minutes: Some(120),
                auto_update: Some(false),
            })
            .await
            .expect("update subscription metadata");
        assert_eq!(updated.interval_minutes, 120);
        assert!(!updated.auto_update);
    }

    #[tokio::test]
    async fn profile_create_and_update_normalize_flag_clash_urls() {
        let (_root, daemon) = test_daemon().await;
        let created = daemon
            .create_profile(ProfileCreateRequest {
                name: "Subscription".to_string(),
                kind: ProfileKind::Subscription,
                url: Some(
                    "https://example.com/sub?token={{SECRET_mgtjrzbe}}&flag=clash".to_string(),
                ),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create subscription");
        assert_eq!(
            created.url.as_deref(),
            Some("https://example.com/sub?token={{SECRET_mgtjrzbe}}")
        );
        let persisted = daemon
            .list_profiles()
            .await
            .into_iter()
            .find(|profile| profile.id == created.id)
            .expect("persisted profile");
        assert_eq!(
            persisted.url.as_deref(),
            Some("https://example.com/sub?token={{SECRET_mgtjrzbe}}")
        );

        let updated = daemon
            .update_profile(ProfileUpdateRequest {
                id: created.id.clone(),
                name: None,
                url: Some("https://example.com/sub2?flag=CLASH&x=1#frag".to_string()),
                interval_minutes: None,
                auto_update: None,
            })
            .await
            .expect("update subscription URL");
        assert_eq!(
            updated.url.as_deref(),
            Some("https://example.com/sub2?x=1#frag")
        );
        let persisted = daemon
            .list_profiles()
            .await
            .into_iter()
            .find(|profile| profile.id == created.id)
            .expect("persisted profile");
        assert_eq!(
            persisted.url.as_deref(),
            Some("https://example.com/sub2?x=1#frag")
        );
    }

    #[tokio::test]
    async fn core_kind_switch_restarts_and_rolls_back_failed_engine() {
        let (_root, daemon) = test_daemon().await;
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        daemon
            .update_config(config)
            .await
            .expect("select fake core");
        daemon.start_core().await.expect("start fake core");
        assert_eq!(daemon.core_status().await.state, CoreState::Running);

        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.binary = "relaydeck-missing-mihomo".to_string();
        config.core.validate_config = false;
        daemon
            .update_config(config)
            .await
            .expect_err("mihomo is unavailable");

        let restored = daemon.raw_config().await;
        assert_eq!(restored.core.kind, CoreKind::Fake);
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
    }

    #[tokio::test]
    async fn update_rules_persists_extensions_and_deletes_matching_profile_rules() {
        let (_root, daemon) = test_daemon().await;
        add_test_profile(
            &daemon,
            "proxies: []\nrules:\n  - DOMAIN-SUFFIX,old.example,DIRECT\n  - DOMAIN-SUFFIX,kept.example,PROXY\n",
        )
        .await;
        let prepend = Rule::new("DOMAIN-SUFFIX,prepend.example,PROXY");
        let append = Rule::new("MATCH,PROXY");

        let updated = daemon
            .update_rules(RulesUpdateRequest {
                prepend: vec![prepend.clone()],
                append: vec![append.clone()],
                delete: vec!["DOMAIN-SUFFIX,old.example,DIRECT".to_string()],
                ..Default::default()
            })
            .await
            .expect("update rules");

        assert!(updated.is_empty());
        let config = daemon.raw_config().await;
        assert_eq!(config.rules.prepend, vec![prepend]);
        assert_eq!(config.rules.append, vec![append.clone()]);
        assert_eq!(
            config.rules.delete,
            vec!["DOMAIN-SUFFIX,old.example,DIRECT".to_string()]
        );
        let persisted = ConfigStore::new(daemon.paths.clone())
            .load()
            .expect("reload config");
        assert_eq!(persisted.rules, config.rules);

        let rendered = daemon
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await
            .expect("render rules");
        let value: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&rendered.yaml).expect("rendered YAML");
        assert_eq!(
            value["rules"],
            serde_yaml_ng::Value::Sequence(vec![
                serde_yaml_ng::Value::String("DOMAIN-SUFFIX,prepend.example,PROXY".into()),
                serde_yaml_ng::Value::String("DOMAIN-SUFFIX,kept.example,PROXY".into()),
                serde_yaml_ng::Value::String(append.value),
            ])
        );
    }

    #[tokio::test]
    async fn default_rules_do_not_override_profile_rules() {
        let (_root, daemon) = test_daemon().await;
        add_test_profile(
            &daemon,
            "proxies: []\nrules:\n  - DOMAIN-SUFFIX,google.com,PROXY\n  - MATCH,DIRECT\n",
        )
        .await;

        assert!(daemon.get_rules().await.is_empty());
        let rendered = daemon
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await
            .expect("render profile rules");
        let value: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&rendered.yaml).expect("rendered YAML");
        assert_eq!(
            value["rules"][0],
            serde_yaml_ng::Value::String("DOMAIN-SUFFIX,google.com,PROXY".into())
        );
        assert_eq!(
            value["rules"][1],
            serde_yaml_ng::Value::String("MATCH,DIRECT".into())
        );
    }

    #[tokio::test]
    async fn update_tun_enable_requires_profile_and_helper() {
        let (_root, daemon) = test_daemon().await;
        let _helper = MockHelper::start(daemon.paths.helper_socket.clone());
        let error = daemon
            .update_tun(TunUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect_err("TUN without a profile must fail");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::BadRequest);
        assert!(!daemon.raw_config().await.tun.enabled);

        let root2 = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root2.path().join("config"),
            root2.path().join("data"),
            root2.path().join("state"),
            root2.path().join("run"),
        );
        let no_helper_daemon = Daemon::load(paths, None).await.expect("load daemon");
        add_test_profile(&no_helper_daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;
        let error = no_helper_daemon
            .update_tun(TunUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect_err("TUN without helper must fail");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Privileged);
        assert!(!no_helper_daemon.raw_config().await.tun.enabled);
    }

    #[tokio::test]
    async fn update_tun_enable_checks_capability_without_persisting() {
        let root = tempfile::tempdir().expect("temp dir");
        let binary = root.path().join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").expect("write fake mihomo");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake mihomo");
        }
        let (_root, daemon) = test_daemon().await;
        let _helper = MockHelper::start(daemon.paths.helper_socket.clone());
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.binary = binary.display().to_string();
        config.core.validate_config = false;
        daemon
            .update_config(config)
            .await
            .expect("configure fake mihomo");
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;

        if daemon.tun_permission().await.root {
            let tun = daemon
                .update_tun(TunUpdateRequest {
                    enabled: true,
                    config: None,
                })
                .await
                .expect("root can enable TUN with helper verification");
            assert!(tun.enabled);
            daemon.stop_core().await.expect("stop fake mihomo");
            return;
        }
        let error = daemon
            .update_tun(TunUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect_err("missing TUN capability must fail");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Privileged);
        assert!(!daemon.raw_config().await.tun.enabled);
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
    }

    #[tokio::test]
    async fn start_core_rolls_back_when_tun_helper_rejects_device() {
        let root = tempfile::tempdir().expect("temp dir");
        let binary = root.path().join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").expect("write fake mihomo");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake mihomo");
        }
        let (_root, daemon) = test_daemon().await;
        let helper = MockHelper::start(daemon.paths.helper_socket.clone());
        helper.fail_tun.store(true, Ordering::Relaxed);
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.binary = binary.display().to_string();
        config.core.validate_config = false;
        daemon
            .update_config(config)
            .await
            .expect("configure fake mihomo");
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;
        let mut candidate = daemon.raw_config().await;
        candidate.tun.enabled = true;

        let error = daemon
            .start_core_with_config(&candidate)
            .await
            .expect_err("helper must reject missing TUN device");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Privileged);
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
        assert!(!daemon.raw_config().await.tun.enabled);
        let calls = helper.calls().await;
        assert!(calls.iter().any(|call| {
            call.get("operation").and_then(|value| value.as_str()) == Some("tun")
                && call.get("enabled").and_then(|value| value.as_bool()) == Some(true)
        }));
    }

    #[tokio::test]
    async fn update_tun_disable_cleans_up_when_core_is_stopped() {
        let (_root, daemon) = test_daemon().await;
        let helper = MockHelper::start(daemon.paths.helper_socket.clone());
        let mut config = daemon.raw_config().await;
        config.tun.enabled = true;
        daemon
            .store
            .save(&config)
            .expect("persist enabled TUN fixture");
        *daemon.config.write().await = config;

        let tun = daemon
            .update_tun(TunUpdateRequest {
                enabled: false,
                config: None,
            })
            .await
            .expect("disable TUN while core is stopped");
        assert!(!tun.enabled);
        assert!(!daemon.raw_config().await.tun.enabled);
        let saved = ConfigStore::new(daemon.paths.clone())
            .load()
            .expect("load saved config");
        assert!(!saved.tun.enabled);
        let calls = helper.calls().await;
        assert!(calls.iter().any(|call| {
            call.get("operation").and_then(|value| value.as_str()) == Some("tun")
                && call.get("enabled").and_then(|value| value.as_bool()) == Some(false)
        }));
        let status = daemon.proxy_controls_status().await;
        assert!(!status.tun.configured);
        assert!(status.tun.applied);
    }

    #[tokio::test]
    async fn update_system_proxy_starts_core_and_can_disable_when_stopped() {
        let (_root, daemon) = test_daemon().await;
        let helper = MockHelper::start(daemon.paths.helper_socket.clone());
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        config.core.auto_start = false;
        daemon
            .update_config(config)
            .await
            .expect("configure fake core");
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;

        let enabled = daemon
            .update_system_proxy(SystemProxyUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect("enable system proxy");
        assert!(enabled.enabled);
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        let status = daemon.proxy_controls_status().await;
        assert!(status.system_proxy.configured);
        assert!(status.system_proxy.applied);
        assert!(status.core_running);

        daemon.stop_core().await.expect("stop core");
        let disabled = daemon
            .update_system_proxy(SystemProxyUpdateRequest {
                enabled: false,
                config: None,
            })
            .await
            .expect("disable system proxy while core is stopped");
        assert!(!disabled.enabled);
        assert!(!daemon.raw_config().await.system_proxy.enabled);
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
        let calls = helper.calls().await;
        assert!(calls.iter().any(|call| {
            call.get("operation").and_then(|value| value.as_str()) == Some("system_proxy")
                && call.get("enabled").and_then(|value| value.as_bool()) == Some(true)
        }));
        assert!(calls.iter().any(|call| {
            call.get("operation").and_then(|value| value.as_str()) == Some("system_proxy")
                && call.get("enabled").and_then(|value| value.as_bool()) == Some(false)
        }));
    }

    #[tokio::test]
    async fn update_system_proxy_failure_does_not_persist_or_leave_core_running() {
        let (_root, daemon) = test_daemon().await;
        let helper = MockHelper::start(daemon.paths.helper_socket.clone());
        helper.fail_system_proxy.store(true, Ordering::Relaxed);
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        config.core.auto_start = false;
        daemon
            .update_config(config)
            .await
            .expect("configure fake core");
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;

        let error = daemon
            .update_system_proxy(SystemProxyUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect_err("system proxy helper failure must fail");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Privileged);
        assert!(!daemon.raw_config().await.system_proxy.enabled);
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
        let status = daemon.proxy_controls_status().await;
        assert!(!status.system_proxy.configured);
        assert!(status.system_proxy.applied);
        assert!(status.system_proxy.last_error.is_some());
    }

    #[tokio::test]
    async fn start_auto_starts_core_for_persisted_proxy_controls() {
        let (_root, daemon) = test_daemon().await;
        let _helper = MockHelper::start(daemon.paths.helper_socket.clone());
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Fake;
        config.core.auto_start = false;
        config.system_proxy.enabled = true;
        daemon.store.save(&config).expect("persist proxy fixture");
        *daemon.config.write().await = config;
        daemon.replace_engine(CoreKind::Fake).await;
        add_test_profile(&daemon, "proxies: []\nrules:\n  - MATCH,DIRECT\n").await;

        daemon.start_auto().await;
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        let status = daemon.proxy_controls_status().await;
        assert!(status.system_proxy.configured);
        assert!(status.system_proxy.applied);
    }

    #[tokio::test]
    async fn runtime_actions_start_core_on_demand_when_auto_start_enabled() {
        let binary_root = tempfile::tempdir().expect("temp dir");
        let binary = binary_root.path().join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").expect("write fake mihomo");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake mihomo");
        }
        let unused_port = u16::MAX;

        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.binary = binary.display().to_string();
        config.core.auto_start = true;
        config.core.validate_config = false;
        config.core.api_host = "127.0.0.1".to_string();
        config.core.api_port = unused_port;
        config.core.api_secret = String::new();
        daemon
            .update_config(config)
            .await
            .expect("configure fake mihomo");
        add_test_profile(
            &daemon,
            "proxies: []\nproxy-groups:\n  - name: PROXY\n    type: select\n    proxies:\n      - DIRECT\nrules:\n  - MATCH,DIRECT\n",
        )
        .await;
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);

        daemon
            .set_runtime_mode("global".to_string())
            .await
            .expect_err("controller is unavailable");
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        daemon.stop_core().await.expect("stop fake mihomo");

        daemon
            .select_runtime_proxy(relaydeck_protocol::RuntimeSelectRequest {
                group: "PROXY".to_string(),
                name: "DIRECT".to_string(),
            })
            .await
            .expect_err("controller is unavailable");
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        daemon.stop_core().await.expect("stop fake mihomo");

        let delay = daemon
            .runtime_delay(relaydeck_protocol::RuntimeDelayRequest {
                name: "DIRECT".to_string(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("delay result");
        assert!(delay.error.is_some());
        assert_eq!(daemon.core_status().await.state, CoreState::Running);
        daemon.stop_core().await.expect("stop fake mihomo");
    }

    #[tokio::test]
    async fn runtime_actions_keep_core_stopped_when_auto_start_disabled() {
        let binary_root = tempfile::tempdir().expect("temp dir");
        let binary = binary_root.path().join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").expect("write fake mihomo");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake mihomo");
        }
        let unused_port = u16::MAX;

        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.core.kind = CoreKind::Mihomo;
        config.core.binary = binary.display().to_string();
        config.core.auto_start = false;
        config.core.validate_config = false;
        config.core.api_host = "127.0.0.1".to_string();
        config.core.api_port = unused_port;
        config.core.api_secret = String::new();
        daemon
            .update_config(config)
            .await
            .expect("configure fake mihomo");
        add_test_profile(
            &daemon,
            "proxies: []\nproxy-groups:\n  - name: PROXY\n    type: select\n    proxies:\n      - DIRECT\nrules:\n  - MATCH,DIRECT\n",
        )
        .await;

        daemon
            .set_runtime_mode("global".to_string())
            .await
            .expect_err("controller is unavailable");
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);

        let delay = daemon
            .runtime_delay(relaydeck_protocol::RuntimeDelayRequest {
                name: "DIRECT".to_string(),
                group: false,
                url: None,
                timeout_ms: None,
            })
            .await
            .expect("delay result");
        assert!(delay.error.is_some());
        assert_eq!(daemon.core_status().await.state, CoreState::Stopped);
    }

    #[tokio::test]
    async fn core_reload_relevance_ignores_unrelated_config_changes() {
        let (_root, daemon) = test_daemon().await;
        let base = daemon.raw_config().await;
        let mut candidate = base.clone();
        candidate.webdav.url = "https://dav.example/backup".to_string();
        candidate.system_proxy.enabled = true;
        candidate.updates.auto_check = false;
        candidate.core.auto_restart = false;
        assert_eq!(
            core_reload_relevant(&base),
            core_reload_relevant(&candidate)
        );
        assert!(!core_process_changed(&base, &candidate));
        candidate.network.mixed_port = 7899;
        assert_ne!(
            core_reload_relevant(&base),
            core_reload_relevant(&candidate)
        );
    }

    #[test]
    fn core_process_changes_require_restart() {
        let base = AppConfig::default();
        let mut candidate = base.clone();
        candidate.core.binary = "/opt/mihomo".to_string();
        assert!(core_process_changed(&base, &candidate));
        candidate = base.clone();
        candidate.core.api_port = 9091;
        assert!(core_process_changed(&base, &candidate));
        candidate = base.clone();
        candidate.core.auto_close_connection = false;
        assert!(!core_process_changed(&base, &candidate));
    }

    #[test]
    fn default_bypass_is_merged_without_duplicates() {
        let mut proxy = SystemProxyConfig {
            bypass: vec!["localhost".to_string(), "example.test".to_string()],
            ..SystemProxyConfig::default()
        };
        let effective = effective_proxy_config(&proxy);
        assert_eq!(
            effective.bypass,
            vec![
                "localhost".to_string(),
                "example.test".to_string(),
                "127.0.0.1".to_string(),
                "192.168.0.0/16".to_string(),
                "10.0.0.0/8".to_string(),
                "172.16.0.0/12".to_string(),
                "::1".to_string(),
            ]
        );
        assert_eq!(
            effective
                .bypass
                .iter()
                .filter(|entry| entry.as_str() == "localhost")
                .count(),
            1
        );

        proxy.use_default_bypass = false;
        let effective = effective_proxy_config(&proxy);
        assert_eq!(effective.bypass, proxy.bypass);

        let default_effective = effective_proxy_config(&SystemProxyConfig::default());
        assert_eq!(
            default_effective.bypass,
            vec![
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "192.168.0.0/16".to_string(),
                "10.0.0.0/8".to_string(),
                "172.16.0.0/12".to_string(),
                "::1".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn pac_endpoint_serves_the_generated_script() {
        let (_root, daemon) = test_daemon().await;
        let mut config = daemon.raw_config().await;
        config.network.mixed_port = 7899;
        config.system_proxy.pac_content =
            "function FindProxyForURL(url, host) { return \"PROXY 127.0.0.1:%mixed-port%\"; }\n"
                .to_string();
        *daemon.config.write().await = config;
        let response = server::pac_response(&daemon.raw_config().await);
        assert!(response.status().is_success());
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("application/x-ns-proxy-autoconfig")
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("PAC body");
        let body = String::from_utf8(body.to_vec()).expect("UTF-8 PAC body");
        assert!(body.contains("127.0.0.1:7899"));
        assert!(!body.contains("%mixed-port%"));
    }

    #[tokio::test]
    async fn pac_server_binds_loopback_when_networking_is_available() {
        let (_root, daemon) = test_daemon().await;
        if let Err(error) = daemon.start_pac_server().await {
            if error.to_string().contains("Operation not permitted") {
                eprintln!("skipping PAC bind smoke: sandbox denies sockets");
                return;
            }
            panic!("start PAC server: {error}");
        }
        let url = daemon.pac_url.read().await.clone().expect("PAC URL");
        let response = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .expect("PAC response");
        assert!(response.status().is_success());
        assert!(url.starts_with("http://127.0.0.1:"));
    }

    #[tokio::test]
    async fn proxy_guard_respects_minimum_interval_and_disabled_state() {
        let (_root, daemon) = test_daemon().await;
        assert_eq!(daemon.proxy_guard_tick().await, Duration::from_secs(15));
        let mut config = daemon.raw_config().await;
        config.system_proxy.enabled = true;
        config.system_proxy.guard_enabled = true;
        config.system_proxy.guard_interval_secs = 1;
        *daemon.config.write().await = config;
        assert_eq!(daemon.proxy_guard_tick().await, Duration::from_secs(10));
    }
}
