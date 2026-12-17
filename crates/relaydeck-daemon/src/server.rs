use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use relaydeck_protocol::{
    ApiError, ApiResult, AppConfig, AuthLoginRequest, AuthLoginResult, AuthPasswordChangeRequest,
    AuthRevokeRequest, AuthRevokeResult, AuthSessions, AuthSetupRequest, AuthStatus,
    ConfigUpdateResult, CoreInstallRequest, CoreRollbackRequest, CoreUpdateStatus, ErrorCode,
    GeoStatus, GeoUpdateResult, ProfileCreateRequest, ProfileImportRequest, ProfileImportResult,
    ProfileUpdateRequest, RenderRequest, RpcRequest, RpcResponse, RulesUpdateRequest,
    RuntimeCloseResult, RuntimeConnections, RuntimeDelayNode, RuntimeDelayRequest,
    RuntimeDelayResult, RuntimeHealth, RuntimeIpInfo, RuntimeMode, RuntimeProviderRefreshRequest,
    RuntimeProviders, RuntimeProxies, RuntimeRules, RuntimeSelectRequest, RuntimeSelectionResult,
    RuntimeVersion, SystemProxyUpdateRequest, TunConfig, TunPermissionStatus, TunUpdateRequest,
    WebDavConfig, method,
};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::sync::watch;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tower_http::services::{ServeDir, ServeFile};

use crate::Daemon;

#[derive(Debug, Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Debug, Deserialize)]
struct ContentParams {
    id: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct ContentBody {
    content: String,
}

#[derive(Debug, Default, Deserialize)]
struct LogParams {
    #[serde(default)]
    level: Option<String>,
}

pub async fn serve_unix(
    daemon: Arc<Daemon>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let socket_path = daemon.paths.socket_path.clone();
    if socket_path.exists() {
        std::fs::remove_file(&socket_path)?;
    }
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = UnixListener::bind(&socket_path)?;
    set_socket_permissions(&socket_path)?;
    tracing::info!(path = %socket_path.display(), "relaydeckd Unix socket listening");
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let daemon = daemon.clone();
                tokio::spawn(async move {
                    if let Err(error) = handle_unix_connection(daemon, stream).await {
                        tracing::warn!(%error, "RPC connection failed");
                    }
                });
            }
        }
    }
    let _ = std::fs::remove_file(&socket_path);
    Ok(())
}

async fn handle_unix_connection(daemon: Arc<Daemon>, stream: UnixStream) -> anyhow::Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let bytes = reader.read_line(&mut line).await?;
    if bytes == 0 {
        return Ok(());
    }
    if bytes > 2 * 1024 * 1024 {
        let response = RpcResponse::failure(0, ApiError::bad_request("request exceeds 2 MiB"));
        write_half
            .write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())
            .await?;
        return Ok(());
    }
    let response = match serde_json::from_str::<RpcRequest>(&line) {
        Ok(request) => handle_rpc(daemon, request).await,
        Err(error) => RpcResponse::failure(
            0,
            ApiError::bad_request(format!("invalid RPC envelope: {error}")),
        ),
    };
    let mut payload = serde_json::to_vec(&response)?;
    payload.push(b'\n');
    write_half.write_all(&payload).await?;
    write_half.flush().await?;
    Ok(())
}

pub async fn serve_http(
    daemon: Arc<Daemon>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let (enabled, bind, port, dist) = {
        let config = daemon.config.read().await;
        (
            config.web.enabled,
            config.web.bind.clone(),
            config.web.port,
            daemon.web_dist.clone(),
        )
    };
    if !enabled {
        let _ = shutdown.changed().await;
        return Ok(());
    }
    let listener = TcpListener::bind(format!("{bind}:{port}")).await?;
    tracing::info!(address = %listener.local_addr()?, "relaydeckd WebUI listening");

    let origin_daemon = Arc::clone(&daemon);
    let api = api_router();
    let mut app = Router::new()
        .nest("/api/v1", api)
        .route("/healthz", get(health))
        .with_state(daemon)
        .layer(middleware::from_fn_with_state(
            origin_daemon,
            enforce_origin,
        ));
    if let Some(dist) = dist {
        if dist.join("index.html").exists() {
            app = app.fallback_service(web_ui_router(&dist));
        } else {
            app = app.fallback(placeholder_ui);
        }
    } else {
        app = app.fallback(placeholder_ui);
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown.changed().await;
    })
    .await?;
    Ok(())
}

fn web_ui_router(dist: &std::path::Path) -> Router {
    Router::new()
        .fallback_service(ServeDir::new(dist).fallback(ServeFile::new(dist.join("index.html"))))
        .layer(middleware::from_fn(web_ui_cache_policy))
}

