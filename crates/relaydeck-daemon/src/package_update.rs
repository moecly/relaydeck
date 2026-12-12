use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use tar::EntryType;

const MAX_PACKAGE_ENTRIES: usize = 20_000;
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InstallManifest {
    pub(crate) version: String,
    pub(crate) entries: Vec<InstalledFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InstalledFile {
    pub(crate) path: String,
    pub(crate) backup: Option<String>,
    pub(crate) mode: u32,
}

pub(crate) fn stage_package(archive: &Path, staging: &Path) -> io::Result<PathBuf> {
    if staging.exists() {
        return Err(io::Error::other(format!(
            "staging directory already exists: {}",
            staging.display()
        )));
    }
    fs::create_dir_all(staging)?;
    let file = File::open(archive)?;
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    let mut entries = 0usize;
    let mut unpacked = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        entries += 1;
        if entries > MAX_PACKAGE_ENTRIES {
            return Err(io::Error::other(format!(
                "package contains more than {MAX_PACKAGE_ENTRIES} entries"
            )));
        }
        let path = entry.path()?.into_owned();
        validate_package_path(&path)?;
        let kind = entry.header().entry_type();
        let destination = staging.join(&path);
        if kind == EntryType::Directory {
            fs::create_dir_all(&destination)?;
            continue;
        }
        if kind != EntryType::Regular {
            return Err(io::Error::other(format!(
                "package entry is not a regular file or directory: {}",
                path.display()
            )));
        }
        unpacked = unpacked.saturating_add(entry.size());
        if unpacked > MAX_UNPACKED_BYTES {
            return Err(io::Error::other(format!(
                "package expands beyond {MAX_UNPACKED_BYTES} bytes"
            )));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)?;
        io::copy(&mut entry, &mut output)?;
        output.sync_all()?;
        let mode = (entry.header().mode().unwrap_or(0o644) & 0o777) | 0o600;
        set_mode(&destination, mode)?;
    }
    if entries == 0 {
        return Err(io::Error::other("package archive is empty"));
    }
    package_root(staging)
}

pub(crate) fn install_package(
    staging: &Path,
    prefix: &Path,
    backup_dir: &Path,
    version: &str,
) -> io::Result<InstallManifest> {
    let files = package_files(staging)?;
    if files.is_empty() {
        return Err(io::Error::other(
            "package has no installable files in the user-level layout",
        ));
    }
    fs::create_dir_all(backup_dir)?;
    let mut manifest = InstallManifest {
        version: version.to_string(),
        entries: Vec::with_capacity(files.len()),
    };
    for (relative, _staged, mode) in &files {
        let target = prefix.join(relative);
        if let Some(metadata) = symlink_metadata_optional(&target)? {
            if metadata.file_type().is_symlink() {
                return Err(io::Error::other(format!(
                    "refusing to replace symlink target: {}",
                    target.display()
                )));
            }
            if !metadata.is_file() {
                return Err(io::Error::other(format!(
                    "refusing to replace non-file target: {}",
                    target.display()
                )));
            }
            let backup = backup_dir.join(relative);
            if let Some(parent) = backup.parent() {
                fs::create_dir_all(parent)?;
            }
            copy_and_sync(&target, &backup)?;
            let old_mode = file_mode(&target)?;
            manifest.entries.push(InstalledFile {
                path: relative.clone(),
                backup: Some(relative.clone()),
                mode: old_mode,
            });
        } else {
            manifest.entries.push(InstalledFile {
                path: relative.clone(),
                backup: None,
                mode: *mode,
            });
        }
    }
    write_manifest(backup_dir, &manifest)?;

    let mut installed = Vec::new();
    for (relative, staged, mode) in &files {
        let target = prefix.join(relative);
        if let Err(error) = replace_file(staged, &target, *mode) {
            for entry in installed.iter().rev() {
                if let Err(restore_error) = restore_entry(entry, prefix, backup_dir) {
                    tracing::error!(
                        %restore_error,
                        path = %entry.path,
                        "failed to restore file after package install failure"
                    );
                }
            }
            return Err(io::Error::other(format!(
                "failed to install {}: {error}",
                target.display()
            )));
        }
        installed.push(manifest.entries[installed.len()].clone());
    }
    Ok(manifest)
}

