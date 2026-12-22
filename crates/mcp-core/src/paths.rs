use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};

pub fn exe_dir() -> AppResult<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| AppError::Message(e.to_string()))?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| AppError::Message("executable path has no parent directory".into()))
}

pub fn data_dir() -> AppResult<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| AppError::Message(e.to_string()))?;
    Ok(data_dir_from_exe(&exe))
}

pub fn data_dir_from_exe(exe: &Path) -> PathBuf {
    if let Some(macos_dir) = exe.parent()
        && macos_dir.file_name() == Some(OsStr::new("MacOS"))
        && let Some(contents_dir) = macos_dir.parent()
        && contents_dir.file_name() == Some(OsStr::new("Contents"))
        && let Some(bundle_dir) = contents_dir.parent()
        && bundle_dir
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && let Some(bundle_parent) = bundle_dir.parent()
    {
        return bundle_parent.join("data");
    }
    exe.parent()
        .map(|parent| parent.join("data"))
        .unwrap_or_else(|| PathBuf::from("data"))
}

pub fn backup_dir(data_root: &Path) -> PathBuf {
    data_root.join("backup")
}

pub fn ensure_data_layout_at(root: &Path) -> AppResult<()> {
    fs_create(root)?;
    fs_create(&root.join("templates"))?;
    fs_create(&root.join("logs"))?;
    Ok(())
}

pub fn ensure_data_layout() -> AppResult<()> {
    ensure_data_layout_at(&data_dir()?)
}

fn fs_create(p: &Path) -> AppResult<()> {
    std::fs::create_dir_all(p)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_data_layout_creates_expected_dirs() {
        let root = tempfile::tempdir().unwrap();
        ensure_data_layout_at(root.path()).unwrap();
        assert!(root.path().join("templates").is_dir());
        assert!(root.path().join("logs").is_dir());
        assert!(!root.path().join("cache").exists());
    }

    #[test]
    fn data_dir_from_macos_app_bundle_resolves_beside_bundle() {
        let exe = Path::new("/Applications/MCP Manager.app/Contents/MacOS/mcp-manager");
        assert_eq!(data_dir_from_exe(exe), PathBuf::from("/Applications/data"));
    }

    #[test]
    fn data_dir_from_standard_exe_resolves_beside_binary() {
        let exe = Path::new("/opt/mcp-manager/mcp-manager");
        assert_eq!(
            data_dir_from_exe(exe),
            PathBuf::from("/opt/mcp-manager/data")
        );
    }

    #[test]
    fn backup_dir_is_nested_under_data_root() {
        let root = Path::new("/opt/mcp-manager/data");
        assert_eq!(
            backup_dir(root),
            PathBuf::from("/opt/mcp-manager/data/backup")
        );
    }
}