async fn web_ui_cache_policy(request: Request, next: Next) -> Response {
    let mut request = request;
    let headers = request.headers_mut();
    headers.remove(header::IF_MODIFIED_SINCE);
    headers.remove(header::IF_UNMODIFIED_SINCE);
    headers.remove(header::IF_NONE_MATCH);
    headers.remove(header::IF_MATCH);

    let mut response = next.run(request).await;
    if response.status().is_success() {
        let is_html = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/html"));
        let cache_control = if is_html {
            HeaderValue::from_static("no-store, no-cache, must-revalidate")
        } else {
            HeaderValue::from_static("no-cache")
        };
        let headers = response.headers_mut();
        headers.remove(header::LAST_MODIFIED);
        headers.remove(header::ETAG);
        headers.remove(header::EXPIRES);
        headers.insert(header::CACHE_CONTROL, cache_control);
    }
    response
}

fn parse_allowed_origins(origins: &[String]) -> Vec<HeaderValue> {
    origins
        .iter()
        .filter_map(|origin| match origin.parse::<HeaderValue>() {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%origin, %error, "ignoring invalid allowed origin");
                None
            }
        })
        .collect()
}

fn origin_is_allowed(headers: &HeaderMap, allowed: &[HeaderValue]) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    if allowed.iter().any(|candidate| candidate.as_bytes() == b"*") {
        return true;
    }
    if allowed.iter().any(|candidate| candidate == origin) {
        return true;
    }
    let Some(origin) = origin.to_str().ok() else {
        return false;
    };
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

async fn enforce_origin(
    State(daemon): State<Arc<Daemon>>,
    request: Request,
    next: Next,
) -> Response {
    let allowed = {
        let config = daemon.config.read().await;
        parse_allowed_origins(&config.web.allowed_origins)
    };
    let origin = request.headers().get(header::ORIGIN).cloned();
    if !origin_is_allowed(request.headers(), &allowed) {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                ErrorCode::Forbidden,
                "request origin is not allowed",
            )),
        )
            .into_response();
    }
    let preflight = request.method() == Method::OPTIONS && origin.is_some();
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    if let Some(origin) = origin {
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        if preflight {
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET,POST,PUT,DELETE,OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("authorization,content-type"),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static("600"),
            );
        }
    }
    response
}

fn api_router() -> Router<Arc<Daemon>> {
    Router::new()
        .route("/auth/status", get(http_auth_status))
        .route("/auth/setup", post(http_auth_setup))
        .route("/auth/login", post(http_auth_login))
        .route("/auth/logout", post(http_auth_logout))
        .route("/auth/password", post(http_auth_change_password))
        .route("/auth/sessions", get(http_auth_sessions))
        .route(
            "/auth/sessions/revoke-others",
            post(http_auth_revoke_others),
        )
        .route("/auth/sessions/{id}", delete(http_auth_revoke_session))
        .route("/status", get(http_status))
        .route("/config", get(http_config).put(http_update_config))
        .route("/config/render", post(http_render))
        .route("/profiles", get(http_profiles).post(http_create_profile))
        .route("/profiles/import", post(http_import_profile))
        .route("/profiles/{id}", delete(http_delete_profile))
        .route("/profiles/{id}/select", post(http_select_profile))
        .route(
            "/profiles/{id}/content",
            get(http_profile_content).put(http_update_profile_content),
        )
        .route("/profiles/{id}/update", put(http_update_profile))
        .route("/subscriptions/{id}/update", post(http_update_subscription))
        .route("/subscriptions/update", post(http_update_all_subscriptions))
        .route("/rules", get(http_rules).put(http_update_rules))
        .route("/core/start", post(http_core_start))
        .route("/core/stop", post(http_core_stop))
        .route("/core/reload", post(http_core_reload))
        .route("/core/status", get(http_core_status))
        .route("/core/update", get(http_core_update_status))
        .route("/core/update/check", post(http_check_core_update))
        .route("/core/install", post(http_install_core))
        .route("/core/rollback", post(http_rollback_core))
        .route("/core/tun-permission", get(http_tun_permission))
        .route("/runtime/version", get(http_runtime_version))
        .route("/runtime/health", get(http_runtime_health))
        .route("/runtime/ip-info", get(http_runtime_ip_info))
        .route("/runtime/proxies", get(http_runtime_proxies))
        .route("/runtime/rules", get(http_runtime_rules))
        .route("/runtime/proxies/select", post(http_runtime_select_proxy))
        .route("/runtime/delay", post(http_runtime_delay))
        .route("/runtime/delay/stream", post(http_runtime_delay_stream))
        .route("/runtime/providers", get(http_runtime_providers))
        .route(
            "/runtime/providers/refresh",
            post(http_runtime_provider_refresh),
        )
        .route(
            "/runtime/mode",
            get(http_runtime_mode).put(http_runtime_set_mode),
        )
        .route(
            "/runtime/connections",
            get(http_runtime_connections).delete(http_runtime_close_all_connections),
        )
        .route(
            "/runtime/connections/{id}",
            delete(http_runtime_close_connection),
        )
        .route("/runtime/logs", get(http_runtime_logs))
        .route("/runtime/traffic", get(http_runtime_traffic))
        .route("/tun", get(http_tun).put(http_update_tun))
        .route(
            "/system-proxy",
            get(http_system_proxy).put(http_update_system_proxy),
        )
        .route("/proxy-controls", get(http_proxy_controls))
        .route("/webdav", get(http_webdav).put(http_update_webdav))
        .route("/webdav/backup", post(http_webdav_backup))
        .route("/webdav/restore", post(http_webdav_restore))
        .route("/updates", get(http_update_status))
        .route("/updates/check", post(http_update_check))
        .route("/updates/apply", post(http_update_apply))
        .route("/updates/install", post(http_update_install))
        .route("/updates/rollback", post(http_update_rollback))
        .route("/helper", get(http_helper_status))
        .route("/geo", get(http_geo_status))
        .route("/geo/update", post(http_geo_update))
        .route("/geo/rollback", post(http_geo_rollback))
        .route("/events", get(http_events))
}

