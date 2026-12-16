//! Narrow privileged operations used by the daemon.
//!
//! The helper never accepts arbitrary commands. It only handles the operations
//! in [`HelperRequest`]. The daemon talks to it over a Unix socket with mode
//! 0600; systemd is responsible for starting the helper with the required
//! capabilities.

use std::path::{Path, PathBuf};
use std::time::Duration;

use relaydeck_protocol::{
    ServiceInfo, SystemProxyBackend, SystemProxyConfig, SystemProxyMode, TunConfig,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum HelperRequest {
    Status,
    Tun {
        enabled: bool,
        config: TunConfig,
    },
    SystemProxy {
        enabled: bool,
        config: SystemProxyConfig,
        #[serde(default)]
        pac_url: Option<String>,
    },
    InstallUserService {
        binary: String,
        #[serde(default)]
        home: Option<String>,
    },
    UninstallUserService,
    ServiceStatus,
    RestartUserService,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl HelperResponse {
    pub fn ok(message: impl Into<String>, changed: bool) -> Self {
        Self {
            ok: true,
            message: message.into(),
            changed,
            data: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            changed: false,
            data: None,
        }
    }

    pub fn ok_with_data(message: impl Into<String>, changed: bool, data: impl Serialize) -> Self {
        Self {
            ok: true,
            message: message.into(),
            changed,
            data: serde_json::to_value(data).ok(),
        }
    }
}

#[derive(Debug, Error)]
pub enum HelperError {
    #[error("helper I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("helper protocol error: {0}")]
    Protocol(String),
    #[error("helper operation failed: {0}")]
    Operation(String),
}

pub type HelperResult<T> = std::result::Result<T, HelperError>;

#[derive(Debug, Clone)]
pub struct HelperClient {
    socket_path: PathBuf,
}

impl HelperClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
        }
    }

    pub async fn call(&self, request: &HelperRequest) -> HelperResult<HelperResponse> {
        let mut stream = UnixStream::connect(&self.socket_path).await?;
        let mut payload = serde_json::to_vec(request)
            .map_err(|error| HelperError::Protocol(error.to_string()))?;
        payload.push(b'\n');
        stream.write_all(&payload).await?;
        stream.flush().await?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            return Err(HelperError::Protocol(
                "helper closed connection without a response".into(),
            ));
        }
        serde_json::from_str(&line).map_err(|error| HelperError::Protocol(error.to_string()))
    }
}

pub async fn serve(socket_path: &Path) -> HelperResult<()> {
    if socket_path.exists() {
        std::fs::remove_file(socket_path)?;
    }
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = UnixListener::bind(socket_path)?;
    set_socket_permissions(socket_path)?;
    tracing::info!(path = %socket_path.display(), "relaydeck helper listening");
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(error) = handle_connection(stream).await {
                tracing::warn!(%error, "helper connection failed");
            }
        });
    }
}

async fn handle_connection(stream: UnixStream) -> HelperResult<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        return Ok(());
    }
    let request: HelperRequest = serde_json::from_str(&line)
        .map_err(|error| HelperError::Protocol(format!("invalid request: {error}")))?;
    let response = dispatch(request).await;
    let mut response_payload =
        serde_json::to_vec(&response).map_err(|error| HelperError::Protocol(error.to_string()))?;
    response_payload.push(b'\n');
    reader.get_mut().write_all(&response_payload).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

pub async fn dispatch(request: HelperRequest) -> HelperResponse {
    let result = match request {
        HelperRequest::Status => Ok(HelperResponse::ok(
            format!(
                "helper running; tun={}; system_proxy={}",
                cfg!(target_os = "linux"),
                cfg!(target_os = "linux")
            ),
            false,
        )),
        HelperRequest::Tun { enabled, config } => apply_tun(enabled, &config).await,
        HelperRequest::SystemProxy {
            enabled,
            config,
            pac_url,
        } => apply_system_proxy(enabled, &config, pac_url.as_deref()).await,
        HelperRequest::InstallUserService { binary, home } => {
            install_user_service(&binary, home.as_deref()).await
        }
        HelperRequest::UninstallUserService => uninstall_user_service().await,
        HelperRequest::ServiceStatus => service_status().await,
        HelperRequest::RestartUserService => restart_user_service().await,
    };
    match result {
        Ok(response) => response,
        Err(error) => HelperResponse::error(error.to_string()),
    }
}

