use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

pub mod antigravity;
pub mod claude_code;
pub mod claude_desktop;
pub mod codex;
pub mod cursor;
pub mod deepseek;
pub mod gemini_cli;
pub mod json_mcp_servers;
pub mod jsonc;
pub mod qoder;
pub mod template_format;
pub mod vscode;
pub mod windsurf;
pub mod zcode;

pub trait AgentAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn format_id(&self) -> &'static str;
    fn brand_key(&self) -> &'static str;
    fn is_shared_config(&self) -> bool;
    fn supported_transports(&self) -> &'static [Transport];
    fn config_path(&self) -> AppResult<PathBuf>;
    fn detect(&self) -> AppResult<bool>;
    fn read_raw(&self) -> AppResult<String>;
    fn write_raw(&self, raw: &str) -> AppResult<()>;
    fn list_entries(&self) -> AppResult<Vec<McpEntry>>;
    fn upsert_entry(&self, entry: &McpEntry) -> AppResult<()>;
    fn remove_entry(&self, name: &str) -> AppResult<()>;
    fn replace_all_entries(&self, entries: &[McpEntry]) -> AppResult<()>;
}

pub fn validate_raw_by_format(format_id: &str, raw: &str) -> AppResult<()> {
    match format_id {
        "dsh-cordis-patch-yaml" => {
            let _: serde_yaml_ng::Value = serde_yaml_ng::from_str(raw)?;
            Ok(())
        }
        "codex-config-toml" => {
            let _: toml_edit::DocumentMut = raw.parse()?;
            Ok(())
        }
        _ => {
            let _: serde_json::Value = jsonc::parse_value(raw)?;
            Ok(())
        }
    }
}

pub(crate) fn non_empty_env_dir(val: Option<&OsStr>) -> Option<&OsStr> {
    val.filter(|s| !s.is_empty() && s.to_str().is_none_or(|t| !t.trim().is_empty()))
}

pub(crate) fn read_config_text(agent: &str, path: &Path) -> AppResult<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) => {
            let app_err = AppError::Io(err);
            if !app_err.is_not_found() {
                tracing::error!(
                    agent,
                    path = %path.display(),
                    error = %app_err,
                    "config read failed"
                );
            }
            Err(app_err)
        }
    }
}

/// Empty skeleton only when the file is missing. Any other read error must
/// surface so a later write cannot replace an existing config.
pub(crate) fn read_or_skeleton(
    agent: &str,
    path: &Path,
    read: AppResult<String>,
    skeleton: impl FnOnce() -> String,
) -> AppResult<String> {
    match read {
        Ok(raw) => Ok(raw),
        Err(err) if err.is_not_found() => Ok(skeleton()),
        Err(err) => {
            tracing::error!(
                agent,
                path = %path.display(),
                error = %err,
                "refusing to replace config with an empty skeleton"
            );
            Err(err)
        }
    }
}

pub(crate) fn write_config_json(agent: &str, path: &Path, raw: &str) -> AppResult<()> {
    let result = write_json_atomic(path, raw);
    if let Err(err) = &result {
        tracing::error!(
            agent,
            path = %path.display(),
            error = %err,
            "config write failed"
        );
    }
    result
}

pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.persist(path)
        .map_err(|err| AppError::from(err.error))?;
    Ok(())
}

fn write_json_atomic(path: &Path, raw: &str) -> AppResult<()> {
    // Accept JSONC (comments / trailing commas) on write validation; persist bytes as-is.
    let _: serde_json::Value = jsonc::parse_value(raw)?;
    atomic_write_bytes(path, raw.as_bytes())
}

/// Built-in agent adapters (fixed registry order).
pub fn all_agent_adapters() -> Vec<Box<dyn AgentAdapter>> {
    vec![
        Box::new(antigravity::AntigravityAdapter::new()),
        Box::new(cursor::CursorAdapter::new()),
        Box::new(claude_code::ClaudeCodeAdapter::new()),
        Box::new(claude_desktop::ClaudeDesktopAdapter::new()),
        Box::new(codex::CodexAdapter::new()),
        Box::new(vscode::VscodeAdapter::new()),
        Box::new(windsurf::WindsurfAdapter::new()),
        Box::new(gemini_cli::GeminiCliAdapter::new()),
        Box::new(zcode::ZcodeAdapter::new()),
        Box::new(qoder::QoderAdapter::new()),
        Box::new(deepseek::DeepseekAdapter::global()),
        Box::new(deepseek::DeepseekAdapter::web()),
        Box::new(deepseek::DeepseekAdapter::desktop()),
    ]
}