pub fn pac_router(daemon: Arc<Daemon>) -> Router {
    Router::new()
        .route("/pac", get(http_pac))
        .with_state(daemon)
}

async fn http_pac(State(daemon): State<Arc<Daemon>>) -> impl IntoResponse {
    let config = daemon.raw_config().await;
    pac_response(&config)
}

pub(crate) fn pac_response(config: &AppConfig) -> Response {
    let mixed_port = config.network.mixed_port.to_string();
    let socks_port = config.network.socks_port.to_string();
    let http_port = config.network.http_port.to_string();
    let body = config
        .system_proxy
        .pac_content
        .replace("%mixed-port%", &mixed_port)
        .replace("%socks-port%", &socks_port)
        .replace("%http-port%", &http_port);
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-ns-proxy-autoconfig"),
        )],
        body,
    )
        .into_response()
}

async fn handle_rpc(daemon: Arc<Daemon>, request: RpcRequest) -> RpcResponse {
    let id = request.id;
    match dispatch_rpc(&daemon, request).await {
        Ok(value) => RpcResponse::success(id, value),
        Err(error) => RpcResponse::failure(id, error),
    }
}

async fn dispatch_rpc(daemon: &Arc<Daemon>, request: RpcRequest) -> ApiResult<serde_json::Value> {
    match request.method.as_str() {
        method::PING => to_value(daemon.ping().await),
        method::STATUS => to_value(daemon.status().await),
        method::SHUTDOWN => {
            daemon.request_shutdown();
            Ok(serde_json::json!({"ok": true}))
        }
        method::EVENTS => Ok(serde_json::json!({"events": []})),
        method::CONFIG_GET => to_value(daemon.config_redacted().await),
        method::CONFIG_UPDATE => {
            let config = request.decode_params::<AppConfig>()?;
            to_value(daemon.update_config(config).await?)
        }
        method::CONFIG_RENDER => {
            let render = request.decode_params::<RenderRequest>()?;
            to_value(daemon.render(render).await?)
        }
        method::AUTH_STATUS => to_value(daemon.auth.status(false).await),
        method::AUTH_SETUP => {
            let setup = request.decode_params::<AuthSetupRequest>()?;
            daemon.auth.setup_password(&setup.password).await?;
            to_value(AuthStatus {
                configured: true,
                authenticated: false,
            })
        }
        method::AUTH_CHANGE_PASSWORD => {
            let change = request.decode_params::<AuthPasswordChangeRequest>()?;
            daemon
                .auth
                .change_password(&change.current_password, &change.new_password, None)
                .await?;
            to_value(AuthStatus {
                configured: true,
                authenticated: false,
            })
        }
        method::AUTH_SESSIONS => to_value(daemon.auth.sessions(None).await),
        method::AUTH_SESSION_REVOKE => {
            let revoke = request.decode_params::<AuthRevokeRequest>()?;
            to_value(daemon.auth.revoke(&revoke.id, None).await?)
        }
        method::PROFILES_LIST => to_value(daemon.list_profiles().await),
        method::PROFILE_IMPORT => {
            let import = request.decode_params::<ProfileImportRequest>()?;
            to_value(daemon.import_profile(import).await?)
        }
        method::PROFILE_CREATE => {
            let create = request.decode_params::<ProfileCreateRequest>()?;
            to_value(daemon.create_profile(create).await?)
        }
        method::PROFILE_UPDATE => {
            let update = request.decode_params::<ProfileUpdateRequest>()?;
            to_value(daemon.update_profile(update).await?)
        }
        method::PROFILE_DELETE => {
            let params = request.decode_params::<IdParams>()?;
            daemon.delete_profile(&params.id).await?;
            Ok(serde_json::json!({"deleted": params.id}))
        }
        method::PROFILE_SELECT => {
            let params = request.decode_params::<IdParams>()?;
            daemon.select_profile(&params.id).await?;
            Ok(serde_json::json!({"selected": params.id}))
        }
        method::PROFILE_CONTENT_GET => {
            let params = request.decode_params::<IdParams>()?;
            to_value(daemon.profile_content(&params.id).await?)
        }
        method::PROFILE_CONTENT_UPDATE => {
            let params = request.decode_params::<ContentParams>()?;
            to_value(
                daemon
                    .update_profile_content(&params.id, params.content)
                    .await?,
            )
        }
        method::SUBSCRIPTION_UPDATE => {
            let params = request.decode_params::<IdParams>()?;
            to_value(daemon.update_subscription(&params.id).await?)
        }
        method::SUBSCRIPTION_UPDATE_ALL => to_value(daemon.update_all_subscriptions().await?),
        method::RULES_GET => to_value(daemon.get_rules().await),
        method::RULES_UPDATE => {
            let update = request.decode_params::<RulesUpdateRequest>()?;
            to_value(daemon.update_rules(update).await?)
        }
        method::CORE_START => to_value(daemon.start_core().await?),
        method::CORE_STOP => to_value(daemon.stop_core().await?),
        method::CORE_RELOAD => to_value(daemon.reload_core().await?),
        method::CORE_STATUS => to_value(daemon.core_status().await),
        method::CORE_UPDATE_CHECK => to_value(daemon.check_core_update().await?),
        method::CORE_INSTALL => {
            let install = request.decode_params::<CoreInstallRequest>()?;
            to_value(daemon.install_core(install).await?)
        }
        method::CORE_ROLLBACK => {
            let rollback = request.decode_params::<CoreRollbackRequest>()?;
            to_value(daemon.rollback_core(rollback).await?)
        }
        method::CORE_UPDATE_STATUS => to_value(daemon.core_update_status().await),
        method::CORE_TUN_PERMISSION => to_value(daemon.tun_permission().await),
        method::RUNTIME_VERSION => to_value(daemon.runtime_version().await?),
        method::RUNTIME_HEALTH => to_value(daemon.runtime_health().await?),
        method::RUNTIME_IP_INFO => to_value(daemon.runtime_ip_info().await?),
        method::RUNTIME_PROXIES => to_value(daemon.runtime_proxies().await?),
        method::RUNTIME_RULES => to_value(daemon.runtime_rules().await?),
        method::RUNTIME_PROXY_SELECT => {
            let select = request.decode_params::<RuntimeSelectRequest>()?;
            to_value(daemon.select_runtime_proxy(select).await?)
        }
        method::RUNTIME_MODE_GET => to_value(daemon.runtime_mode().await?),
        method::RUNTIME_MODE_SET => {
            let mode = request.decode_params::<RuntimeMode>()?;
            to_value(daemon.set_runtime_mode(mode.mode).await?)
        }
        method::RUNTIME_CONNECTIONS => to_value(daemon.runtime_connections().await?),
        method::RUNTIME_CONNECTION_CLOSE => {
            let params = request.decode_params::<IdParams>()?;
            to_value(daemon.close_runtime_connection(&params.id).await?)
        }
        method::RUNTIME_CONNECTIONS_CLOSE_ALL => {
            to_value(daemon.close_all_runtime_connections().await?)
        }
        method::RUNTIME_DELAY => {
            let delay = request.decode_params::<RuntimeDelayRequest>()?;
            to_value(daemon.runtime_delay(delay).await?)
        }
        method::RUNTIME_PROVIDERS => to_value(daemon.runtime_providers().await?),
        method::RUNTIME_PROVIDER_REFRESH => {
            let refresh = request.decode_params::<RuntimeProviderRefreshRequest>()?;
            to_value(daemon.refresh_runtime_provider(refresh).await?)
        }
        method::GEO_STATUS => to_value(daemon.geo_status().await),
        method::GEO_UPDATE => to_value(daemon.update_geo().await?),
        method::GEO_ROLLBACK => to_value(daemon.rollback_geo().await?),
        method::TUN_GET => to_value(daemon.raw_config().await.tun),
        method::TUN_UPDATE => {
            let update = request.decode_params::<TunUpdateRequest>()?;
            to_value(daemon.update_tun(update).await?)
        }
        method::SYSTEM_PROXY_GET => to_value(daemon.raw_config().await.system_proxy),
        method::SYSTEM_PROXY_UPDATE => {
            let update = request.decode_params::<SystemProxyUpdateRequest>()?;
            to_value(daemon.update_system_proxy(update).await?)
        }
        method::PROXY_CONTROLS => to_value(daemon.proxy_controls_status().await),
        method::WEBDAV_GET => to_value(daemon.config_redacted().await.webdav),
        method::WEBDAV_UPDATE => {
            let update = request.decode_params::<WebDavConfig>()?;
            to_value(daemon.update_webdav(update).await?)
        }
        method::WEBDAV_BACKUP => {
            let request = request.decode_params::<relaydeck_protocol::WebDavBackupRequest>()?;
            to_value(daemon.webdav_backup(request).await?)
        }
        method::WEBDAV_RESTORE => {
            let request = request.decode_params::<relaydeck_protocol::WebDavRestoreRequest>()?;
            to_value(daemon.webdav_restore(request).await?)
        }
        method::UPDATE_CHECK => to_value(daemon.check_for_update().await?),
        method::UPDATE_APPLY => to_value(daemon.apply_update().await?),
        method::UPDATE_INSTALL => to_value(daemon.install_staged_update().await?),
        method::UPDATE_ROLLBACK => to_value(daemon.rollback_update().await?),
        method::UPDATE_STATUS => to_value(daemon.update_status().await),
        _ => Err(ApiError::not_found(format!("method {}", request.method))),
    }
}

