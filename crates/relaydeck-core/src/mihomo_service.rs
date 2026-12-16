use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use relaydeck_protocol::{CoreConfig, CoreKind, CoreState, CoreStatus};
use tokio::process::Command;

use crate::engine::{CoreEngine, CoreError, CoreResult};

const START_TIMEOUT: Duration = Duration::from_secs(10);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A mihomo process owned by a fixed systemd user unit.
#[derive(Debug, Clone)]
pub struct MihomoServiceOptions {
    pub unit: String,
    pub binary: PathBuf,
    /// Binary used for `-t` validation. The unit binary may be a capability
    /// wrapper that cannot be executed from the NNP-constrained daemon.
    pub validate_binary: Option<PathBuf>,
}

pub struct MihomoServiceCore {
    options: MihomoServiceOptions,
    systemctl: PathBuf,
    status: CoreStatus,
}

#[derive(Debug, Default)]
struct UnitState {
    load_state: String,
    active_state: String,
    sub_state: String,
    main_pid: Option<u32>,
    result: String,
    exec_main_status: String,
}

impl UnitState {
    fn failure_message(&self) -> String {
        let result = self.result.trim();
        let status = self.exec_main_status.trim();
        if !result.is_empty() && result != "success" {
            format!("systemd unit failed: Result={result}, ExecMainStatus={status}")
        } else if !status.is_empty() && status != "0" {
            format!("systemd unit exited with ExecMainStatus={status}")
        } else {
            "systemd unit entered the failed state".to_string()
        }
    }

    fn is_missing(&self) -> bool {
        matches!(self.load_state.as_str(), "not-found" | "error")
    }
}

impl MihomoServiceCore {
    pub fn new(options: MihomoServiceOptions) -> Self {
        Self::with_systemctl(options, PathBuf::from("systemctl"))
    }

    pub fn with_systemctl(options: MihomoServiceOptions, systemctl: PathBuf) -> Self {
        Self {
            options,
            systemctl,
            status: CoreStatus {
                kind: CoreKind::Mihomo,
                message: "mihomo service is stopped".to_string(),
                ..CoreStatus::default()
            },
        }
    }

    async fn systemctl(&self, args: &[&str]) -> CoreResult<std::process::Output> {
        let mut command = Command::new(&self.systemctl);
        command.arg("--user").args(args);
        command.stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        command.kill_on_drop(true);
        tokio::time::timeout(COMMAND_TIMEOUT, command.output())
            .await
            .map_err(|_| {
                CoreError::Process(format!(
                    "systemctl --user {} timed out after {} seconds",
                    args.first().copied().unwrap_or("command"),
                    COMMAND_TIMEOUT.as_secs()
                ))
            })?
            .map_err(CoreError::Io)
    }

    async fn run(&self, action: &str, args: &[&str]) -> CoreResult<std::process::Output> {
        let mut command_args = vec![action];
        command_args.extend_from_slice(args);
        let output = self.systemctl(&command_args).await?;
        if output.status.success() {
            return Ok(output);
        }
        Err(CoreError::Process(format!(
            "systemctl --user {action} {} failed: {}",
            self.options.unit,
            command_error_detail(&output)
        )))
    }