pub async fn apply_tun(enabled: bool, config: &TunConfig) -> HelperResult<HelperResponse> {
    if !cfg!(target_os = "linux") {
        return Err(HelperError::Operation(
            "TUN helper is implemented for Linux only".into(),
        ));
    }
    validate_tun_device(&config.device)?;
    // mihomo owns TUN device creation and routing. The helper only verifies
    // that the kernel state matches the requested control-plane state.
    let expected = enabled;
    let mut present = interface_exists(&config.device);
    let mut matched = present == expected;
    for _ in 0..50 {
        if matched {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        present = interface_exists(&config.device);
        matched = present == expected;
    }
    if !matched {
        let state = if present {
            "still exists"
        } else {
            "was not created"
        };
        return Err(HelperError::Operation(format!(
            "TUN device {} {state}; check that mihomo runs outside a private user namespace and has CAP_NET_ADMIN",
            config.device
        )));
    }
    Ok(HelperResponse::ok(
        if enabled {
            format!("verified TUN device {}", config.device)
        } else {
            format!("verified TUN device {} removal", config.device)
        },
        false,
    ))
}

fn interface_exists(device: &str) -> bool {
    // /proc/net/dev reflects the caller's network namespace and works inside
    // containers and `unshare -n`, where /sys/class/net can still expose the
    // mount-time namespace instead.
    let Ok(devices) = std::fs::read_to_string("/proc/net/dev") else {
        return false;
    };
    devices.lines().skip(2).any(|line| {
        line.split_once(':')
            .is_some_and(|(name, _)| name.trim() == device)
    })
}

pub async fn apply_system_proxy(
    enabled: bool,
    config: &SystemProxyConfig,
    pac_url: Option<&str>,
) -> HelperResult<HelperResponse> {
    let backend = resolve_system_proxy_backend(config.backend)?;
    let plan = system_proxy_plan(enabled, config, backend, pac_url)?;
    run_commands(&plan.required).await?;
    for command in &plan.optional {
        if let Err(error) = run_command(command).await {
            tracing::debug!(%error, "optional system proxy refresh failed");
        }
    }
    Ok(HelperResponse::ok(
        match (backend, enabled) {
            (SystemProxyBackend::Gnome, true) => "GNOME system proxy enabled",
            (SystemProxyBackend::Gnome, false) => "GNOME system proxy disabled",
            (SystemProxyBackend::Kde, true) => "KDE system proxy enabled",
            (SystemProxyBackend::Kde, false) => "KDE system proxy disabled",
            (SystemProxyBackend::Auto, _) => "system proxy updated",
        },
        true,
    ))
}

#[derive(Debug)]
struct SystemProxyCommandPlan {
    required: Vec<Vec<String>>,
    optional: Vec<Vec<String>>,
}

fn resolve_system_proxy_backend(backend: SystemProxyBackend) -> HelperResult<SystemProxyBackend> {
    match backend {
        SystemProxyBackend::Gnome | SystemProxyBackend::Kde => Ok(backend),
        SystemProxyBackend::Auto => detect_system_proxy_backend().ok_or_else(|| {
            HelperError::Operation(
                "no usable desktop proxy backend detected: install gsettings with the org.gnome.system.proxy schema or kwriteconfig6, or set system_proxy.backend".to_string(),
            )
        }),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SystemProxyBackendAvailability {
    gnome: bool,
    kde: bool,
}

fn detect_system_proxy_backend() -> Option<SystemProxyBackend> {
    detect_system_proxy_backend_with(|name| std::env::var(name).ok(), probe_system_proxy_backends)
}

fn detect_system_proxy_backend_with(
    env: impl Fn(&str) -> Option<String>,
    probe: impl FnOnce() -> SystemProxyBackendAvailability,
) -> Option<SystemProxyBackend> {
    if env("KDE_FULL_SESSION").is_some_and(|value| !value.is_empty()) {
        return Some(SystemProxyBackend::Kde);
    }
    if env("GNOME_DESKTOP_SESSION_ID").is_some_and(|value| !value.is_empty()) {
        return Some(SystemProxyBackend::Gnome);
    }
    let desktop = [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .into_iter()
    .filter_map(env)
    .collect::<Vec<_>>()
    .join(":")
    .to_ascii_lowercase();
    if desktop.contains("kde") || desktop.contains("plasma") {
        return Some(SystemProxyBackend::Kde);
    }
    if ["gnome", "unity", "cinnamon", "mate", "pantheon"]
        .iter()
        .any(|name| desktop.contains(name))
    {
        return Some(SystemProxyBackend::Gnome);
    }
    let availability = probe();
    if availability.gnome {
        Some(SystemProxyBackend::Gnome)
    } else if availability.kde {
        Some(SystemProxyBackend::Kde)
    } else {
        None
    }
}

fn probe_system_proxy_backends() -> SystemProxyBackendAvailability {
    SystemProxyBackendAvailability {
        gnome: gnome_proxy_backend_available(),
        kde: executable_in_path("kwriteconfig6"),
    }
}

fn gnome_proxy_backend_available() -> bool {
    let Ok(output) = std::process::Command::new("gsettings")
        .args(["list-schemas"])
        .output()
    else {
        return false;
    };
    output.status.success()
        && String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|schema| schema.trim() == "org.gnome.system.proxy")
}

fn executable_in_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| {
        let candidate = directory.join(program);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            return false;
        };
        if !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    })
}

