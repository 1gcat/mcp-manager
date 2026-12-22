use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["mcpServers"],
    url_mode: UrlKeyMode::UrlOnly,
    allowed_transports: &[Transport::Stdio],
};

pub struct ClaudeDesktopAdapter {
    path_override: Option<PathBuf>,
}

impl ClaudeDesktopAdapter {
    pub fn new() -> Self {
        Self {
            path_override: None,
        }
    }

    pub fn with_path(path: PathBuf) -> Self {
        Self {
            path_override: Some(path),
        }
    }

    fn resolved_path(&self) -> AppResult<PathBuf> {
        if let Some(path) = &self.path_override {
            return Ok(path.clone());
        }
        let config_dir = dirs::config_dir();
        resolve_claude_desktop_path(config_dir.as_deref())
    }
}

fn resolve_claude_desktop_path(config_dir: Option<&Path>) -> AppResult<PathBuf> {
    let dir =
        config_dir.ok_or_else(|| AppError::Message("could not resolve config directory".into()))?;
    Ok(dir.join("Claude").join("claude_desktop_config.json"))
}

impl Default for ClaudeDesktopAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for ClaudeDesktopAdapter {
    fn id(&self) -> &'static str {
        "claude-desktop"
    }

    fn display_name(&self) -> &'static str {
        "Claude Desktop"
    }

    fn format_id(&self) -> &'static str {
        "claude-desktop-json"
    }

    fn brand_key(&self) -> &'static str {
        "claude"
    }

    fn is_shared_config(&self) -> bool {
        false
    }

    fn supported_transports(&self) -> &'static [Transport] {
        SCHEMA.allowed_transports
    }

    fn config_path(&self) -> AppResult<PathBuf> {
        self.resolved_path()
    }

    fn detect(&self) -> AppResult<bool> {
        Ok(self.resolved_path()?.is_file())
    }

    fn read_raw(&self) -> AppResult<String> {
        let path = self.resolved_path()?;
        crate::adapters::read_config_text(self.id(), &path)
    }

    fn write_raw(&self, raw: &str) -> AppResult<()> {
        let path = self.resolved_path()?;
        crate::adapters::write_config_json(self.id(), &path, raw)
    }

    fn list_entries(&self) -> AppResult<Vec<McpEntry>> {
        json_mcp_servers::parse_servers_with(&self.read_raw()?, &SCHEMA)
    }

    fn upsert_entry(&self, entry: &McpEntry) -> AppResult<()> {
        let path = self.resolved_path()?;
        let raw = crate::adapters::read_or_skeleton(self.id(), &path, self.read_raw(), || {
            SCHEMA.skeleton()
        })?;
        let updated = json_mcp_servers::upsert_with(&raw, entry, &SCHEMA)?;
        self.write_raw(&updated)
    }

    fn remove_entry(&self, name: &str) -> AppResult<()> {
        let raw = self.read_raw()?;
        let updated = json_mcp_servers::remove_with(&raw, name, &SCHEMA)?;
        self.write_raw(&updated)
    }

    fn replace_all_entries(&self, entries: &[McpEntry]) -> AppResult<()> {
        let path = self.resolved_path()?;
        let raw = crate::adapters::read_or_skeleton(self.id(), &path, self.read_raw(), || {
            SCHEMA.skeleton()
        })?;
        let updated = json_mcp_servers::replace_all_with(&raw, entries, &SCHEMA)?;
        self.write_raw(&updated)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn claude_desktop_metadata_and_default_path() {
        let adapter = ClaudeDesktopAdapter::new();
        assert_eq!(adapter.id(), "claude-desktop");
        assert_eq!(adapter.display_name(), "Claude Desktop");
        assert_eq!(adapter.format_id(), "claude-desktop-json");
        assert_eq!(adapter.brand_key(), "claude");
        assert!(!adapter.is_shared_config());
        assert_eq!(adapter.supported_transports(), &[Transport::Stdio]);
        assert_eq!(
            resolve_claude_desktop_path(Some(Path::new("/cfg"))).unwrap(),
            PathBuf::from("/cfg")
                .join("Claude")
                .join("claude_desktop_config.json")
        );
        assert!(resolve_claude_desktop_path(None).is_err());
    }

    #[test]
    fn claude_desktop_rejects_http_and_sse_with_unsafe_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude_desktop_config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/claude_desktop.json"),
        )
        .unwrap();
        let adapter = ClaudeDesktopAdapter::with_path(path);

        for (name, transport) in [("http-srv", Transport::Http), ("sse-srv", Transport::Sse)] {
            let entry = McpEntry {
                name: name.into(),
                transport,
                command: None,
                args: None,
                url: Some("https://example.com/mcp".into()),
                headers: None,
                env: None,
                extras: Default::default(),
            };
            let err = adapter.upsert_entry(&entry).unwrap_err();
            assert!(err.to_string().contains("unsafe mapping"), "{err}");
            let err2 = adapter.replace_all_entries(&[entry]).unwrap_err();
            assert!(err2.to_string().contains("unsafe mapping"), "{err2}");
        }
    }

    #[test]
    fn claude_desktop_preserves_siblings_and_roundtrips_stdio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude_desktop_config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/claude_desktop.json"),
        )
        .unwrap();
        let adapter = ClaudeDesktopAdapter::with_path(path);
        assert_eq!(adapter.list_entries().unwrap().len(), 1);

        let entry = McpEntry {
            name: "memory".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        let after: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(after["globalShortcut"], "Ctrl+Space");
        assert_eq!(adapter.list_entries().unwrap().len(), 2);

        adapter.replace_all_entries(&[entry]).unwrap();
        let replaced: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(replaced["globalShortcut"], "Ctrl+Space");
        assert!(replaced["mcpServers"].get("filesystem").is_none());
        assert_eq!(replaced["mcpServers"]["memory"]["command"], "npx");
    }

    #[test]
    fn claude_desktop_upsert_creates_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude_desktop_config.json");
        let adapter = ClaudeDesktopAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());
        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("uvx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root["mcpServers"]["first"]["command"], "uvx");
    }
}