fn to_value<T: serde::Serialize>(value: T) -> ApiResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|error| ApiError::internal(error.to_string()))
}

async fn require_auth(daemon: &Daemon, headers: &HeaderMap) -> ApiResult<crate::auth::AuthContext> {
    let token = bearer_token(headers).ok_or_else(ApiError::unauthorized)?;
    daemon.auth.authenticate(token).await
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

async fn http_auth_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Json<AuthStatus> {
    let authenticated = match bearer_token(&headers) {
        Some(token) => daemon.auth.authenticate(token).await.is_ok(),
        None => false,
    };
    Json(daemon.auth.status(authenticated).await)
}

async fn http_auth_setup(
    State(daemon): State<Arc<Daemon>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<AuthSetupRequest>,
) -> Result<Json<AuthLoginResult>, (StatusCode, Json<ApiError>)> {
    if !peer.ip().is_loopback() {
        return Err(error_response(ApiError::new(
            ErrorCode::Forbidden,
            "password setup is only allowed from loopback",
        )));
    }
    Ok(Json(
        daemon
            .auth
            .setup(&request.password, request.device_name.as_deref())
            .await
            .map_err(error_response)?,
    ))
}

async fn http_auth_login(
    State(daemon): State<Arc<Daemon>>,
    Json(request): Json<AuthLoginRequest>,
) -> Result<Json<AuthLoginResult>, (StatusCode, Json<ApiError>)> {
    Ok(Json(
        daemon
            .auth
            .login(&request.password, request.device_name.as_deref())
            .await
            .map_err(error_response)?,
    ))
}

async fn http_auth_logout(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<AuthRevokeResult>, (StatusCode, Json<ApiError>)> {
    let auth = require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .auth
            .revoke(&auth.session_id, Some(&auth.session_id))
            .await
            .map_err(error_response)?,
    ))
}