pub fn system_proxy_commands(
    enabled: bool,
    config: &SystemProxyConfig,
    pac_url: Option<&str>,
) -> HelperResult<Vec<Vec<String>>> {
    let backend = resolve_system_proxy_backend(config.backend)?;
    Ok(system_proxy_plan(enabled, config, backend, pac_url)?.required)
}

fn system_proxy_plan(
    enabled: bool,
    config: &SystemProxyConfig,
    backend: SystemProxyBackend,
    pac_url: Option<&str>,
) -> HelperResult<SystemProxyCommandPlan> {
    match backend {
        SystemProxyBackend::Gnome => Ok(SystemProxyCommandPlan {
            required: gnome_proxy_commands(enabled, config, pac_url)?,
            optional: Vec::new(),
        }),
        SystemProxyBackend::Kde => kde_proxy_plan(enabled, config, pac_url),
        SystemProxyBackend::Auto => unreachable!("auto backend must be resolved first"),
    }
}

fn gnome_proxy_commands(
    enabled: bool,
    config: &SystemProxyConfig,
    pac_url: Option<&str>,
) -> HelperResult<Vec<Vec<String>>> {
    if !enabled {
        return Ok(vec![
            gsettings("org.gnome.system.proxy", "mode", "none"),
            gsettings("org.gnome.system.proxy", "autoconfig-url", ""),
        ]);
    }
    let mut commands = match config.mode {
        SystemProxyMode::Manual => {
            let http = strip_scheme(&config.http_proxy);
            let https = strip_scheme(&config.https_proxy);
            vec![
                gsettings("org.gnome.system.proxy", "mode", "manual"),
                gsettings("org.gnome.system.proxy.http", "host", &http.0),
                gsettings("org.gnome.system.proxy.http", "port", &http.1.to_string()),
                gsettings("org.gnome.system.proxy.https", "host", &https.0),
                gsettings("org.gnome.system.proxy.https", "port", &https.1.to_string()),
            ]
        }
        SystemProxyMode::Auto => {
            let pac_url = pac_url
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| {
                    HelperError::Operation("PAC URL is required for automatic system proxy".into())
                })?;
            vec![
                gsettings("org.gnome.system.proxy", "mode", "auto"),
                gsettings("org.gnome.system.proxy", "autoconfig-url", pac_url),
            ]
        }
    };
    if !config.bypass.is_empty() {
        commands.push(gsettings(
            "org.gnome.system.proxy",
            "ignore-hosts",
            &gvariant_string_array(&config.bypass),
        ));
    }
    Ok(commands)
}

