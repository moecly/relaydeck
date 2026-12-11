use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use fs2::FileExt;
use relaydeck_protocol::AppConfig;
use tempfile::NamedTempFile;

use crate::paths::Paths;
use crate::{ConfigError, Result};

const LOCK_FILE: &str = ".relaydeck.lock";

pub struct ConfigStore {
    paths: Paths,
}

impl ConfigStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn load_or_create(&self) -> Result<AppConfig> {
        self.paths.ensure()?;
        self.ensure_default_files()?;
        if self.paths.config_file.exists() {
            self.load()
        } else {
            let config = AppConfig::default();
            self.save(&config)?;
            Ok(config)
        }
    }

    pub fn load(&self) -> Result<AppConfig> {
        let mut file = File::open(&self.paths.config_file)?;
        let mut content = String::new();
        file.read_to_string(&mut content)?;
        let mut config: AppConfig = serde_yaml_ng::from_str(&content)?;
        if config.profiles.is_empty() {
            return Err(ConfigError::Invalid(
                "configuration has no profiles; refusing to start".into(),
            ));
        }
        if config.active_profile.is_none() {
            config.active_profile = config
                .profiles
                .iter()
                .find(|profile| profile.selected)
                .or_else(|| config.profiles.first())
                .map(|profile| profile.id.clone());
        }
        Ok(config)
    }

    pub fn save(&self, config: &AppConfig) -> Result<()> {
        self.paths.ensure()?;
        let _lock = self.lock_exclusive()?;
        let yaml = serde_yaml_ng::to_string(config)?;
        atomic_write(&self.paths.config_file, yaml.as_bytes())?;
        Ok(())
    }

    pub fn write_profile(&self, file: &str, content: &str) -> Result<()> {
        self.paths.ensure()?;
        let path = self.paths.profile_path(file)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _lock = self.lock_exclusive()?;
        atomic_write(&path, content.as_bytes())?;
        Ok(())
    }

    pub fn read_profile(&self, file: &str) -> Result<String> {
        let path = self.paths.profile_path(file)?;
        let mut content = String::new();
        File::open(path)?.read_to_string(&mut content)?;
        Ok(content)
    }

    pub fn delete_profile(&self, file: &str) -> Result<()> {
        let path = self.paths.profile_path(file)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn backup_bundle(&self, config: &AppConfig) -> Result<relaydeck_protocol::BackupBundle> {
        let mut profiles = std::collections::BTreeMap::new();
        for profile in &config.profiles {
            if let Some(file) = &profile.file
                && let Ok(content) = self.read_profile(file)
            {
                profiles.insert(file.clone(), content);
            }
        }
        Ok(relaydeck_protocol::BackupBundle {
            version: 1,
            created_at: chrono::Utc::now(),
            config: config.clone(),
            profiles,
        })
    }

    pub fn restore_bundle(&self, bundle: &relaydeck_protocol::BackupBundle) -> Result<()> {
        if bundle.version != 1 {
            return Err(ConfigError::Invalid(format!(
                "unsupported backup version {}",
                bundle.version
            )));
        }
        for (file, content) in &bundle.profiles {
            self.write_profile(file, content)?;
        }
        self.save(&bundle.config)
    }

    pub fn write_runtime_config(&self, yaml: &str) -> Result<()> {
        if let Some(parent) = self.paths.runtime_config.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&self.paths.runtime_config, yaml.as_bytes())?;
        Ok(())
    }

    fn ensure_default_files(&self) -> Result<()> {
        self.paths.ensure()?;
        let defaults = [
            (
                "default.yaml",
                r#"# RelayDeck starter profile.
mixed-port: 7890
allow-lan: false
mode: rule
log-level: info
proxies: []
proxy-groups:
  - name: PROXY
    type: select
    proxies:
      - DIRECT
rules:
  - MATCH,DIRECT
"#,
            ),
            ("merge.yaml", "{}\n"),
            (
                "script.rhai",
                r#"// RelayDeck script profile (Rhai).
// The variable `config` is the YAML mapping after Merge has been applied.
// Use set_path/remove_path/merge_value for deterministic transformations.
//
// Example:
//   set_path(config, "dns.enable", true);
//   set_path(config, "profile.store-selected", true);
"#,
            ),
        ];
        for (file, content) in defaults {
            let path = self.paths.profile_path(file)?;
            if !path.exists() {
                atomic_write(&path, content.as_bytes())?;
            }
        }
        Ok(())
    }

    fn lock_exclusive(&self) -> Result<File> {
        let path = self.paths.config_dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        file.lock_exclusive()?;
        Ok(file)
    }
}

fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ConfigError::Invalid(format!("path has no parent: {}", path.display())))?;
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(content)?;
    temp.as_file().sync_all()?;
    temp.persist(path)
        .map_err(|error| ConfigError::Io(error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_store() -> (TempDir, ConfigStore) {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        (root, ConfigStore::new(paths))
    }

    #[test]
    fn save_and_load_roundtrip() {
        let (_root, store) = test_store();
        let config = AppConfig::default();
        store.save(&config).expect("save config");
        let loaded = store.load().expect("load config");
        assert_eq!(loaded.profiles.len(), config.profiles.len());
        assert!(loaded.active_profile.is_some());
    }

    #[test]
    fn write_profile_rejects_traversal() {
        let (_root, store) = test_store();
        assert!(store.write_profile("../escape.yaml", "x").is_err());
    }

    #[test]
    fn profile_write_replaces_content_atomically() {
        let (_root, store) = test_store();
        store
            .write_profile("profile.yaml", "first")
            .expect("first write");
        store
            .write_profile("profile.yaml", "second")
            .expect("second write");
        assert_eq!(
            store.read_profile("profile.yaml").expect("read profile"),
            "second"
        );
    }
}
