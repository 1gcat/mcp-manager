use std::path::PathBuf;

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema::standard();

pub struct CursorAdapter {
    path_override: Option<PathBuf>,
}

impl CursorAdapter {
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
        let home = dirs::home_dir()
            .ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
        Ok(home.join(".cursor").join("mcp.json"))
    }
}

impl Default for CursorAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for CursorAdapter {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn display_name(&self) -> &'static str {
        "Cursor"
    }

    fn format_id(&self) -> &'static str {
        "cursor-mcp-json"
    }

    fn brand_key(&self) -> &'static str {
        "cursor"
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
    use super::*;

    #[test]
    fn cursor_list_upsert_remove_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(&path, include_str!("../../tests/fixtures/cursor_mcp.json")).unwrap();
        let adapter = CursorAdapter::with_path(path.clone());
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "memory");

        let mut entry = list[0].clone();
        entry.name = "memory2".into();
        adapter.upsert_entry(&entry).unwrap();
        assert_eq!(adapter.list_entries().unwrap().len(), 2);

        adapter.remove_entry("memory").unwrap();
        let names: Vec<_> = adapter
            .list_entries()
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["memory2".to_string()]);
    }

    #[test]
    fn cursor_upsert_creates_skeleton_only_when_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let adapter = CursorAdapter::with_path(path.clone());
        adapter.upsert_entry(&sample_entry("first")).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("mcpServers"));
        assert!(raw.contains("first"));
    }

    #[test]
    fn cursor_replace_all_preserves_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcpServers":{"old":{"command":"old"}}}"#,
        )
        .unwrap();
        let adapter = CursorAdapter::with_path(path);
        adapter
            .replace_all_entries(&[sample_entry("next")])
            .unwrap();
        let root: serde_json::Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert!(root["mcpServers"].get("old").is_none());
        assert_eq!(root["mcpServers"]["next"]["command"], "npx");
    }

    #[cfg(windows)]
    #[test]
    fn cursor_upsert_and_replace_all_keep_sibling_keys_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let original = r#"{"theme":"dark","mcpServers":{"memory":{"command":"old"}}}"#;
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = CursorAdapter::with_path(path.clone());
        let err = adapter
            .upsert_entry(&sample_entry("fresh"))
            .expect_err("unreadable config must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[sample_entry("fresh")])
            .expect_err("unreadable config must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn cursor_list_accepts_trailing_commas_jsonc() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{
  "mcpServers": {
    "dbx": {
      "command": "C:\\tools\\dbx.exe",
    },
  }
}
"#,
        )
        .unwrap();
        let adapter = CursorAdapter::with_path(path);
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "dbx");
        assert_eq!(list[0].command.as_deref(), Some(r"C:\tools\dbx.exe"));
    }

    fn sample_entry(name: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        }
    }
}