fn kde_proxy_plan(
    enabled: bool,
    config: &SystemProxyConfig,
    pac_url: Option<&str>,
) -> HelperResult<SystemProxyCommandPlan> {
    let mut required = Vec::new();
    if enabled {
        match config.mode {
            SystemProxyMode::Manual => {
                let http = strip_scheme(&config.http_proxy);
                let https = strip_scheme(&config.https_proxy);
                required.push(kwriteconfig("ProxyType", "1"));
                required.push(kwriteconfig(
                    "httpProxy",
                    &format!("http://{}:{}", http.0, http.1),
                ));
                required.push(kwriteconfig(
                    "httpsProxy",
                    &format!("http://{}:{}", https.0, https.1),
                ));
            }
            SystemProxyMode::Auto => {
                let pac_url = pac_url
                    .filter(|url| !url.trim().is_empty())
                    .ok_or_else(|| {
                        HelperError::Operation(
                            "PAC URL is required for automatic system proxy".into(),
                        )
                    })?;
                required.push(kwriteconfig("ProxyType", "2"));
                required.push(kwriteconfig("Proxy Config Script", pac_url));
            }
        }
        required.push(kwriteconfig("NoProxyFor", &config.bypass.join(",")));
    } else {
        required.push(kwriteconfig("ProxyType", "0"));
    }
    let qdbus = if executable_in_path("qdbus6") {
        "qdbus6"
    } else {
        "qdbus"
    };
    let optional = vec![vec![
        qdbus.to_string(),
        "org.kde.KIO.Scheduler".to_string(),
        "/KIO/Scheduler".to_string(),
        "reparseSlaveConfiguration".to_string(),
        String::new(),
    ]];
    Ok(SystemProxyCommandPlan { required, optional })
}

fn gsettings(schema: &str, key: &str, value: &str) -> Vec<String> {
    vec![
        "gsettings".to_string(),
        "set".to_string(),
        schema.to_string(),
        key.to_string(),
        value.to_string(),
    ]
}

fn kwriteconfig(key: &str, value: &str) -> Vec<String> {
    vec![
        "kwriteconfig6".to_string(),
        "--file".to_string(),
        "kioslaverc".to_string(),
        "--group".to_string(),
        "Proxy Settings".to_string(),
        "--key".to_string(),
        key.to_string(),
        value.to_string(),
    ]
}

fn gvariant_string_array(values: &[String]) -> String {
    let contents = values
        .iter()
        .map(|value| {
            let escaped = value.replace('\\', "\\\\").replace('\'', "\\'");
            format!("'{escaped}'")
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{contents}]")
}

pub fn validate_tun_device(device: &str) -> HelperResult<()> {
    if device.is_empty()
        || device.len() > 32
        || device == "."
        || device == ".."
        || !device.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err(HelperError::Operation(format!(
            "invalid TUN device name: {device}"
        )));
    }
    Ok(())
}

fn strip_scheme(value: &str) -> (String, u16) {
    let value = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
        .unwrap_or(value);
    let (host, port) = value.rsplit_once(':').unwrap_or((value, "7890"));
    let port = port.parse().unwrap_or(7890);
    (host.to_string(), port)
}

async fn run_command(command: &[String]) -> HelperResult<()> {
    let Some(program) = command.first() else {
        return Ok(());
    };
    let status = tokio::process::Command::new(program)
        .args(&command[1..])
        .status()
        .await
        .map_err(|error| HelperError::Operation(format!("failed to execute {program}: {error}")))?;
    if !status.success() {
        return Err(HelperError::Operation(format!(
            "command failed with {status}: {}",
            command.join(" ")
        )));
    }
    Ok(())
}

async fn run_commands(commands: &[Vec<String>]) -> HelperResult<()> {
    for command in commands {
        run_command(command).await?;
    }
    Ok(())
}

pub async fn install_user_service(
    binary: &str,
    home: Option<&str>,
) -> HelperResult<HelperResponse> {
    let home_path = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| HelperError::Operation("HOME is not set".into()))?;
    let unit_dir = home_path.join(".config/systemd/user");
    std::fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("relaydeck.service");
    let unit = user_service_unit(binary, home);
    std::fs::write(&unit_path, unit)?;
    run_commands(&[
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "daemon-reload".to_string(),
        ],
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "enable".to_string(),
            "relaydeck.service".to_string(),
        ],
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "restart".to_string(),
            "relaydeck.service".to_string(),
        ],
    ])
    .await?;
    Ok(HelperResponse::ok(
        format!("installed {}", unit_path.display()),
        true,
    ))
}

pub fn user_service_unit(binary: &str, home: Option<&str>) -> String {
    let mut exec_start = quote_exec_arg(binary);
    if let Some(home) = home {
        exec_start.push_str(" --home ");
        exec_start.push_str(&quote_exec_arg(home));
    }
    exec_start.push_str(" daemon");
    format!(
        "[Unit]\nDescription=RelayDeck proxy daemon\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={exec_start}\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
    )
}

