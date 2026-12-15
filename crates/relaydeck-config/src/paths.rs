use std::path::{Path, PathBuf};

use crate::{ConfigError, Result};

/// All filesystem locations used by the daemon.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub config_file: PathBuf,
    pub auth_file: PathBuf,
    pub profiles_dir: PathBuf,
    pub runtime_config: PathBuf,
    pub socket_path: PathBuf,
    pub helper_socket: PathBuf,
}

impl Paths {
    pub fn discover(home_override: Option<&Path>) -> Result<Self> {
        let (config_dir, data_dir, state_dir, runtime_dir) = if let Some(home) = home_override {
            (
                home.join(".config/relaydeck"),
                home.join(".local/share/relaydeck"),
                home.join(".local/state/relaydeck"),
                home.join(".run/relaydeck"),
            )
        } else {
            (
                dirs::config_dir()
                    .ok_or_else(|| {
                        ConfigError::Invalid("XDG config directory is unavailable".into())
                    })?
                    .join("relaydeck"),
                dirs::data_dir()
                    .ok_or_else(|| {
                        ConfigError::Invalid("XDG data directory is unavailable".into())
                    })?
                    .join("relaydeck"),
                dirs::state_dir()
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join("relaydeck"),
                std::env::var_os("XDG_RUNTIME_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join("relaydeck"),
            )
        };

        Ok(Self::from_dirs(
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
        ))
    }

    pub fn from_dirs(
        config_dir: PathBuf,
        data_dir: PathBuf,
        state_dir: PathBuf,
        runtime_dir: PathBuf,
    ) -> Self {
        let config_file = config_dir.join("config.yaml");
        let auth_file = config_dir.join("auth.json");
        let profiles_dir = data_dir.join("profiles");
        let runtime_config = data_dir
            .join("runtime")
            .join("core-home")
            .join("config.yaml");
        let socket_path = runtime_dir.join("daemon.sock");
        let helper_socket = runtime_dir
            .with_file_name("relaydeck-helper")
            .join("helper.sock");
        Self {
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
            config_file,
            auth_file,
            profiles_dir,
            runtime_config,
            socket_path,
            helper_socket,
        }
    }

    pub fn ensure(&self) -> Result<()> {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.state_dir,
            &self.runtime_dir,
            &self.profiles_dir,
            &self.core_home(),
            self.runtime_config
                .parent()
                .ok_or_else(|| ConfigError::Invalid("runtime config has no parent".into()))?,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn core_home(&self) -> PathBuf {
        self.runtime_config
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.data_dir.join("core-home"))
    }

    pub fn profile_path(&self, file: &str) -> Result<PathBuf> {
        let candidate = Path::new(file);
        if candidate.is_absolute() || candidate.components().any(|part| part.as_os_str() == "..") {
            return Err(ConfigError::Invalid(format!(
                "profile file must be relative and may not contain '..': {file}"
            )));
        }
        Ok(self.profiles_dir.join(candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_paths() -> (TempDir, Paths) {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        (root, paths)
    }

    #[test]
    fn profile_path_rejects_absolute_and_parent_components() {
        let (_root, paths) = test_paths();
        assert!(paths.profile_path("/etc/passwd").is_err());
        assert!(paths.profile_path("../escape.yaml").is_err());
        assert!(paths.profile_path("nested/../../escape.yaml").is_err());
    }

    #[test]
    fn profile_path_accepts_nested_relative_paths() {
        let (_root, paths) = test_paths();
        let path = paths
            .profile_path("nested/profile.yaml")
            .expect("relative path");
        assert!(path.starts_with(&paths.profiles_dir));
    }

    #[test]
    fn runtime_config_lives_inside_core_home() {
        let (_root, paths) = test_paths();
        let core_home = paths.core_home();
        assert_eq!(core_home, paths.data_dir.join("runtime").join("core-home"));
        assert_eq!(
            paths.runtime_config.parent(),
            Some(core_home.as_path()),
            "mihomo rejects PUT /configs paths outside its -d home"
        );
    }

    #[test]
    fn helper_socket_uses_separate_runtime_directory() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::discover(Some(root.path())).expect("discover paths");
        assert_eq!(
            paths.socket_path,
            root.path().join(".run/relaydeck/daemon.sock")
        );
        assert_eq!(
            paths.helper_socket,
            root.path().join(".run/relaydeck-helper/helper.sock")
        );
        assert_ne!(
            paths.socket_path.parent(),
            paths.helper_socket.parent(),
            "daemon RuntimeDirectory cleanup must not remove the helper socket"
        );
    }
}