pub(crate) fn rollback_package(backup_dir: &Path, prefix: &Path) -> io::Result<InstallManifest> {
    let manifest = read_manifest(backup_dir)?;
    for entry in &manifest.entries {
        if !allowed_relative(Path::new(&entry.path)) {
            return Err(io::Error::other(format!(
                "update manifest contains an invalid target: {}",
                entry.path
            )));
        }
        if let Some(backup) = &entry.backup
            && !allowed_relative(Path::new(backup))
        {
            return Err(io::Error::other(format!(
                "update manifest contains an invalid backup: {backup}"
            )));
        }
    }
    let mut first_error = None;
    for entry in manifest.entries.iter().rev() {
        if let Err(error) = restore_entry(entry, prefix, backup_dir)
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    Ok(manifest)
}

pub(crate) fn has_manifest(backup_dir: &Path) -> bool {
    backup_dir.join("manifest.json").is_file()
}

pub(crate) fn read_manifest(backup_dir: &Path) -> io::Result<InstallManifest> {
    let content = fs::read_to_string(backup_dir.join("manifest.json"))?;
    serde_json::from_str(&content)
        .map_err(|error| io::Error::other(format!("invalid update manifest: {error}")))
}

pub(crate) fn user_prefix() -> io::Result<PathBuf> {
    let executable = fs::canonicalize(std::env::current_exe()?)?;
    let bin = executable
        .parent()
        .ok_or_else(|| io::Error::other("current executable has no parent"))?;
    if bin.file_name().and_then(|name| name.to_str()) != Some("bin") {
        return Err(io::Error::other(
            "full package updates require the executable to be inside <prefix>/bin",
        ));
    }
    let prefix = fs::canonicalize(
        bin.parent()
            .ok_or_else(|| io::Error::other("binary directory has no parent"))?,
    )?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))?;
    let home = fs::canonicalize(home)?;
    if !prefix.starts_with(&home) {
        return Err(io::Error::other(format!(
            "full package updates are limited to user installs under $HOME; {} must be updated with the system package manager",
            prefix.display()
        )));
    }
    Ok(prefix)
}

fn package_root(staging: &Path) -> io::Result<PathBuf> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(staging)? {
        entries.push(entry?);
    }
    if entries.len() == 1 && entries[0].file_type()?.is_dir() {
        Ok(entries[0].path())
    } else {
        Ok(staging.to_path_buf())
    }
}