fn quote_exec_arg(value: &str) -> String {
    let escaped = value
        .replace('%', "%%")
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub async fn uninstall_user_service() -> HelperResult<HelperResponse> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| HelperError::Operation("HOME is not set".into()))?;
    let unit_path = home.join(".config/systemd/user/relaydeck.service");
    let _ = run_commands(&[
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "stop".to_string(),
            "relaydeck.service".to_string(),
        ],
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "disable".to_string(),
            "relaydeck.service".to_string(),
        ],
    ])
    .await;
    if unit_path.exists() {
        std::fs::remove_file(&unit_path)?;
    }
    let _ = run_commands(&[vec![
        "systemctl".to_string(),
        "--user".to_string(),
        "daemon-reload".to_string(),
    ]])
    .await;
    Ok(HelperResponse::ok("removed user service", true))
}

pub async fn restart_user_service() -> HelperResult<HelperResponse> {
    run_commands(&[vec![
        "systemctl".to_string(),
        "--user".to_string(),
        "restart".to_string(),
        "relaydeck.service".to_string(),
    ]])
    .await?;
    Ok(HelperResponse::ok("restarted relaydeck.service", true))
}

pub async fn service_status() -> HelperResult<HelperResponse> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| HelperError::Operation("HOME is not set".into()))?;
    let unit_path = home.join(".config/systemd/user/relaydeck.service");
    let installed = unit_path.exists();
    let running = tokio::process::Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "relaydeck.service"])
        .status()
        .await
        .map(|status| status.success())
        .unwrap_or(false);
    let info = ServiceInfo {
        installed,
        unit_path: installed.then(|| unit_path.display().to_string()),
        running,
    };
    Ok(HelperResponse::ok_with_data(
        if installed {
            "user service installed"
        } else {
            "user service not installed"
        },
        false,
        info,
    ))
}