async fn http_auth_change_password(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<AuthPasswordChangeRequest>,
) -> Result<Json<AuthStatus>, (StatusCode, Json<ApiError>)> {
    let auth = require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    daemon
        .auth
        .change_password(
            &request.current_password,
            &request.new_password,
            Some(&auth.session_id),
        )
        .await
        .map_err(error_response)?;
    Ok(Json(AuthStatus {
        configured: true,
        authenticated: true,
    }))
}

async fn http_auth_sessions(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<AuthSessions>, (StatusCode, Json<ApiError>)> {
    let auth = require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.auth.sessions(Some(&auth.session_id)).await))
}

async fn http_auth_revoke_session(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AuthRevokeResult>, (StatusCode, Json<ApiError>)> {
    let auth = require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .auth
            .revoke(&id, Some(&auth.session_id))
            .await
            .map_err(error_response)?,
    ))
}

async fn http_auth_revoke_others(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<AuthRevokeResult>, (StatusCode, Json<ApiError>)> {
    let auth = require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .auth
            .revoke_others(&auth.session_id)
            .await
            .map_err(error_response)?,
    ))
}

fn error_response(error: ApiError) -> (StatusCode, Json<ApiError>) {
    let status = match error.code {
        ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
        ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
        ErrorCode::Forbidden => StatusCode::FORBIDDEN,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Conflict => StatusCode::CONFLICT,
        ErrorCode::Unavailable | ErrorCode::Core | ErrorCode::Privileged => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        ErrorCode::Internal | ErrorCode::Update => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(error))
}

async fn health() -> &'static str {
    "ok\n"
}

async fn placeholder_ui() -> Html<&'static str> {
    Html(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>RelayDeck</title>
<style>body{font:14px system-ui;background:#111;color:#eee;padding:2rem}code{color:#8bd}</style>
</head><body><h1>RelayDeck daemon</h1>
<p>WebUI assets were not found. Build <code>apps/web</code> and restart with <code>--web-dist apps/web/dist</code>.</p>
<p>API health: <code>/healthz</code></p></body></html>"#,
    )
}

async fn http_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::DaemonStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.status().await))
}

async fn http_config(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<AppConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.config_redacted().await))
}

async fn http_update_config(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(config): Json<AppConfig>,
) -> Result<Json<ConfigUpdateResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.update_config(config).await.map_err(error_response)?,
    ))
}

async fn http_render(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RenderRequest>,
) -> Result<Json<relaydeck_protocol::RenderResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.render(request).await.map_err(error_response)?))
}

async fn http_profiles(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<Vec<relaydeck_protocol::Profile>>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.list_profiles().await))
}

async fn http_create_profile(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<ProfileCreateRequest>,
) -> Result<Json<relaydeck_protocol::Profile>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .create_profile(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_import_profile(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<ProfileImportRequest>,
) -> Result<Json<ProfileImportResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .import_profile(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_update_profile(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut request): Json<ProfileUpdateRequest>,
) -> Result<Json<relaydeck_protocol::Profile>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    request.id = id;
    Ok(Json(
        daemon
            .update_profile(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_delete_profile(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    daemon.delete_profile(&id).await.map_err(error_response)?;
    Ok(Json(serde_json::json!({"deleted": id})))
}

async fn http_select_profile(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    daemon.select_profile(&id).await.map_err(error_response)?;
    Ok(Json(serde_json::json!({"selected": id})))
}

async fn http_profile_content(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::ProfileContent>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.profile_content(&id).await.map_err(error_response)?,
    ))
}

async fn http_update_profile_content(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(content): Json<ContentBody>,
) -> Result<Json<relaydeck_protocol::ProfileContent>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .update_profile_content(&id, content.content)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_update_subscription(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::SubscriptionUpdateResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .update_subscription(&id)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_update_all_subscriptions(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<Vec<relaydeck_protocol::SubscriptionUpdateResult>>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .update_all_subscriptions()
            .await
            .map_err(error_response)?,
    ))
}

async fn http_rules(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<Vec<relaydeck_protocol::Rule>>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.get_rules().await))
}