    async fn unit_state(&self) -> CoreResult<UnitState> {
        let output = self
            .systemctl(&[
                "show",
                &self.options.unit,
                "--property=LoadState,ActiveState,SubState,MainPID,Result,ExecMainStatus",
                "--no-pager",
            ])
            .await?;
        if !output.status.success() {
            return Err(CoreError::Process(format!(
                "systemctl --user show {} failed: {}",
                self.options.unit,
                command_error_detail(&output)
            )));
        }
        let values = parse_properties(&String::from_utf8_lossy(&output.stdout));
        Ok(UnitState {
            load_state: values.get("LoadState").cloned().unwrap_or_default(),
            active_state: values.get("ActiveState").cloned().unwrap_or_default(),
            sub_state: values.get("SubState").cloned().unwrap_or_default(),
            main_pid: values
                .get("MainPID")
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|pid| *pid > 0),
            result: values.get("Result").cloned().unwrap_or_default(),
            exec_main_status: values.get("ExecMainStatus").cloned().unwrap_or_default(),
        })
    }

    fn apply_state(&mut self, state: &UnitState) {
        let previous = self.status.clone();
        let mut status = CoreStatus {
            kind: CoreKind::Mihomo,
            binary: Some(self.options.binary.display().to_string()),
            managed: previous.managed,
            channel: previous.channel,
            ..CoreStatus::default()
        };
        match state.active_state.as_str() {
            "active" => {
                status.state = CoreState::Running;
                status.pid = state.main_pid;
                status.message = format!("mihomo running via {}", self.options.unit);
            }
            "activating" | "reloading" => {
                status.state = CoreState::Starting;
                status.message = format!("mihomo service {} is starting", self.options.unit);
            }
            "deactivating" => {
                status.state = CoreState::Stopping;
                status.message = format!("mihomo service {} is stopping", self.options.unit);
            }
            "failed" => {
                status.state = CoreState::Failed;
                status.message = format!("mihomo service {} failed", self.options.unit);
                status.last_error = Some(state.failure_message());
            }
            _ => {
                status.state = CoreState::Stopped;
                status.message = format!("mihomo service {} is stopped", self.options.unit);
                if state.is_missing() {
                    status.last_error = Some(format!(
                        "systemd user unit {} is not installed",
                        self.options.unit
                    ));
                }
            }
        }
        if status.state == CoreState::Running
            && !state.sub_state.is_empty()
            && state.sub_state != "running"
        {
            status.message = format!("{} ({})", status.message, state.sub_state);
        }
        self.status = status;
    }

    async fn wait_until_running(&mut self) -> CoreResult<CoreStatus> {
        let deadline = tokio::time::Instant::now() + START_TIMEOUT;
        loop {
            let state = self.unit_state().await?;
            match state.active_state.as_str() {
                "active" => {
                    self.apply_state(&state);
                    return Ok(self.status.clone());
                }
                "failed" => {
                    self.apply_state(&state);
                    return Err(CoreError::Process(
                        self.status
                            .last_error
                            .clone()
                            .unwrap_or_else(|| "mihomo service failed".to_string()),
                    ));
                }
                _ => self.apply_state(&state),
            }
            if tokio::time::Instant::now() >= deadline {
                let state_description = if state.active_state.is_empty() {
                    "unknown".to_string()
                } else {
                    state.active_state.clone()
                };
                let message = format!(
                    "mihomo service {} did not become active within {} seconds (state: {state_description})",
                    self.options.unit,
                    START_TIMEOUT.as_secs()
                );
                self.status.state = CoreState::Failed;
                self.status.last_error = Some(message.clone());
                self.status.message = message.clone();
                return Err(CoreError::Process(message));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn restart_and_wait(&mut self) -> CoreResult<CoreStatus> {
        let _ = self.systemctl(&["reset-failed", &self.options.unit]).await;
        self.status.state = CoreState::Starting;
        self.status.message = format!("restarting mihomo service {}", self.options.unit);
        self.run("restart", &[&self.options.unit]).await?;
        self.wait_until_running().await
    }
}

#[async_trait]
impl CoreEngine for MihomoServiceCore {
    fn kind(&self) -> CoreKind {
        CoreKind::Mihomo
    }

    async fn status(&mut self) -> CoreStatus {
        match self.unit_state().await {
            Ok(state) => self.apply_state(&state),
            Err(error) => {
                self.status.state = CoreState::Failed;
                self.status.pid = None;
                self.status.last_error = Some(error.to_string());
                self.status.message = format!("cannot query mihomo service: {error}");
            }
        }
        self.status.clone()
    }

    async fn start(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus> {
        if !config.args.is_empty() {
            return Err(CoreError::Process(
                "core.args are not supported when --core-service is used".to_string(),
            ));
        }
        if !self.options.binary.is_file() {
            return Err(CoreError::NotConfigured(format!(
                "core service binary does not exist: {}",
                self.options.binary.display()
            )));
        }
        crate::mihomo::prepare_core_home(config_path)?;
        if let Ok(state) = self.unit_state().await
            && state.active_state == "active"
        {
            // `start_core` writes the rendered runtime config before calling
            // this method.  A unit that is already active may still be using
            // an older config (for example after an upgrade or a manual
            // `systemctl --user start`).  Restart it so the controller secret
            // and ports always match the freshly rendered config.
            self.status.managed = config.managed;
            self.status.channel = config.channel.clone();
            return self.restart_and_wait().await;
        }

        self.status.state = CoreState::Starting;
        self.status.message = format!("starting mihomo service {}", self.options.unit);
        self.status.managed = config.managed;
        self.status.channel = config.channel.clone();
        self.status.binary = Some(self.options.binary.display().to_string());

        let _ = self.systemctl(&["reset-failed", &self.options.unit]).await;
        self.run("start", &[&self.options.unit]).await?;
        self.wait_until_running().await
    }

    async fn stop(&mut self) -> CoreResult<CoreStatus> {
        self.status.state = CoreState::Stopping;
        self.status.message = format!("stopping mihomo service {}", self.options.unit);
        let output = self.systemctl(&["stop", &self.options.unit]).await?;
        let state = self.unit_state().await.ok();
        let stopped = state.as_ref().is_none_or(|state| {
            !matches!(
                state.active_state.as_str(),
                "active" | "activating" | "reloading"
            )
        });
        if !output.status.success() && !stopped {
            let message = format!(
                "systemctl --user stop {} failed: {}",
                self.options.unit,
                command_error_detail(&output)
            );
            self.status.state = CoreState::Failed;
            self.status.last_error = Some(message.clone());
            self.status.message = message.clone();
            return Err(CoreError::Process(message));
        }
        let previous = self.status.clone();
        self.status = CoreStatus {
            state: CoreState::Stopped,
            kind: CoreKind::Mihomo,
            binary: Some(self.options.binary.display().to_string()),
            managed: previous.managed,
            channel: previous.channel,
            pid: None,
            version: None,
            message: format!("mihomo service {} is stopped", self.options.unit),
            last_error: None,
        };
        Ok(self.status.clone())
    }

    async fn reload(&mut self, config_path: &Path, _config: &CoreConfig) -> CoreResult<CoreStatus> {
        crate::mihomo::prepare_core_home(config_path)?;
        self.restart_and_wait().await
    }

    async fn health(&mut self) -> CoreResult<bool> {
        Ok(self.status().await.state == CoreState::Running)
    }

    async fn validate(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<()> {
        let mut effective = config.clone();
        if let Some(binary) = &self.options.validate_binary {
            effective.binary = binary.display().to_string();
        } else if effective.binary.trim().is_empty() {
            effective.binary = self.options.binary.display().to_string();
        }
        crate::mihomo::validate_mihomo(config_path, &effective).await
    }
}

fn parse_properties(output: &str) -> BTreeMap<String, String> {
    output
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn command_error_detail(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if detail.is_empty() {
        format!("exit status {}", output.status)
    } else {
        detail.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    use super::*;

    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn write_fake_systemctl(root: &Path) -> PathBuf {
        let path = root.join("systemctl");
        let script = r#"#!/bin/sh
set -eu
state_file="${0}.state"
actions_file="${0}.actions"
if [ "${1:-}" = "--user" ]; then
  shift
fi
action="${1:-}"
shift || true
unit="${1:-}"
shift || true
case "$action" in
  reset-failed)
    exit 0
    ;;
  start|restart)
    printf '%s\n' "$action" >> "$actions_file"
    printf 'active running 4321 success 0\n' > "$state_file"
    exit 0
    ;;
  stop)
    printf '%s\n' "$action" >> "$actions_file"
    printf 'inactive dead 0 success 0\n' > "$state_file"
    exit 0
    ;;
  show)
    if [ -f "$state_file" ]; then
      read -r active sub pid result status < "$state_file"
    else
      active=inactive
      sub=dead
      pid=0
      result=success
      status=0
    fi
    printf 'LoadState=loaded\nActiveState=%s\nSubState=%s\nMainPID=%s\nResult=%s\nExecMainStatus=%s\n' \
      "$active" "$sub" "$pid" "$result" "$status"
    exit 0
    ;;
esac
echo "unsupported systemctl invocation: $action $unit" >&2
exit 1
"#;
        std::fs::write(&path, script).expect("write fake systemctl");
        let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("chmod fake systemctl");
        path
    }

    fn options(root: &Path, systemctl: PathBuf) -> (MihomoServiceCore, PathBuf) {
        let binary = root.join("mihomo");
        std::fs::write(&binary, "#!/bin/sh\nexit 0\n").expect("write binary");
        let core = MihomoServiceCore::with_systemctl(
            MihomoServiceOptions {
                unit: "relaydeck-mihomo.service".to_string(),
                binary: binary.clone(),
                validate_binary: None,
            },
            systemctl,
        );
        (core, binary)
    }

    #[tokio::test]
    async fn starts_stops_and_reports_the_systemd_unit() {
        let _guard = TEST_LOCK.lock().await;
        let root = TempDir::new().expect("tempdir");
        let systemctl = write_fake_systemctl(root.path());
        let (mut core, _binary) = options(root.path(), systemctl);
        let config_path = root.path().join("config.yaml");
        std::fs::write(&config_path, "mixed-port: 7890\n").expect("config");
        let config = CoreConfig {
            validate_config: false,
            ..CoreConfig::default()
        };

        let status = core.start(&config_path, &config).await.expect("start");
        assert_eq!(status.state, CoreState::Running);
        assert_eq!(status.pid, Some(4321));
        assert_eq!(core.status().await.state, CoreState::Running);

        let status = core.stop().await.expect("stop");
        assert_eq!(status.state, CoreState::Stopped);
        assert_eq!(status.pid, None);
    }

    #[tokio::test]
    async fn reload_restarts_the_unit() {
        let _guard = TEST_LOCK.lock().await;
        let root = TempDir::new().expect("tempdir");
        let systemctl = write_fake_systemctl(root.path());
        let (mut core, _binary) = options(root.path(), systemctl);
        let config_path = root.path().join("config.yaml");
        std::fs::write(&config_path, "mixed-port: 7890\n").expect("config");
        let config = CoreConfig {
            validate_config: false,
            ..CoreConfig::default()
        };

        core.start(&config_path, &config).await.expect("start");
        let status = core.reload(&config_path, &config).await.expect("reload");
        assert_eq!(status.state, CoreState::Running);
    }

    #[tokio::test]
    async fn start_restarts_an_active_unit_to_apply_the_runtime_config() {
        let _guard = TEST_LOCK.lock().await;
        let root = TempDir::new().expect("tempdir");
        let systemctl = write_fake_systemctl(root.path());
        let actions = systemctl.with_extension("actions");
        let (mut core, _binary) = options(root.path(), systemctl);
        let config_path = root.path().join("config.yaml");
        std::fs::write(&config_path, "mixed-port: 7890\n").expect("config");
        let config = CoreConfig {
            validate_config: false,
            ..CoreConfig::default()
        };

        core.start(&config_path, &config)
            .await
            .expect("initial start");
        core.start(&config_path, &config)
            .await
            .expect("restart active unit");

        let actions = std::fs::read_to_string(actions).expect("actions");
        assert_eq!(
            actions.lines().collect::<Vec<_>>(),
            vec!["start", "restart"]
        );
    }

    #[tokio::test]
    async fn validate_uses_the_non_capability_binary() {
        let _guard = TEST_LOCK.lock().await;
        let root = TempDir::new().expect("tempdir");
        let systemctl = write_fake_systemctl(root.path());
        let wrapper = root.path().join("mihomo-wrapper");
        std::fs::write(&wrapper, "#!/bin/sh\nexit 1\n").expect("write wrapper");
        let validate = root.path().join("mihomo-validate");
        std::fs::write(
            &validate,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$0.args\"\nexit 0\n",
        )
        .expect("write validate");
        for path in [&wrapper, &validate] {
            let mut permissions = std::fs::metadata(path).expect("metadata").permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(path, permissions).expect("chmod");
        }
        let mut core = MihomoServiceCore::with_systemctl(
            MihomoServiceOptions {
                unit: "relaydeck-mihomo.service".to_string(),
                binary: wrapper.clone(),
                validate_binary: Some(validate.clone()),
            },
            systemctl,
        );
        let config_path = root.path().join("config.yaml");
        std::fs::write(&config_path, "mixed-port: 7890\n").expect("config");
        let config = CoreConfig {
            binary: wrapper.display().to_string(),
            validate_config: true,
            ..CoreConfig::default()
        };

        core.validate(&config_path, &config)
            .await
            .expect("validate with real binary");

        let args = std::fs::read_to_string(validate.with_extension("args")).expect("args");
        assert!(args.contains("-t"));
        assert!(args.contains("config.yaml"));
    }

    #[test]
    fn parses_systemd_show_properties() {
        let values = parse_properties(
            "LoadState=loaded\nActiveState=active\nSubState=running\nMainPID=42\n",
        );
        assert_eq!(
            values.get("ActiveState").map(String::as_str),
            Some("active")
        );
        assert_eq!(values.get("MainPID").map(String::as_str), Some("42"));
    }
}