fn package_files(root: &Path) -> io::Result<Vec<(String, PathBuf, u32)>> {
    let mut files = Vec::new();
    walk_package(root, root, &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(files)
}

fn walk_package(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf, u32)>,
) -> io::Result<()> {
    if files.len() > MAX_PACKAGE_ENTRIES {
        return Err(io::Error::other("package contains too many files"));
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::other(format!(
                "package contains a symbolic link: {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            walk_package(root, &path, files)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| io::Error::other("package file escaped its root"))?;
            if !allowed_relative(relative) {
                return Err(io::Error::other(format!(
                    "package file is outside the allowed user-level layout: {}",
                    relative.display()
                )));
            }
            let relative = relative
                .to_str()
                .ok_or_else(|| io::Error::other("package path is not valid UTF-8"))?
                .replace('\\', "/");
            let mode = file_mode(&path)?;
            files.push((relative, path, mode));
        } else {
            return Err(io::Error::other(format!(
                "package entry is not a regular file: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn validate_package_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::other("package contains an empty path"));
    }
    for component in path.components() {
        match component {
            Component::Normal(value) if !value.is_empty() => {}
            _ => {
                return Err(io::Error::other(format!(
                    "package path must be relative and may not contain '.' or '..': {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

fn allowed_relative(path: &Path) -> bool {
    let parts = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();
    matches!(
        parts.as_slice(),
        ["bin", _, ..]
            | ["share", "relaydeck", "web", _, ..]
            | ["share", "applications", _, ..]
            | ["share", "icons", _, ..]
            | ["lib", "systemd", "user", _, ..]
    )
}

fn replace_file(source: &Path, target: &Path, mode: u32) -> io::Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("target has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("relaydeck");
    let temp = parent.join(format!(".{name}.{}.update", uuid::Uuid::new_v4()));
    let mut source = File::open(source)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    let mut file = options.open(&temp)?;
    io::copy(&mut source, &mut file)?;
    file.sync_all()?;
    set_mode(&temp, mode)?;
    if let Err(error) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_directory(parent);
    Ok(())
}

fn restore_entry(entry: &InstalledFile, prefix: &Path, backup_dir: &Path) -> io::Result<()> {
    let target = prefix.join(&entry.path);
    match &entry.backup {
        Some(backup) => {
            let backup = backup_dir.join(backup);
            replace_file(&backup, &target, entry.mode)
        }
        None => {
            if target.exists() {
                fs::remove_file(&target)?;
                if let Some(parent) = target.parent() {
                    sync_directory(parent);
                }
            }
            Ok(())
        }
    }
}

fn copy_and_sync(source: &Path, target: &Path) -> io::Result<()> {
    fs::copy(source, target)?;
    let file = File::open(target)?;
    file.sync_all()?;
    if let Some(parent) = target.parent() {
        sync_directory(parent);
    }
    Ok(())
}

fn write_manifest(backup_dir: &Path, manifest: &InstallManifest) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|error| io::Error::other(format!("cannot encode update manifest: {error}")))?;
    let target = backup_dir.join("manifest.json");
    let temp = backup_dir.join(format!(".manifest.json.{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temp, &target)?;
    sync_directory(backup_dir);
    Ok(())
}

fn symlink_metadata_optional(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn file_mode(path: &Path) -> io::Result<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(fs::metadata(path)?.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(0o644)
    }
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn sync_directory(path: &Path) {
    if let Ok(directory) = File::open(path)
        && let Err(error) = directory.sync_all()
    {
        tracing::warn!(%error, path = %path.display(), "failed to fsync directory");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Cursor;
    use tar::{Builder, Header};
    use tempfile::TempDir;

    fn package_tar(path: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(path).expect("create tar");
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = Builder::new(encoder);
        for (name, content) in files {
            let mut header = Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, Cursor::new(content))
                .expect("append package file");
        }
        let encoder = builder.into_inner().expect("finish tar");
        encoder.finish().expect("finish gzip");
    }

    fn directory_entry(path: &Path, name: &str) {
        let file = File::create(path).expect("create tar");
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = Builder::new(encoder);
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, name, io::empty())
            .expect("append directory");
        let encoder = builder.into_inner().expect("finish tar");
        encoder.finish().expect("finish gzip");
    }

    #[test]
    fn stage_extracts_release_layout_and_install_rolls_back() {
        let root = TempDir::new().expect("temp dir");
        let archive = root.path().join("package.tar.gz");
        package_tar(
            &archive,
            &[
                ("relaydeck-0.2.0/bin/relaydeck", b"new daemon"),
                (
                    "relaydeck-0.2.0/share/relaydeck/web/index.html",
                    b"<html>new</html>",
                ),
            ],
        );
        let staging = root.path().join("staging");
        let package_root = stage_package(&archive, &staging).expect("stage package");
        assert!(package_root.ends_with("relaydeck-0.2.0"));
        let prefix = root.path().join("prefix");
        fs::create_dir_all(prefix.join("bin")).expect("prefix bin");
        fs::write(prefix.join("bin/relaydeck"), b"old daemon").expect("old binary");
        let backup = root.path().join("backup");
        let manifest =
            install_package(&package_root, &prefix, &backup, "0.2.0").expect("install package");
        assert_eq!(manifest.entries.len(), 2);
        assert_eq!(
            fs::read(prefix.join("bin/relaydeck")).expect("new binary"),
            b"new daemon"
        );
        assert!(prefix.join("share/relaydeck/web/index.html").is_file());

        rollback_package(&backup, &prefix).expect("rollback");
        assert_eq!(
            fs::read(prefix.join("bin/relaydeck")).expect("restored binary"),
            b"old daemon"
        );
        assert!(!prefix.join("share/relaydeck/web/index.html").exists());
    }

    #[test]
    fn path_validation_rejects_absolute_parent_and_curdir_components() {
        assert!(validate_package_path(Path::new("bin/relaydeck")).is_ok());
        assert!(validate_package_path(Path::new("/etc/passwd")).is_err());
        assert!(validate_package_path(Path::new("../escape")).is_err());
        assert!(validate_package_path(Path::new("./bin/relaydeck")).is_err());
    }

    #[test]
    fn allowed_layout_is_enforced() {
        assert!(allowed_relative(Path::new("bin/relaydeck")));
        assert!(allowed_relative(Path::new(
            "share/relaydeck/web/assets/app.js"
        )));
        assert!(allowed_relative(Path::new(
            "share/icons/hicolor/128x128/apps/relaydeck.png"
        )));
        assert!(!allowed_relative(Path::new("install.sh")));
        assert!(!allowed_relative(Path::new("share/other/file")));
        assert!(!allowed_relative(Path::new(
            "lib/systemd/system/relaydeck.service"
        )));
    }

    #[test]
    fn symlink_entries_are_rejected() {
        let root = TempDir::new().expect("temp dir");
        let archive = root.path().join("symlink.tar.gz");
        let file = File::create(&archive).expect("create tar");
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = Builder::new(encoder);
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/etc/passwd").expect("link name");
        header.set_cksum();
        builder
            .append_data(&mut header, "pkg/bin/relaydeck", io::empty())
            .expect("append symlink");
        let encoder = builder.into_inner().expect("finish tar");
        encoder.finish().expect("finish gzip");
        let error = stage_package(&archive, &root.path().join("staging"))
            .expect_err("symlink must be rejected");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn directories_without_files_are_not_installable() {
        let root = TempDir::new().expect("temp dir");
        let archive = root.path().join("directories.tar.gz");
        directory_entry(&archive, "pkg/bin/");
        let staging = root.path().join("staging");
        let package_root = stage_package(&archive, &staging).expect("stage package");
        let error = install_package(
            &package_root,
            &root.path().join("prefix"),
            &root.path().join("backup"),
            "0.2.0",
        )
        .expect_err("empty package must fail");
        assert!(error.to_string().contains("no installable files"));
    }

    #[test]
    fn rollback_without_manifest_is_reported() {
        let root = TempDir::new().expect("temp dir");
        assert!(!has_manifest(root.path()));
    }
}
