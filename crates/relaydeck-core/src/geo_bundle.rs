use std::path::{Path, PathBuf};

use crate::engine::{CoreError, CoreResult};

const BUNDLE_ENV: &str = "RELAYDECK_GEO_BUNDLE";
const GEO_FILES: [&str; 4] = ["geoip.dat", "geosite.dat", "country.mmdb", "ASN.mmdb"];

pub(crate) fn seed_core_home(core_home: &Path) -> CoreResult<()> {
    if let Some(value) = std::env::var_os(BUNDLE_ENV) {
        let bundle = PathBuf::from(value);
        if !bundle.is_dir() {
            return Err(CoreError::NotConfigured(format!(
                "{BUNDLE_ENV} does not point to a directory: {}",
                bundle.display()
            )));
        }
        return seed_from(core_home, &bundle);
    }

    let Some(bundle) = installed_bundle_dir() else {
        return Ok(());
    };
    seed_from(core_home, &bundle)
}

fn installed_bundle_dir() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    bundle_dir_for_executable(&executable)
}

fn bundle_dir_for_executable(executable: &Path) -> Option<PathBuf> {
    let prefix = executable.parent()?.parent()?;
    let bundle = prefix.join("share/relaydeck/geo");
    bundle.is_dir().then_some(bundle)
}

fn seed_from(core_home: &Path, bundle: &Path) -> CoreResult<()> {
    std::fs::create_dir_all(core_home)?;
    let mut seeded = Vec::new();
    for name in GEO_FILES {
        let target = core_home.join(name);
        match std::fs::metadata(&target) {
            Ok(metadata) if metadata.is_file() && metadata.len() > 0 => continue,
            Ok(metadata) if metadata.is_dir() => {
                return Err(CoreError::NotConfigured(format!(
                    "geo target is a directory: {}",
                    target.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(CoreError::Io(error)),
        }

        let source = bundle.join(name);
        match std::fs::metadata(&source) {
            Ok(metadata) if metadata.is_file() && metadata.len() > 0 => {}
            Ok(_) => {
                return Err(CoreError::NotConfigured(format!(
                    "bundled geo file is empty: {}",
                    source.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::NotConfigured(format!(
                    "bundled geo directory is incomplete; missing {}",
                    source.display()
                )));
            }
            Err(error) => return Err(CoreError::Io(error)),
        }

        let staging = core_home.join(format!(".{name}.seed-{}", std::process::id()));
        let _ = std::fs::remove_file(&staging);
        std::fs::copy(&source, &staging)?;
        if let Err(error) = std::fs::rename(&staging, &target) {
            let _ = std::fs::remove_file(&staging);
            return Err(CoreError::Io(error));
        }
        seeded.push(name);
    }

    if !seeded.is_empty() {
        tracing::info!(
            bundle = %bundle.display(),
            files = ?seeded,
            "seeded bundled geo data into core home"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bundle(root: &Path) -> PathBuf {
        let bundle = root.join("share/relaydeck/geo");
        std::fs::create_dir_all(&bundle).expect("create bundle");
        for name in GEO_FILES {
            std::fs::write(bundle.join(name), format!("bundled-{name}")).expect("write geo file");
        }
        bundle
    }

    #[test]
    fn seeds_missing_and_empty_files_without_overwriting_valid_data() {
        let root = tempfile::TempDir::new().expect("tempdir");
        let bundle = write_bundle(root.path());
        let core_home = root.path().join("core-home");
        std::fs::create_dir_all(&core_home).expect("create core home");
        std::fs::write(core_home.join("geoip.dat"), "user-geoip").expect("write user geoip");
        std::fs::write(core_home.join("geosite.dat"), "").expect("write empty geosite");

        seed_from(&core_home, &bundle).expect("seed");

        assert_eq!(
            std::fs::read_to_string(core_home.join("geoip.dat")).expect("geoip"),
            "user-geoip"
        );
        assert_eq!(
            std::fs::read_to_string(core_home.join("geosite.dat")).expect("geosite"),
            "bundled-geosite.dat"
        );
        assert_eq!(
            std::fs::read_to_string(core_home.join("country.mmdb")).expect("mmdb"),
            "bundled-country.mmdb"
        );
        assert_eq!(
            std::fs::read_to_string(core_home.join("ASN.mmdb")).expect("asn"),
            "bundled-ASN.mmdb"
        );
    }

    #[test]
    fn rejects_an_incomplete_bundle() {
        let root = tempfile::TempDir::new().expect("tempdir");
        let bundle = root.path().join("bundle");
        std::fs::create_dir_all(&bundle).expect("create bundle");
        std::fs::write(bundle.join("geoip.dat"), "geoip").expect("write geoip");

        let error = seed_from(&root.path().join("core-home"), &bundle).expect_err("incomplete");
        assert!(error.to_string().contains("incomplete"));
    }

    #[test]
    fn resolves_a_bundle_next_to_the_installation_prefix() {
        let root = tempfile::TempDir::new().expect("tempdir");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).expect("create bin");
        std::fs::write(bin.join("relaydeck"), "").expect("write executable");
        let bundle = write_bundle(root.path());

        assert_eq!(
            bundle_dir_for_executable(&bin.join("relaydeck")),
            Some(bundle)
        );
    }
}