pub fn resolve_agent_by_id(id: &str, path: Option<PathBuf>) -> AppResult<Box<dyn AgentAdapter>> {
    let adapter: Box<dyn AgentAdapter> = match id {
        "antigravity" => match path {
            Some(p) => Box::new(antigravity::AntigravityAdapter::with_path(p)),
            None => Box::new(antigravity::AntigravityAdapter::new()),
        },
        "cursor" => match path {
            Some(p) => Box::new(cursor::CursorAdapter::with_path(p)),
            None => Box::new(cursor::CursorAdapter::new()),
        },
        "claude-code" => match path {
            Some(p) => Box::new(claude_code::ClaudeCodeAdapter::with_path(p)),
            None => Box::new(claude_code::ClaudeCodeAdapter::new()),
        },
        "claude-desktop" => match path {
            Some(p) => Box::new(claude_desktop::ClaudeDesktopAdapter::with_path(p)),
            None => Box::new(claude_desktop::ClaudeDesktopAdapter::new()),
        },
        "codex" => match path {
            Some(p) => Box::new(codex::CodexAdapter::with_path(p)),
            None => Box::new(codex::CodexAdapter::new()),
        },
        "vscode" => match path {
            Some(p) => Box::new(vscode::VscodeAdapter::with_path(p)),
            None => Box::new(vscode::VscodeAdapter::new()),
        },
        "windsurf" => match path {
            Some(p) => Box::new(windsurf::WindsurfAdapter::with_path(p)),
            None => Box::new(windsurf::WindsurfAdapter::new()),
        },
        "gemini-cli" => match path {
            Some(p) => Box::new(gemini_cli::GeminiCliAdapter::with_path(p)),
            None => Box::new(gemini_cli::GeminiCliAdapter::new()),
        },
        "zcode" => match path {
            Some(p) => Box::new(zcode::ZcodeAdapter::with_path(p)),
            None => Box::new(zcode::ZcodeAdapter::new()),
        },
        "qoder" => match path {
            Some(p) => Box::new(qoder::QoderAdapter::with_path(p)),
            None => Box::new(qoder::QoderAdapter::new()),
        },
        "deepseek-global" => match path {
            Some(p) => Box::new(deepseek::DeepseekAdapter::with_profile_path(
                deepseek::DeepseekProfile::Global,
                p,
            )),
            None => Box::new(deepseek::DeepseekAdapter::global()),
        },
        // Legacy id `"deepseek"` maps to the web profile.
        "deepseek" | "deepseek-web" => match path {
            Some(p) => Box::new(deepseek::DeepseekAdapter::with_profile_path(
                deepseek::DeepseekProfile::Web,
                p,
            )),
            None => Box::new(deepseek::DeepseekAdapter::web()),
        },
        "deepseek-desktop" => match path {
            Some(p) => Box::new(deepseek::DeepseekAdapter::with_profile_path(
                deepseek::DeepseekProfile::Desktop,
                p,
            )),
            None => Box::new(deepseek::DeepseekAdapter::desktop()),
        },
        _ => return Err(AppError::Message(format!("unknown agent `{id}`"))),
    };
    Ok(adapter)
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn all_agent_adapters_returns_all_thirteen_in_order() {
        let adapters = all_agent_adapters();
        assert_eq!(adapters.len(), 13);
        let ids: Vec<_> = adapters.iter().map(|a| a.id()).collect();
        assert_eq!(
            ids,
            vec![
                "antigravity",
                "cursor",
                "claude-code",
                "claude-desktop",
                "codex",
                "vscode",
                "windsurf",
                "gemini-cli",
                "zcode",
                "qoder",
                "deepseek-global",
                "deepseek-web",
                "deepseek-desktop",
            ]
        );
        let brands: Vec<_> = adapters.iter().map(|a| a.brand_key()).collect();
        assert_eq!(
            brands,
            vec![
                "antigravity",
                "cursor",
                "claude",
                "claude",
                "openai",
                "vscode",
                "windsurf",
                "gemini",
                "zcode",
                "qoder",
                "deepseek",
                "deepseek",
                "deepseek",
            ]
        );
        let shared: Vec<_> = adapters.iter().map(|a| a.is_shared_config()).collect();
        assert_eq!(
            shared,
            vec![
                false, false, true, false, true, false, false, true, true, true, true, true, true
            ]
        );
    }

    #[test]
    fn resolve_agent_by_id_handles_all_thirteen_legacy_deepseek_and_override() {
        let custom = PathBuf::from("custom-config.file");
        for id in [
            "antigravity",
            "cursor",
            "claude-code",
            "claude-desktop",
            "codex",
            "vscode",
            "windsurf",
            "gemini-cli",
            "zcode",
            "qoder",
            "deepseek-global",
            "deepseek-web",
            "deepseek-desktop",
        ] {
            let adapter = resolve_agent_by_id(id, Some(custom.clone())).unwrap();
            assert_eq!(adapter.id(), id);
            assert_eq!(adapter.config_path().unwrap(), custom);
        }

        let legacy = resolve_agent_by_id("deepseek", None).unwrap();
        assert_eq!(legacy.id(), "deepseek-web");

        let err = resolve_agent_by_id("nonexistent", None)
            .err()
            .expect("unknown agent should error");
        assert!(err.to_string().contains("nonexistent"), "{err}");
    }

    #[test]
    fn validate_raw_by_format_checks_jsonc_yaml_and_toml() {
        assert!(validate_raw_by_format("cursor-mcp-json", r#"{"mcpServers":{},}"#).is_ok());
        assert!(validate_raw_by_format("cursor-mcp-json", "{invalid").is_err());

        assert!(validate_raw_by_format("dsh-cordis-patch-yaml", "- insert: []\n").is_ok());
        assert!(validate_raw_by_format("dsh-cordis-patch-yaml", "[\n").is_err());

        assert!(
            validate_raw_by_format("codex-config-toml", "[mcp_servers.a]\ncommand = \"npx\"\n")
                .is_ok()
        );
        let toml_err = validate_raw_by_format("codex-config-toml", "[mcp_servers.\n").unwrap_err();
        assert!(matches!(toml_err, AppError::Toml(_)), "{toml_err:?}");
    }
}

#[cfg(test)]
mod read_or_skeleton_tests {
    use super::*;

    #[test]
    fn skeleton_is_used_only_when_the_file_is_missing() {
        let missing = AppError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        let raw = read_or_skeleton("cursor", Path::new("mcp.json"), Err(missing), || {
            "{\"mcpServers\":{}}".into()
        })
        .unwrap();
        assert_eq!(raw, "{\"mcpServers\":{}}");
    }

    #[test]
    fn other_read_errors_are_not_replaced_with_a_skeleton() {
        let busy = AppError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "busy",
        ));
        let err = read_or_skeleton("cursor", Path::new("mcp.json"), Err(busy), || {
            "skeleton".into()
        })
        .unwrap_err();
        assert!(!err.is_not_found());
        assert!(!err.to_string().contains("skeleton"));
    }
}

#[cfg(all(test, windows))]
pub(crate) mod test_acl {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub struct ReadDenyGuard {
        path: PathBuf,
        user: String,
    }

    impl ReadDenyGuard {
        pub fn acquire(path: &Path) -> Self {
            let user = current_user();
            let output = Command::new("icacls")
                .arg(path)
                .arg("/deny")
                .arg(format!("{user}:(R)"))
                .output()
                .expect("icacls");
            assert!(
                output.status.success(),
                "icacls deny read failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Self {
                path: path.to_path_buf(),
                user,
            }
        }
    }

    impl Drop for ReadDenyGuard {
        fn drop(&mut self) {
            let _ = Command::new("icacls")
                .arg(&self.path)
                .arg("/remove:d")
                .arg(&self.user)
                .output();
        }
    }

    fn current_user() -> String {
        let output = Command::new("whoami").output().expect("whoami");
        String::from_utf8(output.stdout)
            .expect("whoami utf8")
            .trim()
            .to_string()
    }
}