async fn http_update_rules(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RulesUpdateRequest>,
) -> Result<Json<Vec<relaydeck_protocol::Rule>>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.update_rules(request).await.map_err(error_response)?,
    ))
}

async fn http_core_start(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::CoreStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.start_core().await.map_err(error_response)?))
}

async fn http_core_stop(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::CoreStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.stop_core().await.map_err(error_response)?))
}

async fn http_core_reload(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::CoreStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.reload_core().await.map_err(error_response)?))
}

async fn http_core_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::CoreStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.core_status().await))
}

async fn http_core_update_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<CoreUpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.core_update_status().await))
}

async fn http_check_core_update(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<CoreUpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.check_core_update().await.map_err(error_response)?,
    ))
}

async fn http_install_core(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<CoreInstallRequest>,
) -> Result<Json<CoreUpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.install_core(request).await.map_err(error_response)?,
    ))
}

async fn http_rollback_core(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<CoreRollbackRequest>,
) -> Result<Json<CoreUpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .rollback_core(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_tun_permission(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<TunPermissionStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.tun_permission().await))
}

async fn http_runtime_version(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeVersion>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.runtime_version().await.map_err(error_response)?,
    ))
}

async fn http_runtime_health(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeHealth>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.runtime_health().await.map_err(error_response)?))
}

async fn http_runtime_ip_info(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeIpInfo>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.runtime_ip_info().await.map_err(error_response)?,
    ))
}

async fn http_runtime_proxies(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeProxies>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.runtime_proxies().await.map_err(error_response)?,
    ))
}

async fn http_runtime_rules(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeRules>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.runtime_rules().await.map_err(error_response)?))
}

async fn http_runtime_select_proxy(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RuntimeSelectRequest>,
) -> Result<Json<RuntimeSelectionResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .select_runtime_proxy(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_delay(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RuntimeDelayRequest>,
) -> Result<Json<RuntimeDelayResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .runtime_delay(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_delay_stream(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RuntimeDelayRequest>,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>>,
    (StatusCode, Json<ApiError>),
> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    if request.name.trim().is_empty() {
        return Err(error_response(ApiError::bad_request(
            "proxy name must not be empty",
        )));
    }
    let (event_sender, event_receiver) =
        tokio::sync::mpsc::channel::<Result<SseEvent, Infallible>>(128);
    let (progress_sender, mut progress_receiver) =
        tokio::sync::mpsc::channel::<RuntimeDelayNode>(64);
    let progress_events = event_sender.clone();
    let progress_forwarder = tokio::spawn(async move {
        while let Some(node) = progress_receiver.recv().await {
            let event = SseEvent::default()
                .event("delay")
                .data(serde_json::to_string(&node).unwrap_or_default());
            if progress_events.send(Ok(event)).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let result = daemon.runtime_delay_stream(request, progress_sender).await;
        let _ = progress_forwarder.await;
        let event = match result {
            Ok(result) => SseEvent::default()
                .event("done")
                .data(serde_json::to_string(&result).unwrap_or_default()),
            Err(error) => SseEvent::default()
                .event("error")
                .data(serde_json::to_string(&error).unwrap_or_default()),
        };
        let _ = event_sender.send(Ok(event)).await;
    });
    Ok(Sse::new(ReceiverStream::new(event_receiver)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

async fn http_runtime_providers(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeProviders>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.runtime_providers().await.map_err(error_response)?,
    ))
}

async fn http_runtime_provider_refresh(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RuntimeProviderRefreshRequest>,
) -> Result<Json<RuntimeProviders>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .refresh_runtime_provider(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_mode(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeMode>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.runtime_mode().await.map_err(error_response)?))
}

async fn http_runtime_set_mode(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<RuntimeMode>,
) -> Result<Json<RuntimeMode>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .set_runtime_mode(request.mode)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_connections(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeConnections>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.runtime_connections().await.map_err(error_response)?,
    ))
}

async fn http_runtime_close_all_connections(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<RuntimeCloseResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .close_all_runtime_connections()
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_close_connection(
    State(daemon): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<RuntimeCloseResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .close_runtime_connection(&id)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_runtime_logs(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Query(params): Query<LogParams>,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>>,
    (StatusCode, Json<ApiError>),
> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    let config = daemon.raw_config().await;
    let client = daemon.runtime_client(&config).map_err(error_response)?;
    let level = params.level.as_deref().unwrap_or("info");
    let stream = client
        .log_stream(level)
        .await
        .map_err(|error| error_response(ApiError::new(ErrorCode::Core, error.to_string())))?;
    let (sender, receiver) = tokio::sync::mpsc::channel(128);
    tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let (event, failed) = match item {
                Ok(entry) => (
                    SseEvent::default()
                        .event("log")
                        .data(serde_json::to_string(&entry).unwrap_or_default()),
                    false,
                ),
                Err(error) => (
                    SseEvent::default()
                        .event("error")
                        .data(serde_json::json!({"message": error.to_string()}).to_string()),
                    true,
                ),
            };
            if sender.send(Ok(event)).await.is_err() || failed {
                break;
            }
        }
    });
    Ok(Sse::new(ReceiverStream::new(receiver)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

async fn http_runtime_traffic(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>>,
    (StatusCode, Json<ApiError>),
> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    let config = daemon.raw_config().await;
    let client = daemon.runtime_client(&config).map_err(error_response)?;
    let stream = client
        .traffic_stream()
        .await
        .map_err(|error| error_response(ApiError::new(ErrorCode::Core, error.to_string())))?;
    let (sender, receiver) = tokio::sync::mpsc::channel(512);
    tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let (event, failed) = match item {
                Ok(traffic) => (
                    SseEvent::default()
                        .event("traffic")
                        .data(serde_json::to_string(&traffic).unwrap_or_default()),
                    false,
                ),
                Err(error) => (
                    SseEvent::default()
                        .event("error")
                        .data(serde_json::json!({"message": error.to_string()}).to_string()),
                    true,
                ),
            };
            if sender.send(Ok(event)).await.is_err() || failed {
                break;
            }
        }
    });
    Ok(Sse::new(ReceiverStream::new(receiver)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

async fn http_tun(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<TunConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.raw_config().await.tun))
}

async fn http_update_tun(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<TunUpdateRequest>,
) -> Result<Json<TunConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.update_tun(request).await.map_err(error_response)?,
    ))
}

