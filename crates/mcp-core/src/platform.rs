use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{AppError, AppResult};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const DEFAULT_PATHEXT: &[&str] = &[".EXE", ".CMD", ".BAT", ".COM"];

pub fn is_supported() -> bool {
    cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))
}

pub fn unsupported_message() -> &'static str {
    "This operating system is not supported yet. MCP Manager supports Windows, macOS, and Linux."
}

pub fn configure_hidden_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

pub fn resolve_executable(cmd: &str) -> PathBuf {
    if cmd.is_empty() {
        return PathBuf::from(cmd);
    }
    let path = Path::new(cmd);
    let pathext = default_pathext();
    if path.is_absolute() || has_path_separator(cmd) {
        if let Some(found) = check_candidate_path(path, &pathext) {
            return found;
        }
        return path.to_path_buf();
    }
    let search_dirs = executable_search_dirs();
    resolve_executable_in(cmd, &search_dirs, &pathext)
}

pub fn reveal_in_file_manager(path: &Path) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        build_reveal_command(path).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let target = reveal_parent_dir(path);
        open::that(target).map_err(|e| AppError::Message(e.to_string()))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err(AppError::Message(unsupported_message().to_string()))
    }
}

pub fn open_url(url: &str) -> AppResult<()> {
    if !is_supported() {
        return Err(AppError::Message(unsupported_message().to_string()));
    }
    if !crate::updater::is_safe_https_url(url) {
        return Err(AppError::Message(format!(
            "Refusing to open unsafe URL: {url}"
        )));
    }
    open::that_detached(url).map_err(|e| AppError::Message(e.to_string()))
}

#[cfg(target_os = "windows")]
fn build_reveal_command(path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("explorer.exe");
    let normalized = normalize_windows_path(path);
    cmd.raw_arg(format!("/select,\"{normalized}\""));
    cmd.inherit_handles(false);
    cmd
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_path(path: &Path) -> String {
    path.display().to_string().replace('/', "\\")
}

#[cfg(any(target_os = "linux", test))]
fn reveal_parent_dir(path: &Path) -> &Path {
    if path.is_dir() {
        return path;
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn has_path_separator(cmd: &str) -> bool {
    cmd.contains('/') || cmd.contains('\\')
}

fn default_pathext() -> Vec<String> {
    #[cfg(windows)]
    {
        if let Some(raw) = std::env::var_os("PATHEXT") {
            let exts: Vec<String> = raw
                .to_string_lossy()
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if s.starts_with('.') {
                        s.to_string()
                    } else {
                        format!(".{s}")
                    }
                })
                .collect();
            if !exts.is_empty() {
                return exts;
            }
        }
        DEFAULT_PATHEXT.iter().map(|s| (*s).to_string()).collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

fn executable_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/bin"));
        }
    }
    dirs
}

fn check_candidate_path(candidate: &Path, pathext: &[String]) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    if candidate.extension().is_none() {
        let base = candidate.as_os_str();
        for ext in pathext {
            let mut with_ext = base.to_os_string();
            with_ext.push(ext);
            let p = PathBuf::from(with_ext);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn resolve_executable_in(cmd: &str, search_dirs: &[PathBuf], pathext: &[String]) -> PathBuf {
    let as_path = Path::new(cmd);
    if as_path.is_absolute() || has_path_separator(cmd) {
        return check_candidate_path(as_path, pathext).unwrap_or_else(|| as_path.to_path_buf());
    }
    for dir in search_dirs {
        let candidate = dir.join(cmd);
        if let Some(found) = check_candidate_path(&candidate, pathext) {
            return found;
        }
    }
    PathBuf::from(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_platforms_are_supported() {
        assert_eq!(
            is_supported(),
            cfg!(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))
        );
    }

    #[test]
    fn unsupported_message_mentions_desktop_platforms() {
        let msg = unsupported_message();
        assert!(msg.contains("Windows"));
        assert!(msg.contains("macOS"));
        assert!(msg.contains("Linux"));
    }

    #[test]
    fn configure_hidden_command_does_not_fail() {
        let mut cmd = Command::new("git");
        configure_hidden_command(&mut cmd);
    }

    #[test]
    fn resolve_executable_finds_explicit_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("my-tool.exe");
        std::fs::write(&bin, b"").unwrap();
        assert_eq!(resolve_executable(bin.to_str().unwrap()), bin);
    }

    #[test]
    fn resolve_executable_scans_dirs_and_pathext() {
        let dir = tempfile::tempdir().unwrap();
        let cmd_file = dir.path().join("npx.CMD");
        std::fs::write(&cmd_file, b"").unwrap();
        let exts = vec![".EXE".into(), ".CMD".into(), ".BAT".into(), ".COM".into()];
        let found = resolve_executable_in("npx", &[dir.path().to_path_buf()], &exts);
        assert_eq!(found, cmd_file);
        assert_eq!(
            resolve_executable_in("missing-tool", &[dir.path().to_path_buf()], &exts),
            PathBuf::from("missing-tool")
        );
    }

    #[test]
    fn reveal_parent_dir_handles_bare_filename_nested_path_and_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(reveal_parent_dir(Path::new("mcp.json")), Path::new("."));
        assert_eq!(
            reveal_parent_dir(Path::new("dir/mcp.json")),
            Path::new("dir")
        );
        assert_eq!(reveal_parent_dir(dir.path()), dir.path());
    }

    #[test]
    fn normalize_windows_path_replaces_forward_slashes() {
        assert_eq!(
            normalize_windows_path(Path::new("C:/Users/dev/.cursor/mcp.json")),
            r"C:\Users\dev\.cursor\mcp.json"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn build_reveal_command_targets_explorer_without_inheriting_handles() {
        let cmd = build_reveal_command(Path::new("C:/Users/dev/.cursor/mcp.json"));
        assert_eq!(cmd.get_program(), "explorer.exe");
    }

    #[test]
    fn open_url_rejects_non_https_and_malformed_urls() {
        for bad in [
            "",
            "http://github.com/1gcat/mcp-manager",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "https://user@evil.example/tag",
            "https://github.com/1gcat/mcp manager",
            "https://github.com/1gcat/mcp-manager\r\n",
            "https:///no-host",
            r"https://\",
            r#"https://github.com/1gcat/mcp-manager/releases/tag/v1"--arg=evil"#,
            "https://github.com:0/",
            "https://[not-ipv6]/",
        ] {
            assert!(
                open_url(bad).is_err(),
                "expected open_url to reject unsafe url {bad:?}"
            );
        }
    }
}
