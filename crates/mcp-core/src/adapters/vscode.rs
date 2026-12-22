use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["servers"],
    url_mode: UrlKeyMode::UrlOnly,
    allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
};

pub struct VscodeAdapter {
    path_override: Option<PathBuf>,
}

impl VscodeAdapter {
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
        resolve_vscode_path(config_dir.as_deref())
    }
}

fn resolve_vscode_path(config_dir: Option<&Path>) -> AppResult<PathBuf> {
    let dir =
        config_dir.ok_or_else(|| AppError::Message("could not resolve config directory".into()))?;
    Ok(dir.join("Code").join("User").join("mcp.json"))
}

impl Default for VscodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for VscodeAdapter {
    fn id(&self) -> &'static str {
        "vscode"
    }

    fn display_name(&self) -> &'static str {
        "VS Code"
    }

    fn format_id(&self) -> &'static str {
        "vscode-mcp-json"
    }

    fn brand_key(&self) -> &'static str {
        "vscode"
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
    fn vscode_metadata_and_default_path() {
        let adapter = VscodeAdapter::new();
        assert_eq!(adapter.id(), "vscode");
        assert_eq!(adapter.display_name(), "VS Code");
        assert_eq!(adapter.format_id(), "vscode-mcp-json");
        assert_eq!(adapter.brand_key(), "vscode");
        assert!(!adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Sse, Transport::Http]
        );
        assert_eq!(
            resolve_vscode_path(Some(Path::new("/cfg"))).unwrap(),
            PathBuf::from("/cfg")
                .join("Code")
                .join("User")
                .join("mcp.json")
        );
        assert!(resolve_vscode_path(None).is_err());
    }

    #[test]
    fn vscode_uses_servers_root_key_and_preserves_inputs_array() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(&path, include_str!("../../tests/fixtures/vscode_mcp.json")).unwrap();
        let adapter = VscodeAdapter::with_path(path);

        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 2);
        let github = entries.iter().find(|e| e.name == "github").unwrap();
        assert_eq!(github.transport, Transport::Http);
        assert_eq!(
            github.headers.as_ref().unwrap()["Authorization"],
            "Bearer ${input:api-key}"
        );

        let added = McpEntry {
            name: "remote".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://vscode.example.com/sse".into()),
            headers: Some(BTreeMap::from([("X-Mode".into(), "sse".into())])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&added).unwrap();

        let after_upsert: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(after_upsert["inputs"][0]["id"], "api-key");
        assert!(after_upsert.get("mcpServers").is_none());
        assert_eq!(
            after_upsert["servers"]["remote"]["url"],
            "https://vscode.example.com/sse"
        );

        adapter.replace_all_entries(&[added]).unwrap();
        let after_replace: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(after_replace["inputs"][0]["id"], "api-key");
        assert!(after_replace["servers"].get("github").is_none());
        assert!(after_replace["servers"].get("local").is_none());
        assert_eq!(
            after_replace["servers"]["remote"]["headers"]["X-Mode"],
            "sse"
        );
    }

    #[test]
    fn vscode_upsert_creates_servers_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let adapter = VscodeAdapter::with_path(path.clone());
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
        assert!(root.get("servers").is_some());
        assert!(root.get("mcpServers").is_none());
        assert_eq!(root["servers"]["first"]["command"], "npx");
    }
}