fn set_socket_permissions(path: &Path) -> HelperResult<()> {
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

    fn gnome_config() -> SystemProxyConfig {
        SystemProxyConfig {
            backend: SystemProxyBackend::Gnome,
            bypass: vec!["localhost".to_string(), "*.example.com".to_string()],
            ..SystemProxyConfig::default()
        }
    }

    #[test]
    fn proxy_commands_include_host_and_port() {
        let commands = system_proxy_commands(true, &gnome_config(), None).expect("proxy commands");
        let rendered = commands.iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert!(rendered.iter().any(|c| c.contains("127.0.0.1")));
        assert!(rendered.iter().any(|c| c.contains("7890")));
    }

    #[test]
    fn disable_proxy_uses_none_mode() {
        let commands = system_proxy_commands(false, &gnome_config(), None).expect("proxy commands");
        assert!(commands.iter().any(|c| c.join(" ").contains("mode none")));
    }

    #[test]
    fn gnome_ignore_hosts_uses_gvariant_array() {
        let commands = system_proxy_commands(true, &gnome_config(), None).expect("proxy commands");
        let ignore = commands
            .iter()
            .find(|command| command.iter().any(|argument| argument == "ignore-hosts"))
            .expect("ignore-hosts command");
        assert_eq!(
            ignore.last().map(String::as_str),
            Some("['localhost', '*.example.com']")
        );
    }

    #[test]
    fn kde_backend_writes_kioslaverc() {
        let config = SystemProxyConfig {
            backend: SystemProxyBackend::Kde,
            ..SystemProxyConfig::default()
        };
        let plan =
            system_proxy_plan(true, &config, SystemProxyBackend::Kde, None).expect("proxy plan");
        let rendered = plan
            .required
            .iter()
            .map(|command| command.join(" "))
            .collect::<Vec<_>>();
        assert!(
            rendered
                .iter()
                .any(|command| command.contains("kwriteconfig6"))
        );
        assert!(rendered.iter().any(|command| command.contains("httpProxy")));
        assert!(
            rendered
                .iter()
                .any(|command| command.contains("ProxyType 1"))
        );
    }

    #[test]
    fn gnome_auto_proxy_uses_autoconfig_url() {
        let config = SystemProxyConfig {
            mode: SystemProxyMode::Auto,
            ..gnome_config()
        };
        let commands = system_proxy_commands(true, &config, Some("http://127.0.0.1:3210/pac"))
            .expect("proxy commands");
        let rendered = commands.iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert!(rendered.iter().any(|c| c.ends_with("mode auto")));
        assert!(
            rendered
                .iter()
                .any(|c| c.ends_with("autoconfig-url http://127.0.0.1:3210/pac"))
        );
    }

    #[test]
    fn kde_auto_proxy_uses_proxy_type_two_and_script_url() {
        let config = SystemProxyConfig {
            mode: SystemProxyMode::Auto,
            backend: SystemProxyBackend::Kde,
            ..SystemProxyConfig::default()
        };
        let plan = system_proxy_plan(
            true,
            &config,
            SystemProxyBackend::Kde,
            Some("http://127.0.0.1:3210/pac"),
        )
        .expect("proxy plan");
        let rendered = plan
            .required
            .iter()
            .map(|command| command.join(" "))
            .collect::<Vec<_>>();
        assert!(
            rendered
                .iter()
                .any(|command| command.ends_with("ProxyType 2"))
        );
        assert!(rendered.iter().any(|command| {
            command.contains("Proxy Config Script")
                && command.ends_with("http://127.0.0.1:3210/pac")
        }));
    }

    #[test]
    fn auto_backend_uses_desktop_environment_hints() {
        let kde_session = |name: &str| match name {
            "KDE_FULL_SESSION" => Some("true".to_string()),
            _ => None,
        };
        assert_eq!(
            detect_system_proxy_backend_with(kde_session, || {
                SystemProxyBackendAvailability::default()
            },),
            Some(SystemProxyBackend::Kde)
        );

        let plasma = |name: &str| match name {
            "XDG_SESSION_DESKTOP" => Some("plasma".to_string()),
            _ => None,
        };
        assert_eq!(
            detect_system_proxy_backend_with(plasma, SystemProxyBackendAvailability::default,),
            Some(SystemProxyBackend::Kde)
        );

        let gnome = |name: &str| match name {
            "XDG_CURRENT_DESKTOP" => Some("ubuntu:GNOME".to_string()),
            _ => None,
        };
        assert_eq!(
            detect_system_proxy_backend_with(gnome, SystemProxyBackendAvailability::default,),
            Some(SystemProxyBackend::Gnome)
        );
    }

    #[test]
    fn auto_backend_falls_back_when_desktop_is_unknown() {
        let niri = |name: &str| match name {
            "XDG_CURRENT_DESKTOP" | "XDG_SESSION_DESKTOP" | "DESKTOP_SESSION" => {
                Some("niri".to_string())
            }
            _ => None,
        };
        assert_eq!(
            detect_system_proxy_backend_with(niri, || SystemProxyBackendAvailability {
                gnome: true,
                kde: true,
            },),
            Some(SystemProxyBackend::Gnome)
        );
        assert_eq!(
            detect_system_proxy_backend_with(niri, || SystemProxyBackendAvailability {
                gnome: false,
                kde: true,
            },),
            Some(SystemProxyBackend::Kde)
        );
        assert_eq!(
            detect_system_proxy_backend_with(niri, SystemProxyBackendAvailability::default,),
            None
        );
    }

    #[test]
    fn automatic_proxy_requires_pac_url() {
        let config = SystemProxyConfig {
            mode: SystemProxyMode::Auto,
            ..gnome_config()
        };
        assert!(system_proxy_commands(true, &config, None).is_err());
    }

    #[test]
    fn user_service_unit_quotes_paths_and_uses_supported_cli() {
        let unit = user_service_unit("/opt/Relay Deck/relaydeck", Some("/home/test user"));
        assert!(
            unit.contains(
                "ExecStart=\"/opt/Relay Deck/relaydeck\" --home \"/home/test user\" daemon"
            )
        );
        assert!(!unit.contains("--foreground"));
    }

    #[test]
    fn tun_device_validation_rejects_paths_and_empty_names() {
        assert!(validate_tun_device("relaydeck0").is_ok());
        assert!(validate_tun_device("../utun").is_err());
        assert!(validate_tun_device("").is_err());
        assert!(validate_tun_device("utun/1").is_err());
    }

    #[test]
    fn proxy_address_parser_handles_scheme_and_port() {
        assert_eq!(
            strip_scheme("http://127.0.0.1:7899"),
            ("127.0.0.1".to_string(), 7899)
        );
        assert_eq!(strip_scheme("localhost"), ("localhost".to_string(), 7890));
    }
}
