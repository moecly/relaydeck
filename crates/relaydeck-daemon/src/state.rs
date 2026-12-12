use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use relaydeck_config::{ConfigStore, Paths, RenderInputs, render_mihomo_config};
use relaydeck_core::{CoreEngine, create_engine};
use relaydeck_helper::{HelperClient, HelperRequest};
use relaydeck_protocol::{
    ApiError, ApiResult, AppConfig, CoreKind, CoreState, CoreStatus, DaemonStatus, Event,
    PingResult, ProfileContent, ProfileCreateRequest, ProfileKind, ProfileUpdateRequest,
    RenderRequest, RenderResult, Rule, RulesUpdateRequest, SystemProxyConfig,
    SystemProxyUpdateRequest, TunConfig, TunUpdateRequest, UpdateState, UpdateStatus,
    WebRuntimeStatus,
};
use tokio::sync::{Mutex, RwLock, broadcast, watch};
use uuid::Uuid;

use crate::server;

pub struct Daemon {
    pub(crate) paths: Paths,
    pub(crate) store: ConfigStore,
    pub(crate) config: RwLock<AppConfig>,
    pub(crate) core: Mutex<Box<dyn CoreEngine>>,
    pub(crate) events: broadcast::Sender<Event>,
    pub(crate) event_sequence: AtomicU64,
    pub(crate) started_at: Instant,
    pub(crate) shutdown: watch::Sender<bool>,
    pub(crate) update_status: RwLock<UpdateStatus>,
    pub(crate) update_lock: Mutex<()>,
    pub(crate) tun_lock: Mutex<()>,
    pub(crate) web_dist: Option<PathBuf>,
}

impl Daemon {
    pub async fn load(paths: Paths, web_dist: Option<PathBuf>) -> anyhow::Result<Arc<Self>> {
        paths.ensure()?;
        let store = ConfigStore::new(paths.clone());
        let mut config = store.load_or_create()?;
        let mut changed = false;
        if config.web.token.is_empty() {
            config.web.token = Uuid::new_v4().to_string();
            changed = true;
        }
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
        let daemon = Arc::new(Self {
            paths,
            store,
            config: RwLock::new(config),
            core: Mutex::new(create_engine(core_kind)),
            events,
            event_sequence: AtomicU64::new(1),
            started_at: Instant::now(),
            shutdown,
            update_status: RwLock::new(UpdateStatus::default()),
            update_lock: Mutex::new(()),
            tun_lock: Mutex::new(()),
            web_dist,
        });
        daemon.emit(
            "daemon.started",
            serde_json::json!({"version": relaydeck_protocol::DAEMON_VERSION}),
        );
        Ok(daemon)
    }

    pub async fn start_auto(&self) {
        let auto_start = {
            let config = self.config.read().await;
            config.core.auto_start
        };
        if auto_start && let Err(error) = self.start_core().await {
            tracing::warn!(%error, "automatic core start failed");
            self.emit(
                "core.start_failed",
                serde_json::json!({"error": error.message}),
            );
        }
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown.send(true);
    }

    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    pub async fn shutdown(&self) {
        let _ = self.stop_core().await;
        self.emit("daemon.stopping", serde_json::json!({}));
        self.request_shutdown();
    }

    pub async fn ping(&self) -> PingResult {
        PingResult::new(std::process::id(), self.started_at.elapsed().as_secs())
    }

