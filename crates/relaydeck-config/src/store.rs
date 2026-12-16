use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use fs2::FileExt;
use relaydeck_protocol::{
    AppConfig, CURRENT_CONFIG_VERSION, DEFAULT_ALLOWED_ORIGINS, LEGACY_DEFAULT_ALLOWED_ORIGINS,
    Profile, ProfileKind,
};
use tempfile::NamedTempFile;

use crate::paths::Paths;
use crate::subscription::normalize_subscription_url;
use crate::{ConfigError, Result};

const LOCK_FILE: &str = ".relaydeck.lock";
const LEGACY_DEFAULT_FILE: &str = "default.yaml";
const LEGACY_MERGE_FILE: &str = "merge.yaml";
const LEGACY_SCRIPT_FILE: &str = "script.rhai";
const LEGACY_DEFAULT_CONTENT: &str = r#"# RelayDeck starter profile.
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
"#;
const LEGACY_MERGE_CONTENT: &str = "{}\n";
const LEGACY_SCRIPT_CONTENT: &str = r#"// RelayDeck script profile (Rhai).
// The variable `config` is the YAML mapping after Merge has been applied.
// Use set_path/remove_path/merge_value for deterministic transformations.
//
// Example:
//   set_path(config, "dns.enable", true);
//   set_path(config, "profile.store-selected", true);
"#;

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
        if self.paths.config_file.exists() {
            let mut config = self.load()?;
            let mut cleanup = Vec::new();
            let mut changed = self.migrate(&mut config, &mut cleanup)?;
            changed |= normalize_profile_urls(&mut config);
            if changed {
                self.save(&config)?;
            }
            for file in cleanup {
                if !config
                    .profiles
                    .iter()
                    .any(|profile| profile.file.as_deref() == Some(file.as_str()))
                    && let Err(error) = self.delete_profile(&file)
                {
                    tracing::warn!(%error, file, "failed to remove migrated default profile file");
                }
            }
            Ok(config)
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
        let active_valid = config
            .active_profile
            .as_ref()
            .is_some_and(|id| config.profiles.iter().any(|profile| &profile.id == id));
        if !active_valid {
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

    pub fn profile_files(&self) -> Result<Vec<String>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.paths.profiles_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                files.push(name.to_string());
            }
        }
        files.sort();
        Ok(files)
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
        self.paths.ensure()?;
        let _lock = self.lock_exclusive()?;
        let mut previous_profiles = Vec::with_capacity(bundle.profiles.len());
        for file in bundle.profiles.keys() {
            let path = self.paths.profile_path(file)?;
            let previous = match fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(ConfigError::Io(error)),
            };
            previous_profiles.push((path, previous));
        }
        let previous_config = match fs::read(&self.paths.config_file) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(ConfigError::Io(error)),
        };
        let mut written = 0usize;
        for (file, content) in &bundle.profiles {
            let path = self.paths.profile_path(file)?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Err(error) = atomic_write(&path, content.as_bytes()) {
                restore_profile_snapshots(&previous_profiles[..written]);
                return Err(error);
            }
            written += 1;
        }
        let yaml = match serde_yaml_ng::to_string(&bundle.config) {
            Ok(yaml) => yaml,
            Err(error) => {
                restore_profile_snapshots(&previous_profiles[..written]);
                return Err(error.into());
            }
        };
        if let Err(error) = atomic_write(&self.paths.config_file, yaml.as_bytes()) {
            restore_profile_snapshots(&previous_profiles[..written]);
            restore_optional_file(&self.paths.config_file, previous_config.as_deref());
            return Err(error);
        }
        Ok(())
    }

    pub fn write_runtime_config(&self, yaml: &str) -> Result<()> {
        if let Some(parent) = self.paths.runtime_config.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&self.paths.runtime_config, yaml.as_bytes())?;
        Ok(())
    }

    fn migrate(&self, config: &mut AppConfig, cleanup: &mut Vec<String>) -> Result<bool> {
        if config.version >= CURRENT_CONFIG_VERSION {
            return Ok(false);
        }

        if config.version < 3
            && (config.web.allowed_origins.is_empty()
                || is_legacy_default_allowed_origins(&config.web.allowed_origins))
        {
            config.web.allowed_origins = DEFAULT_ALLOWED_ORIGINS
                .iter()
                .map(|origin| (*origin).to_string())
                .collect();
        }

        if config.rules.rules.len() == 1
            && config.rules.rules[0].enabled
            && config.rules.rules[0].value.trim() == "MATCH,DIRECT"
            && config.rules.prepend.is_empty()
            && config.rules.append.is_empty()
            && config.rules.delete.is_empty()
        {
            config.rules.rules.clear();
        }

        let mut retained = Vec::with_capacity(config.profiles.len());
        for profile in config.profiles.drain(..) {
            if let Some(file) = legacy_generated_profile_file(&profile)
                && self.profile_matches_legacy(file, legacy_template(file))
            {
                cleanup.push(file.to_string());
                continue;
            }
            retained.push(profile);
        }
        config.profiles = retained;

        let active_valid = config
            .active_profile
            .as_ref()
            .is_some_and(|id| config.profiles.iter().any(|profile| &profile.id == id));
        if !active_valid {
            config.active_profile = config
                .profiles
                .iter()
                .find(|profile| profile.selected)
                .or_else(|| config.profiles.first())
                .map(|profile| profile.id.clone());
        }

        config.version = CURRENT_CONFIG_VERSION;
        Ok(true)
    }

    fn profile_matches_legacy(&self, file: &str, expected: &str) -> bool {
        let Ok(path) = self.paths.profile_path(file) else {
            return false;
        };
        match fs::read_to_string(path) {
            Ok(content) => content.trim() == expected.trim(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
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

fn normalize_profile_urls(config: &mut AppConfig) -> bool {
    let mut changed = false;
    for profile in &mut config.profiles {
        if profile.kind != ProfileKind::Subscription {
            continue;
        }
        let Some(url) = profile.url.as_mut() else {
            continue;
        };
        let normalized = normalize_subscription_url(url);
        if normalized != *url {
            *url = normalized;
            changed = true;
        }
    }
    changed
}

fn is_legacy_default_allowed_origins(origins: &[String]) -> bool {
    origins.len() == LEGACY_DEFAULT_ALLOWED_ORIGINS.len()
        && origins
            .iter()
            .zip(LEGACY_DEFAULT_ALLOWED_ORIGINS)
            .all(|(origin, legacy)| origin == legacy)
}

fn legacy_generated_profile_file(profile: &Profile) -> Option<&'static str> {
    match (
        profile.kind,
        profile.name.as_str(),
        profile.file.as_deref(),
        profile.url.as_deref(),
    ) {
        (ProfileKind::Local, "Default", Some(LEGACY_DEFAULT_FILE), None) => {
            Some(LEGACY_DEFAULT_FILE)
        }
        (ProfileKind::Merge, "Merge", Some(LEGACY_MERGE_FILE), None) => Some(LEGACY_MERGE_FILE),
        (ProfileKind::Script, "Script", Some(LEGACY_SCRIPT_FILE), None) => Some(LEGACY_SCRIPT_FILE),
        _ => None,
    }
}

fn legacy_template(file: &str) -> &'static str {
    match file {
        LEGACY_DEFAULT_FILE => LEGACY_DEFAULT_CONTENT,
        LEGACY_MERGE_FILE => LEGACY_MERGE_CONTENT,
        LEGACY_SCRIPT_FILE => LEGACY_SCRIPT_CONTENT,
        _ => "",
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

fn restore_profile_snapshots(snapshots: &[(std::path::PathBuf, Option<Vec<u8>>)]) {
    for (path, previous) in snapshots.iter().rev() {
        restore_optional_file(path, previous.as_deref());
    }
}

fn restore_optional_file(path: &Path, previous: Option<&[u8]>) {
    match previous {
        Some(bytes) => {
            if let Err(error) = atomic_write(path, bytes) {
                tracing::error!(%error, path = %path.display(), "failed to roll back restored file");
            }
        }
        None => {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::error!(%error, path = %path.display(), "failed to remove restored file");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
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
        let mut config = AppConfig::default();
        let profile = Profile::local("local", "local.yaml");
        let id = profile.id.clone();
        config.profiles.push(profile);
        config.select_profile(&id);
        store.save(&config).expect("save config");
        let loaded = store.load().expect("load config");
        assert_eq!(loaded.profiles.len(), config.profiles.len());
        assert!(loaded.active_profile.is_some());
    }

    #[test]
    fn load_or_create_starts_without_default_profiles() {
        let (_root, store) = test_store();
        let config = store.load_or_create().expect("create config");
        assert!(config.profiles.is_empty());
        assert!(config.active_profile.is_none());
        assert!(store.profile_files().expect("profile files").is_empty());
        assert_eq!(config.web.allowed_origins, vec!["*".to_string()]);
    }

    #[test]
    fn migrates_legacy_default_allowed_origins_to_wildcard() {
        let (_root, store) = test_store();
        let mut legacy = AppConfig {
            version: 2,
            ..AppConfig::default()
        };
        legacy.web.allowed_origins = LEGACY_DEFAULT_ALLOWED_ORIGINS
            .iter()
            .map(|origin| (*origin).to_string())
            .collect();
        store.save(&legacy).expect("save legacy");

        let migrated = store.load_or_create().expect("migrate");
        assert_eq!(migrated.version, CURRENT_CONFIG_VERSION);
        assert_eq!(migrated.web.allowed_origins, vec!["*".to_string()]);
        assert_eq!(
            store.load().expect("reload").web.allowed_origins,
            vec!["*".to_string()]
        );
    }

    #[test]
    fn keeps_custom_allowed_origins_during_migration() {
        let (_root, store) = test_store();
        let mut legacy = AppConfig {
            version: 2,
            ..AppConfig::default()
        };
        legacy.web.allowed_origins = vec!["https://proxy.example.com".to_string()];
        store.save(&legacy).expect("save legacy");

        let migrated = store.load_or_create().expect("migrate");
        assert_eq!(migrated.version, CURRENT_CONFIG_VERSION);
        assert_eq!(
            migrated.web.allowed_origins,
            vec!["https://proxy.example.com".to_string()]
        );
    }

    #[test]
    fn migrates_empty_allowed_origins_to_wildcard() {
        let (_root, store) = test_store();
        let mut legacy = AppConfig {
            version: 2,
            ..AppConfig::default()
        };
        legacy.web.allowed_origins.clear();
        store.save(&legacy).expect("save legacy");

        let migrated = store.load_or_create().expect("migrate");
        assert_eq!(migrated.version, CURRENT_CONFIG_VERSION);
        assert_eq!(migrated.web.allowed_origins, vec!["*".to_string()]);
    }

    #[test]
    fn migrates_untouched_legacy_defaults_and_rules() {
        let (_root, store) = test_store();
        store.paths().ensure().expect("ensure paths");
        store
            .write_profile(LEGACY_DEFAULT_FILE, LEGACY_DEFAULT_CONTENT)
            .expect("write default");
        store
            .write_profile(LEGACY_MERGE_FILE, LEGACY_MERGE_CONTENT)
            .expect("write merge");
        store
            .write_profile(LEGACY_SCRIPT_FILE, LEGACY_SCRIPT_CONTENT)
            .expect("write script");
        let mut legacy = AppConfig {
            version: 1,
            ..AppConfig::default()
        };
        legacy.rules.rules = vec![relaydeck_protocol::Rule::new("MATCH,DIRECT")];
        let default = Profile::local("Default", LEGACY_DEFAULT_FILE);
        let mut merge = Profile::local("Merge", LEGACY_MERGE_FILE);
        merge.kind = ProfileKind::Merge;
        let mut script = Profile::local("Script", LEGACY_SCRIPT_FILE);
        script.kind = ProfileKind::Script;
        legacy.select_profile(&default.id);
        legacy.profiles = vec![default, merge, script];
        store.save(&legacy).expect("save legacy");

        let migrated = store.load_or_create().expect("migrate");
        assert_eq!(migrated.version, CURRENT_CONFIG_VERSION);
        assert!(migrated.profiles.is_empty());
        assert!(migrated.active_profile.is_none());
        assert!(migrated.rules.rules.is_empty());
        assert!(store.profile_files().expect("profile files").is_empty());
    }

    #[test]
    fn keeps_customized_legacy_profile_during_migration() {
        let (_root, store) = test_store();
        store.paths().ensure().expect("ensure paths");
        let custom = "mixed-port: 7890\nproxies:\n  - name: node\n    type: socks5\n";
        store
            .write_profile(LEGACY_DEFAULT_FILE, custom)
            .expect("write custom default");
        let mut legacy = AppConfig {
            version: 1,
            ..AppConfig::default()
        };
        let default = Profile::local("Default", LEGACY_DEFAULT_FILE);
        legacy.select_profile(&default.id);
        legacy.profiles = vec![default];
        store.save(&legacy).expect("save legacy");

        let migrated = store.load_or_create().expect("migrate");
        assert_eq!(migrated.profiles.len(), 1);
        assert_eq!(
            migrated.profiles[0].file.as_deref(),
            Some(LEGACY_DEFAULT_FILE)
        );
        assert_eq!(
            store
                .read_profile(LEGACY_DEFAULT_FILE)
                .expect("read custom default"),
            custom
        );
    }

    #[test]
    fn load_or_create_normalizes_subscription_flag_clash_urls() {
        let (_root, store) = test_store();
        let mut config = AppConfig::default();
        let profile = Profile::subscription(
            "Airport",
            "https://pay.example.com/link/token?token=abc&flag=clash#frag",
            "airport.yaml",
        );
        let id = profile.id.clone();
        config.profiles.push(profile);
        config.select_profile(&id);
        store.save(&config).expect("save config");

        let loaded = store.load_or_create().expect("load and normalize");
        assert_eq!(
            loaded.profiles[0].url.as_deref(),
            Some("https://pay.example.com/link/token?token=abc#frag")
        );
        let persisted = store.load().expect("reload persisted config");
        assert_eq!(
            persisted.profiles[0].url.as_deref(),
            Some("https://pay.example.com/link/token?token=abc#frag")
        );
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

    #[test]
    fn profile_files_lists_persisted_profiles() {
        let (_root, store) = test_store();
        store.write_profile("b.yaml", "b").expect("write b");
        store.write_profile("a.yaml", "a").expect("write a");
        assert_eq!(
            store.profile_files().expect("list profiles"),
            vec!["a.yaml".to_string(), "b.yaml".to_string()]
        );
    }

    #[test]
    fn restore_bundle_rolls_back_profiles_when_a_later_file_fails() {
        let (_root, store) = test_store();
        let mut config = AppConfig::default();
        config.web.port = 16170;
        store.save(&config).expect("save config");
        store.write_profile("a.yaml", "original-a").expect("seed a");
        std::fs::create_dir_all(store.paths().profile_path("z.yaml").expect("path"))
            .expect("block z with a directory");
        let mut restored = config.clone();
        restored.web.port = 16171;
        let bundle = relaydeck_protocol::BackupBundle {
            version: 1,
            created_at: chrono::Utc::now(),
            config: restored,
            profiles: BTreeMap::from([
                ("a.yaml".to_string(), "restored-a".to_string()),
                ("z.yaml".to_string(), "restored-z".to_string()),
            ]),
        };
        assert!(store.restore_bundle(&bundle).is_err());
        assert_eq!(store.read_profile("a.yaml").expect("read a"), "original-a");
        assert_eq!(store.load().expect("load config").web.port, 16170);
    }
}
