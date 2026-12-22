use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema::standard();

pub struct ClaudeCodeAdapter {
    path_override: Option<PathBuf>,
}

impl ClaudeCodeAdapter {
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
        let home = dirs::home_dir();
        resolve_claude_code_path(home.as_deref())
    }
}

fn resolve_claude_code_path(home: Option<&Path>) -> AppResult<PathBuf> {
    let home = home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
    Ok(home.join(".claude.json"))
}

impl Default for ClaudeCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn display_name(&self) -> &'static str {
        "Claude Code"
    }

    fn format_id(&self) -> &'static str {
        "claude-code-json"
    }

    fn brand_key(&self) -> &'static str {
        "claude"
    }

    fn is_shared_config(&self) -> bool {
        true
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
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::*;

    #[test]
    fn claude_code_metadata_and_default_path() {
        let adapter = ClaudeCodeAdapter::new();
        assert_eq!(adapter.id(), "claude-code");
        assert_eq!(adapter.display_name(), "Claude Code");
        assert_eq!(adapter.format_id(), "claude-code-json");
        assert_eq!(adapter.brand_key(), "claude");
        assert!(adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Sse, Transport::Http]
        );
        assert_eq!(
            resolve_claude_code_path(Some(Path::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u").join(".claude.json")
        );
        assert!(resolve_claude_code_path(None).is_err());
    }

    #[test]
    fn claude_code_preserves_projects_and_account_keys_on_upsert_and_replace_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude.json");
        std::fs::write(&path, include_str!("../../tests/fixtures/claude_code.json")).unwrap();
        let adapter = ClaudeCodeAdapter::with_path(path);

        let sse = McpEntry {
            name: "events".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://events.example.com/sse".into()),
            headers: Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer evt".into(),
            )])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&sse).unwrap();

        let after_upsert: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            after_upsert["projects"]["/work/repo"]["hasTrustDialogAccepted"],
            true
        );
        assert_eq!(after_upsert["oauthAccount"]["email"], "a@b");
        assert_eq!(
            after_upsert["mcpServers"]["events"]["headers"]["Authorization"],
            "Bearer evt"
        );
        assert_eq!(adapter.list_entries().unwrap().len(), 3);

        adapter.replace_all_entries(&[sse]).unwrap();
        let after_replace: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            after_replace["projects"]["/work/repo"]["hasTrustDialogAccepted"],
            true
        );
        assert_eq!(after_replace["oauthAccount"]["email"], "a@b");
        assert!(after_replace["mcpServers"].get("context7").is_none());
        assert!(after_replace["mcpServers"].get("memory").is_none());
        assert_eq!(
            after_replace["mcpServers"]["events"]["url"],
            "https://events.example.com/sse"
        );
    }

    #[test]
    fn claude_code_upsert_creates_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude.json");
        let adapter = ClaudeCodeAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());
        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root["mcpServers"]["first"]["command"], "npx");
    }

    #[cfg(windows)]
    #[test]
    fn claude_code_upsert_and_replace_all_keep_projects_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude.json");
        let original = include_str!("../../tests/fixtures/claude_code.json");
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = ClaudeCodeAdapter::with_path(path.clone());
        let entry = McpEntry {
            name: "fresh".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = adapter
            .upsert_entry(&entry)
            .expect_err("unreadable config must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[entry])
            .expect_err("unreadable config must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}