    pub async fn status(&self) -> DaemonStatus {
        let config = self.config.read().await;
        let mut core = self.core.lock().await;
        let core_status = core.status();
        let web = WebRuntimeStatus {
            enabled: config.web.enabled,
            bind: config.web.bind.clone(),
            port: config.web.port,
            url: format!("http://{}:{}", config.web.bind, config.web.port),
        };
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
        }
    }

    pub async fn config_redacted(&self) -> AppConfig {
        self.config.read().await.redacted()
    }

    pub async fn raw_config(&self) -> AppConfig {
        self.config.read().await.clone()
    }

    pub async fn update_config(&self, incoming: AppConfig) -> ApiResult<AppConfig> {
        let mut current = self.config.write().await;
        let mut incoming = incoming;
        if incoming.core.api_secret == "***redacted***" {
            incoming.core.api_secret = current.core.api_secret.clone();
        }
        if incoming.web.token == "***redacted***" {
            incoming.web.token = current.web.token.clone();
        }
        if incoming.webdav.password == "***redacted***" {
            incoming.webdav.password = current.webdav.password.clone();
        }
        if incoming.profiles.is_empty() {
            return Err(ApiError::bad_request(
                "configuration must contain at least one profile",
            ));
        }
        if incoming.active_profile.is_none() {
            incoming.active_profile = incoming
                .profiles
                .iter()
                .find(|profile| profile.selected)
                .or_else(|| incoming.profiles.first())
                .map(|profile| profile.id.clone());
        }
        self.store
            .save(&incoming)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let core_changed = current.core.kind != incoming.core.kind;
        *current = incoming.clone();
        drop(current);
        if core_changed {
            self.replace_engine(incoming.core.kind).await;
        }
        self.emit(
            "config.updated",
            serde_json::json!({"version": incoming.version}),
        );
        Ok(incoming.redacted())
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
            None => config
                .selected_profile()
                .cloned()
                .ok_or_else(|| ApiError::bad_request("no active profile is selected"))?,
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
        let rendered = self
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let config = self.config.read().await.clone();
        let mut core = self.core.lock().await;
        let result = core.start(&self.paths.runtime_config, &config.core).await;
        drop(core);
        match result {
            Ok(status) => {
                if config.tun.enabled
                    && let Err(error) = self
                        .call_helper(HelperRequest::Tun {
                            enabled: true,
                            config: config.tun.clone(),
                        })
                        .await
                {
                    if let Err(stop_error) = self.stop_core().await {
                        tracing::warn!(%stop_error, "failed to stop core after TUN verification failure");
                    }
                    self.emit(
                        "core.start_failed",
                        serde_json::json!({"error": error.message}),
                    );
                    return Err(error);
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
        let rendered = self
            .render(RenderRequest {
                profile_id: None,
                include_content: false,
            })
            .await?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let config = self.config.read().await.clone();
        let mut core = self.core.lock().await;
        let status = core
            .reload(&self.paths.runtime_config, &config.core)
            .await
            .map_err(|error| {
                ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
            })?;
        drop(core);
        self.replay_proxy_selections().await;
        self.emit("core.reloaded", serde_json::json!({"status": status}));
        Ok(status)
    }

    pub async fn core_status(&self) -> CoreStatus {
        let mut core = self.core.lock().await;
        core.status()
    }

    pub async fn replace_engine(&self, kind: CoreKind) {
        let mut core = self.core.lock().await;
        let _ = core.stop().await;
        *core = create_engine(kind);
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
                "Merge and Script profiles are created with the default configuration",
            ));
        }
        if request.name.trim().is_empty() {
            return Err(ApiError::bad_request("profile name must not be empty"));
        }
        let extension = match request.kind {
            ProfileKind::Subscription => "yaml",
            _ => "yaml",
        };
        let slug = slugify(&request.name);
        let file = format!("{slug}-{}.{}", &Uuid::new_v4().to_string()[..8], extension);
        let mut profile = match request.kind {
            ProfileKind::Subscription => relaydeck_protocol::Profile::subscription(
                request.name,
                request.url.clone().unwrap_or_default(),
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
            profile.url = Some(url);
        }
        if let Some(interval) = request.interval_minutes {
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
        self.emit("profile.selected", serde_json::json!({"id": id}));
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
        self.emit("profile.content_updated", serde_json::json!({"id": id}));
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
            .any(|rule| rule.value.trim().is_empty())
        {
            return Err(ApiError::bad_request("rule value must not be empty"));
        }
        let mut config = self.config.write().await;
        config.rules.rules = request.rules.clone();
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        self.emit(
            "rules.updated",
            serde_json::json!({"count": request.rules.len()}),
        );
        Ok(request.rules)
    }

    pub async fn update_tun(&self, request: TunUpdateRequest) -> ApiResult<TunConfig> {
        let _guard = self.tun_lock.lock().await;
        let previous = self.config.read().await.clone();
        let mut candidate = previous.clone();
        if let Some(tun) = request.config {
            candidate.tun = tun;
        }
        candidate.tun.enabled = request.enabled;
        let tun = candidate.tun.clone();
        let core_was_running = self.core_status().await.state == CoreState::Running;
        if !core_was_running {
            self.save_config_and_replace(&candidate).await?;
            self.emit("tun.updated", serde_json::json!({"enabled": tun.enabled}));
            return Ok(tun);
        }

        let previous_runtime = std::fs::read_to_string(&self.paths.runtime_config).ok();
        let rendered = self.render_with_config(&candidate, None)?;
        self.store
            .write_runtime_config(&rendered.yaml)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let reload_result = {
            let mut core = self.core.lock().await;
            core.reload(&self.paths.runtime_config, &candidate.core)
                .await
                .map_err(|error| {
                    ApiError::new(relaydeck_protocol::ErrorCode::Core, error.to_string())
                })
        };
        if let Err(error) = reload_result {
            self.restore_runtime(previous_runtime.as_deref(), &previous)
                .await;
            return Err(error);
        }
        if let Err(error) = self
            .call_helper(HelperRequest::Tun {
                enabled: tun.enabled,
                config: tun.clone(),
            })
            .await
        {
            self.restore_runtime(previous_runtime.as_deref(), &previous)
                .await;
            return Err(error);
        }
        if let Err(error) = self.save_config_and_replace(&candidate).await {
            self.restore_runtime(previous_runtime.as_deref(), &previous)
                .await;
            return Err(error);
        }
        self.emit("tun.updated", serde_json::json!({"enabled": tun.enabled}));
        Ok(tun)
    }

    pub async fn update_system_proxy(
        &self,
        request: SystemProxyUpdateRequest,
    ) -> ApiResult<SystemProxyConfig> {
        let mut config = self.config.write().await;
        if let Some(proxy) = request.config {
            config.system_proxy = proxy;
        }
        config.system_proxy.enabled = request.enabled;
        let proxy = config.system_proxy.clone();
        self.call_helper(HelperRequest::SystemProxy {
            enabled: request.enabled,
            config: proxy.clone(),
        })
        .await?;
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        self.emit(
            "system_proxy.updated",
            serde_json::json!({"enabled": proxy.enabled}),
        );
        Ok(proxy)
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

    async fn call_helper(&self, request: HelperRequest) -> ApiResult<()> {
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
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if *self.shutdown_receiver().borrow() {
                break;
            }
            let result = self.update_due_subscriptions().await;
            if let Err(error) = result {
                tracing::warn!(%error, "scheduled subscription update failed");
            }
        }
    }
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

    #[tokio::test]
    async fn update_config_preserves_redacted_secrets() {
        let (_root, daemon) = test_daemon().await;
        let original = daemon.raw_config().await;
        let mut incoming = original.redacted();
        incoming.network.mixed_port = 7899;
        let updated = daemon.update_config(incoming).await.expect("update config");
        assert_eq!(updated.network.mixed_port, 7899);
        let raw = daemon.raw_config().await;
        assert_eq!(raw.core.api_secret, original.core.api_secret);
        assert_eq!(raw.web.token, original.web.token);
        assert_eq!(raw.webdav.password, original.webdav.password);
    }

    #[tokio::test]
    async fn update_tun_persists_when_core_is_stopped() {
        let (_root, daemon) = test_daemon().await;
        let tun = daemon
            .update_tun(TunUpdateRequest {
                enabled: true,
                config: None,
            })
            .await
            .expect("persist TUN config");
        assert!(tun.enabled);
        assert!(daemon.raw_config().await.tun.enabled);
        let saved = ConfigStore::new(daemon.paths.clone())
            .load()
            .expect("load saved config");
        assert!(saved.tun.enabled);
    }
}
