use std::path::Path;
use std::path::PathBuf;

use async_trait::async_trait;
use relaydeck_protocol::{CoreConfig, CoreKind, CoreState, CoreStatus};
use tokio::process::{Child, Command};

use crate::engine::{CoreEngine, CoreError, CoreResult};

pub struct MihomoCore {
    child: Option<Child>,
    status: CoreStatus,
}

impl MihomoCore {
    pub fn new() -> Self {
        Self {
            child: None,
            status: CoreStatus {
                kind: CoreKind::Mihomo,
                message: "mihomo is stopped".to_string(),
                ..CoreStatus::default()
            },
        }
    }

    fn refresh_status(&mut self) {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.status.state = CoreState::Failed;
                    self.status.pid = None;
                    self.status.last_error = Some(format!("mihomo exited with {status}"));
                    self.status.message = "mihomo exited".to_string();
                    self.child = None;
                }
                Ok(None) => {}
                Err(error) => {
                    self.status.last_error = Some(error.to_string());
                }
            }
        }
    }
}

impl Default for MihomoCore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CoreEngine for MihomoCore {
    fn kind(&self) -> CoreKind {
        CoreKind::Mihomo
    }

    async fn status(&mut self) -> CoreStatus {
        self.refresh_status();
        self.status.clone()
    }

    async fn start(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus> {
        if self.child.is_some() {
            return Ok(self.status().await);
        }
        if config.binary.trim().is_empty() {
            return Err(CoreError::NotConfigured(
                "core.binary is empty; install mihomo or set core.binary".into(),
            ));
        }

        self.status.state = CoreState::Starting;
        self.status.message = "starting mihomo".to_string();
        let core_home = prepare_core_home(config_path)?;
        let mut command = Command::new(&config.binary);
        command.arg("-d").arg(&core_home).arg("-f").arg(config_path);
        command.args(&config.args);
        command.stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::inherit());
        command.stderr(std::process::Stdio::inherit());
        command.kill_on_drop(true);
        match command.spawn() {
            Ok(child) => {
                let pid = child.id();
                self.child = Some(child);
                self.status = CoreStatus {
                    state: CoreState::Running,
                    kind: CoreKind::Mihomo,
                    binary: Some(config.binary.clone()),
                    managed: config.managed,
                    channel: config.channel.clone(),
                    pid,
                    version: None,
                    message: format!("mihomo running with {}", config_path.display()),
                    last_error: None,
                };
                Ok(self.status.clone())
            }
            Err(error) => {
                let message = format!("failed to start mihomo: {error}");
                self.status.state = CoreState::Failed;
                self.status.message = message.clone();
                self.status.last_error = Some(message.clone());
                Err(CoreError::Process(message))
            }
        }
    }

    async fn stop(&mut self) -> CoreResult<CoreStatus> {
        self.status.state = CoreState::Stopping;
        self.status.message = "stopping mihomo".to_string();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        self.status = CoreStatus {
            state: CoreState::Stopped,
            kind: CoreKind::Mihomo,
            binary: self.status.binary.clone(),
            managed: self.status.managed,
            channel: self.status.channel.clone(),
            pid: None,
            version: None,
            message: "mihomo is stopped".to_string(),
            last_error: None,
        };
        Ok(self.status.clone())
    }

    async fn reload(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus> {
        // A full restart is intentionally used until the external controller
        // health check is available. It is safer than guessing a signal name
        // and leaves no stale process behind.
        self.stop().await?;
        self.start(config_path, config).await
    }

    async fn health(&mut self) -> CoreResult<bool> {
        self.refresh_status();
        Ok(self.status.state == CoreState::Running)
    }

    async fn validate(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<()> {
        validate_mihomo(config_path, config).await
    }
}

fn core_home(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn prepare_core_home(config_path: &Path) -> CoreResult<PathBuf> {
    let core_home = core_home(config_path);
    std::fs::create_dir_all(&core_home)?;
    crate::geo_bundle::seed_core_home(&core_home)?;
    Ok(core_home)
}

pub(crate) async fn validate_mihomo(config_path: &Path, config: &CoreConfig) -> CoreResult<()> {
    if !config.validate_config || config.binary.trim().is_empty() {
        return Ok(());
    }
    let core_home = prepare_core_home(config_path)?;
    let mut command = Command::new(&config.binary);
    command
        .arg("-d")
        .arg(&core_home)
        .arg("-t")
        .arg("-f")
        .arg(config_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
        .await
        .map_err(|_| CoreError::Process("mihomo -t timed out after 10 seconds".into()))?
        .map_err(|error| CoreError::Process(format!("failed to run mihomo -t: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    Err(CoreError::Process(format!(
        "mihomo -t rejected the configuration: {detail}"
    )))
}

impl Drop for MihomoCore {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.start_kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_home_is_the_runtime_config_parent() {
        let config = Path::new("/tmp/relaydeck/runtime/core-home/config.yaml");
        assert_eq!(
            core_home(config),
            PathBuf::from("/tmp/relaydeck/runtime/core-home")
        );
    }
}
