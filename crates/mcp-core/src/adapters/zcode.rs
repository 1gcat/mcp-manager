use std::path::PathBuf;

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema::zcode();

pub struct ZcodeAdapter {
    path_override: Option<PathBuf>,
}

impl ZcodeAdapter {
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
        Ok(home.join(".zcode").join("cli").join("config.json"))
    }
}

impl Default for ZcodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for ZcodeAdapter {
    fn id(&self) -> &'static str {
        "zcode"
    }

    fn display_name(&self) -> &'static str {
        "ZCode"
    }

    fn format_id(&self) -> &'static str {
        "zcode-config-json"
    }

    fn brand_key(&self) -> &'static str {
        "zcode"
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
    use serde_json::{Map, Value};

    use super::*;

    #[test]
    fn zcode_detect_false_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let adapter = ZcodeAdapter::with_path(path);
        assert!(!adapter.detect().unwrap());
    }

    #[test]
    fn zcode_list_reads_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/zcode_config.json"),
        )
        .unwrap();
        let adapter = ZcodeAdapter::with_path(path);
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "github");
        assert_eq!(list[0].transport, Transport::Stdio);
    }

    #[test]
    fn zcode_upsert_preserves_theme() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/zcode_config.json"),
        )
        .unwrap();
        let adapter = ZcodeAdapter::with_path(path);

        let new_entry = McpEntry {
            name: "extra".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        };
        adapter.upsert_entry(&new_entry).unwrap();

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root.get("theme").and_then(|v| v.as_str()), Some("dark"));
        assert_eq!(adapter.list_entries().unwrap().len(), 2);
    }

    #[test]
    fn zcode_replace_all_preserves_theme_and_nested_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcp":{"keepNested":true,"servers":{"github":{"command":"npx"}}}}"#,
        )
        .unwrap();
        let adapter = ZcodeAdapter::with_path(path);
        adapter
            .replace_all_entries(&[McpEntry {
                name: "fresh".into(),
                transport: Transport::Stdio,
                command: Some("uvx".into()),
                args: None,
                url: None,
                headers: None,
                env: None,
                extras: Map::new(),
            }])
            .unwrap();
        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert_eq!(root["mcp"]["keepNested"], true);
        assert!(root["mcp"]["servers"].get("github").is_none());
        assert_eq!(root["mcp"]["servers"]["fresh"]["command"], "uvx");
    }

    #[test]
    fn zcode_upsert_creates_default_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let adapter = ZcodeAdapter::with_path(path.clone());

        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        };
        adapter.upsert_entry(&entry).unwrap();
        assert!(path.is_file());

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            root.pointer("/mcp/servers/first/command")
                .and_then(|v| v.as_str()),
            Some("npx")
        );
    }

    #[cfg(windows)]
    #[test]
    fn zcode_upsert_and_replace_all_keep_theme_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let original = include_str!("../../tests/fixtures/zcode_config.json");
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = ZcodeAdapter::with_path(path.clone());
        let entry = McpEntry {
            name: "fresh".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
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
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after, original);
        assert!(after.contains("dark"));
    }
}
