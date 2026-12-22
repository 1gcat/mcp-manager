use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["mcpServers"],
    url_mode: UrlKeyMode::PreferUrlAcceptServerUrl,
    allowed_transports: &[Transport::Stdio, Transport::Http],
};

pub struct AntigravityAdapter {
    path_override: Option<PathBuf>,
}

impl AntigravityAdapter {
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
        resolve_antigravity_path(home.as_deref())
    }
}

fn resolve_antigravity_path(home: Option<&Path>) -> AppResult<PathBuf> {
    let home = home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
    Ok(home.join(".gemini").join("config").join("mcp_config.json"))
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for AntigravityAdapter {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn display_name(&self) -> &'static str {
        "Google Antigravity"
    }

    fn format_id(&self) -> &'static str {
        "antigravity-mcp-json"
    }

    fn brand_key(&self) -> &'static str {
        "antigravity"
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
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::*;

    #[test]
    fn antigravity_metadata_and_default_path() {
        let adapter = AntigravityAdapter::new();
        assert_eq!(adapter.id(), "antigravity");
        assert_eq!(adapter.display_name(), "Google Antigravity");
        assert_eq!(adapter.format_id(), "antigravity-mcp-json");
        assert_eq!(adapter.brand_key(), "antigravity");
        assert!(!adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Http]
        );
        assert_eq!(
            resolve_antigravity_path(Some(Path::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u")
                .join(".gemini")
                .join("config")
                .join("mcp_config.json")
        );
        assert!(resolve_antigravity_path(None).is_err());
    }

    #[test]
    fn antigravity_reads_legacy_server_url_and_rejects_sse() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/antigravity_mcp.json"),
        )
        .unwrap();
        let adapter = AntigravityAdapter::with_path(path);
        let entries = adapter.list_entries().unwrap();
        let remote = entries.iter().find(|e| e.name == "legacy-remote").unwrap();
        assert_eq!(remote.transport, Transport::Http);
        assert_eq!(remote.url.as_deref(), Some("https://ag.example.com/mcp"));
        assert_eq!(
            remote.headers.as_ref().unwrap()["Authorization"],
            "Bearer ag-token"
        );
        assert!(!remote.extras.contains_key("serverUrl"));

        let sse = McpEntry {
            name: "bad-sse".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://ag.example.com/sse".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = adapter.upsert_entry(&sse).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping"), "{err}");
        let err2 = adapter.replace_all_entries(&[sse]).unwrap_err();
        assert!(err2.to_string().contains("unsafe mapping"), "{err2}");
    }

    #[test]
    fn antigravity_preserves_server_url_in_place_and_writes_url_for_new_remote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/antigravity_mcp.json"),
        )
        .unwrap();
        let adapter = AntigravityAdapter::with_path(path);

        let mut legacy = adapter
            .list_entries()
            .unwrap()
            .into_iter()
            .find(|e| e.name == "legacy-remote")
            .unwrap();
        legacy.url = Some("https://ag.example.com/mcp/v2".into());
        adapter.upsert_entry(&legacy).unwrap();

        let fresh = McpEntry {
            name: "new-remote".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://new.example.com/mcp".into()),
            headers: Some(BTreeMap::from([("X-Test".into(), "1".into())])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&fresh).unwrap();

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["legacy-remote"]["serverUrl"],
            "https://ag.example.com/mcp/v2"
        );
        assert!(root["mcpServers"]["legacy-remote"].get("url").is_none());
        assert_eq!(
            root["mcpServers"]["new-remote"]["url"],
            "https://new.example.com/mcp"
        );
        assert!(root["mcpServers"]["new-remote"].get("serverUrl").is_none());
    }

    #[test]
    fn antigravity_upsert_creates_skeleton_and_remove_works() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        let adapter = AntigravityAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());

        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        assert!(path.is_file());
        assert!(adapter.detect().unwrap());
        adapter.remove_entry("first").unwrap();
        assert!(adapter.list_entries().unwrap().is_empty());
    }

    #[test]
    fn antigravity_accepts_jsonc_trailing_commas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        std::fs::write(
            &path,
            r#"{
  // Antigravity config
  "mcpServers": {
    "remote": {
      "url": "https://ag.example.com/mcp",
    },
  }
}"#,
        )
        .unwrap();
        let adapter = AntigravityAdapter::with_path(path);
        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].transport, Transport::Http);
    }
}
