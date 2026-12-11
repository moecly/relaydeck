//! Narrow privileged operations used by the daemon.
//!
//! The helper never accepts arbitrary commands. It only handles the operations
//! in [`HelperRequest`]. The daemon talks to it over a Unix socket with mode
//! 0600; systemd is responsible for starting the helper with the required
//! capabilities.

use std::path::{Path, PathBuf};

use relaydeck_protocol::{SystemProxyConfig, TunConfig};
use serde::{Deserialize, Serialize};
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
    },
    InstallUserService {
        binary: String,
        config_file: String,
    },
    UninstallUserService,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub changed: bool,
}

impl HelperResponse {
    pub fn ok(message: impl Into<String>, changed: bool) -> Self {
        Self {
            ok: true,
            message: message.into(),
            changed,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            changed: false,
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
        HelperRequest::SystemProxy { enabled, config } => {
            apply_system_proxy(enabled, &config).await
        }
        HelperRequest::InstallUserService {
            binary,
            config_file,
        } => install_user_service(&binary, &config_file).await,
        HelperRequest::UninstallUserService => uninstall_user_service().await,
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
    let action = if enabled { "up" } else { "down" };
    let mut commands = vec![vec![
        "ip".to_string(),
        "link".to_string(),
        "set".to_string(),
        config.device.clone(),
        action.to_string(),
    ]];
    if enabled {
        commands.push(vec![
            "sysctl".to_string(),
            "-w".to_string(),
            "net.ipv4.ip_forward=1".to_string(),
        ]);
    }
    run_commands(&commands).await?;
    Ok(HelperResponse::ok(
        format!("TUN device {} set {action}", config.device),
        true,
    ))
}

pub async fn apply_system_proxy(
    enabled: bool,
    config: &SystemProxyConfig,
) -> HelperResult<HelperResponse> {
    let commands = system_proxy_commands(enabled, config);
    run_commands(&commands).await?;
    Ok(HelperResponse::ok(
        if enabled {
            "system proxy enabled"
        } else {
            "system proxy disabled"
        },
        true,
    ))
}

pub fn system_proxy_commands(enabled: bool, config: &SystemProxyConfig) -> Vec<Vec<String>> {
    let http = strip_scheme(&config.http_proxy);
    let https = strip_scheme(&config.https_proxy);
    let mut commands = Vec::new();
    if enabled {
        commands.extend([
            gsettings("org.gnome.system.proxy mode 'manual'"),
            gsettings(&format!("org.gnome.system.proxy.http host '{}'", http.0)),
            gsettings(&format!("org.gnome.system.proxy.http port {}", http.1)),
            gsettings(&format!("org.gnome.system.proxy.https host '{}'", https.0)),
            gsettings(&format!("org.gnome.system.proxy.https port {}", https.1)),
        ]);
        if !config.bypass.is_empty() {
            commands.push(gsettings(&format!(
                "org.gnome.system.proxy ignore-hosts '{}'",
                config.bypass.join(",")
            )));
        }
    } else {
        commands.push(gsettings("org.gnome.system.proxy mode 'none'"));
    }
    commands
}

pub async fn install_user_service(binary: &str, config_file: &str) -> HelperResult<HelperResponse> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| HelperError::Operation("HOME is not set".into()))?;
    let unit_dir = home.join(".config/systemd/user");
    std::fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("relaydeck.service");
    let unit = format!(
        "[Unit]\nDescription=RelayDeck proxy daemon\nAfter=network-online.target\n\n[Service]\nType=simple\nExecStart={binary} daemon --foreground --config {config_file}\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
    );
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
    ])
    .await?;
    Ok(HelperResponse::ok(
        format!("installed {}", unit_path.display()),
        true,
    ))
}

pub async fn uninstall_user_service() -> HelperResult<HelperResponse> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| HelperError::Operation("HOME is not set".into()))?;
    let unit_path = home.join(".config/systemd/user/relaydeck.service");
    if unit_path.exists() {
        std::fs::remove_file(&unit_path)?;
    }
    let _ = run_commands(&[
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "disable".to_string(),
            "relaydeck.service".to_string(),
        ],
        vec![
            "systemctl".to_string(),
            "--user".to_string(),
            "daemon-reload".to_string(),
        ],
    ])
    .await;
    Ok(HelperResponse::ok("removed user service", true))
}

async fn run_commands(commands: &[Vec<String>]) -> HelperResult<()> {
    for command in commands {
        let Some(program) = command.first() else {
            continue;
        };
        let status = tokio::process::Command::new(program)
            .args(&command[1..])
            .status()
            .await
            .map_err(|error| {
                HelperError::Operation(format!("failed to execute {program}: {error}"))
            })?;
        if !status.success() {
            return Err(HelperError::Operation(format!(
                "command failed with {status}: {}",
                command.join(" ")
            )));
        }
    }
    Ok(())
}

fn gsettings(arguments: &str) -> Vec<String> {
    let mut command = vec!["gsettings".to_string(), "set".to_string()];
    command.extend(
        arguments
            .split_whitespace()
            .map(|argument| argument.trim_matches('\'').to_string()),
    );
    command
}

fn strip_scheme(value: &str) -> (String, u16) {
    let value = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
        .unwrap_or(value);
    let mut parts = value.split(':');
    let host = parts.next().unwrap_or("127.0.0.1").to_string();
    let port = parts
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(7890);
    (host, port)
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

    #[test]
    fn proxy_commands_include_host_and_port() {
        let config = SystemProxyConfig::default();
        let commands = system_proxy_commands(true, &config);
        let rendered = commands.iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert!(rendered.iter().any(|c| c.contains("127.0.0.1")));
        assert!(rendered.iter().any(|c| c.contains("7890")));
    }

    #[test]
    fn disable_proxy_uses_none_mode() {
        let commands = system_proxy_commands(false, &SystemProxyConfig::default());
        assert!(commands.iter().any(|c| c.join(" ").contains("mode none")));
    }
}