async fn http_system_proxy(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::SystemProxyConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.raw_config().await.system_proxy))
}

async fn http_update_system_proxy(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<SystemProxyUpdateRequest>,
) -> Result<Json<relaydeck_protocol::SystemProxyConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .update_system_proxy(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_proxy_controls(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::ProxyControlsStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.proxy_controls_status().await))
}

async fn http_webdav(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<WebDavConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.config_redacted().await.webdav))
}

async fn http_update_webdav(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<WebDavConfig>,
) -> Result<Json<WebDavConfig>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .update_webdav(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_webdav_backup(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<relaydeck_protocol::WebDavBackupRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .webdav_backup(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_webdav_restore(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
    Json(request): Json<relaydeck_protocol::WebDavRestoreRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .webdav_restore(request)
            .await
            .map_err(error_response)?,
    ))
}

async fn http_update_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::UpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.update_status().await))
}

async fn http_update_check(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::UpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.check_for_update().await.map_err(error_response)?,
    ))
}

async fn http_update_apply(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::UpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.apply_update().await.map_err(error_response)?))
}

async fn http_update_install(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::UpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon
            .install_staged_update()
            .await
            .map_err(error_response)?,
    ))
}

async fn http_update_rollback(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::UpdateStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(
        daemon.rollback_update().await.map_err(error_response)?,
    ))
}

async fn http_helper_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<relaydeck_protocol::HelperStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.helper_status().await))
}

async fn http_geo_status(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<GeoStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.geo_status().await))
}

async fn http_geo_update(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<GeoUpdateResult>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.update_geo().await.map_err(error_response)?))
}

async fn http_geo_rollback(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<Json<GeoStatus>, (StatusCode, Json<ApiError>)> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    Ok(Json(daemon.rollback_geo().await.map_err(error_response)?))
}

async fn http_events(
    State(daemon): State<Arc<Daemon>>,
    headers: HeaderMap,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>>,
    (StatusCode, Json<ApiError>),
> {
    require_auth(&daemon, &headers)
        .await
        .map_err(error_response)?;
    let stream = BroadcastStream::new(daemon.subscribe_events()).filter_map(|event| {
        let event = event.ok()?;
        let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
        Some(Ok(SseEvent::default().event(event.kind).data(data)))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

fn set_socket_permissions(path: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use relaydeck_config::Paths;
    use tempfile::TempDir;
    use tower::ServiceExt;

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
    async fn require_auth_rejects_missing_token() {
        let (_root, daemon) = test_daemon().await;
        let headers = HeaderMap::new();
        assert!(require_auth(&daemon, &headers).await.is_err());
    }

    #[tokio::test]
    async fn require_auth_accepts_bearer_token() {
        let (_root, daemon) = test_daemon().await;
        let login = daemon
            .auth
            .setup("correct horse", Some("test"))
            .await
            .expect("setup auth");
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", login.token)
                .parse()
                .expect("authorization header"),
        );
        assert!(require_auth(&daemon, &headers).await.is_ok());
    }

    fn origin_headers(origin: &'static str, host: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
        headers.insert(header::HOST, HeaderValue::from_static(host));
        headers
    }

    #[test]
    fn origin_allowlist_accepts_configured_origin() {
        let allowed = parse_allowed_origins(&["http://127.0.0.1:6170".to_string()]);
        let headers = origin_headers("http://127.0.0.1:6170", "127.0.0.1:6170");
        assert!(origin_is_allowed(&headers, &allowed));
    }

    #[test]
    fn origin_allowlist_wildcard_accepts_any_origin() {
        let allowed = parse_allowed_origins(&["*".to_string()]);
        let headers = origin_headers("https://relaydeck.home-pc.internal", "127.0.0.1:6170");
        assert!(origin_is_allowed(&headers, &allowed));
        let preflight = origin_headers("https://relaydeck.work-pc.internal", "127.0.0.1:6170");
        assert!(origin_is_allowed(&preflight, &allowed));
    }

    #[test]
    fn origin_allowlist_rejects_unknown_origin() {
        let allowed = parse_allowed_origins(&["http://127.0.0.1:6170".to_string()]);
        let headers = origin_headers("https://evil.example", "127.0.0.1:6170");
        assert!(!origin_is_allowed(&headers, &allowed));
    }

    #[test]
    fn origin_allowlist_accepts_same_origin_without_explicit_entry() {
        let allowed = parse_allowed_origins(&[]);
        let headers = origin_headers("http://127.0.0.1:6170", "127.0.0.1:6170");
        assert!(origin_is_allowed(&headers, &allowed));
    }

    #[test]
    fn origin_allowlist_accepts_requests_without_origin() {
        let allowed = parse_allowed_origins(&[]);
        assert!(origin_is_allowed(&HeaderMap::new(), &allowed));
    }

    #[test]
    fn origin_allowlist_ignores_invalid_entries() {
        let allowed = parse_allowed_origins(&[
            "http://127.0.0.1:6170".to_string(),
            "bad origin\n".to_string(),
        ]);
        assert_eq!(allowed.len(), 1);
    }

    #[test]
    fn http_profile_content_body_uses_path_id() {
        let body: ContentBody =
            serde_json::from_str(r#"{"content":"proxies: []\n"}"#).expect("content body");
        assert_eq!(body.content, "proxies: []\n");
    }

    fn set_fixture_mtime_to_epoch(path: &std::path::Path) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open fixture");
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))
            .expect("set fixture mtime");
    }

    async fn web_ui_request(
        dist: &std::path::Path,
        uri: &str,
        if_modified_since: &str,
    ) -> Response {
        web_ui_router(dist)
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::IF_MODIFIED_SINCE, if_modified_since)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response")
    }

    #[tokio::test]
    async fn web_ui_html_ignores_stale_validators_and_disables_cache() {
        let dist = tempfile::tempdir().expect("temp dir");
        let index = dist.path().join("index.html");
        std::fs::write(&index, "<html>new ui</html>").expect("index fixture");
        set_fixture_mtime_to_epoch(&index);

        let response = web_ui_request(dist.path(), "/", "Thu, 01 Jan 1970 00:00:01 GMT").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("cache-control"),
            "no-store, no-cache, must-revalidate"
        );
        assert!(response.headers().get(header::LAST_MODIFIED).is_none());
        assert!(response.headers().get(header::ETAG).is_none());
        let body = to_bytes(response.into_body(), 1024).await.expect("body");
        assert_eq!(body.as_ref(), b"<html>new ui</html>");
    }

    #[tokio::test]
    async fn web_ui_assets_revalidate_instead_of_returning_stale_304() {
        let dist = tempfile::tempdir().expect("temp dir");
        std::fs::write(dist.path().join("index.html"), "<html>new ui</html>")
            .expect("index fixture");
        let assets = dist.path().join("assets");
        std::fs::create_dir_all(&assets).expect("assets dir");
        let asset = assets.join("index-new.js");
        std::fs::write(&asset, "console.log('new ui');").expect("asset fixture");
        set_fixture_mtime_to_epoch(&asset);

        let response = web_ui_request(
            dist.path(),
            "/assets/index-new.js",
            "Thu, 01 Jan 1970 00:00:01 GMT",
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("cache-control"),
            "no-cache"
        );
        assert!(response.headers().get(header::LAST_MODIFIED).is_none());
        assert!(response.headers().get(header::ETAG).is_none());
        let body = to_bytes(response.into_body(), 1024).await.expect("body");
        assert_eq!(body.as_ref(), b"console.log('new ui');");
    }

    #[tokio::test]
    async fn web_ui_spa_fallback_returns_uncached_html() {
        let dist = tempfile::tempdir().expect("temp dir");
        let index = dist.path().join("index.html");
        std::fs::write(&index, "<html>spa entry</html>").expect("index fixture");
        set_fixture_mtime_to_epoch(&index);

        let response =
            web_ui_request(dist.path(), "/profiles", "Thu, 01 Jan 1970 00:00:01 GMT").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("cache-control"),
            "no-store, no-cache, must-revalidate"
        );
        assert!(response.headers().get(header::LAST_MODIFIED).is_none());
        let body = to_bytes(response.into_body(), 1024).await.expect("body");
        assert_eq!(body.as_ref(), b"<html>spa entry</html>");
    }
}
