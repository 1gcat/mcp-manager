use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["mcpServers"],
    url_mode: UrlKeyMode::PreferServerUrlAcceptUrl,
    allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
};

pub struct WindsurfAdapter {
    path_override: Option<PathBuf>,
}

impl WindsurfAdapter {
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
        #[cfg(windows)]
        let devin_config_dir = dirs::config_dir();
        #[cfg(not(windows))]
        let devin_config_dir = home.as_ref().map(|h| h.join(".config"));
        resolve_windsurf_path(home.as_deref(), devin_config_dir.as_deref())
    }
}

fn resolve_windsurf_path(
    home: Option<&Path>,
    devin_config_dir: Option<&Path>,
) -> AppResult<PathBuf> {
    let home = home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
    let legacy = home
        .join(".codeium")
        .join("windsurf")
        .join("mcp_config.json");
    if legacy.is_file() {
        return Ok(legacy);
    }
    if let Some(config_dir) = devin_config_dir {
        let devin = config_dir.join("devin").join("mcp_config.json");
        if devin.is_file() {
            return Ok(devin);
        }
    }
    Ok(legacy)
}

impl Default for WindsurfAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for WindsurfAdapter {
    fn id(&self) -> &'static str {
        "windsurf"
    }

    fn display_name(&self) -> &'static str {
        "Windsurf"
    }

    fn format_id(&self) -> &'static str {
        "windsurf-mcp-json"
    }

    fn brand_key(&self) -> &'static str {
        "windsurf"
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
    fn windsurf_metadata() {
        let adapter = WindsurfAdapter::new();
        assert_eq!(adapter.id(), "windsurf");
        assert_eq!(adapter.display_name(), "Windsurf");
        assert_eq!(adapter.format_id(), "windsurf-mcp-json");
        assert_eq!(adapter.brand_key(), "windsurf");
        assert!(!adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Sse, Transport::Http]
        );
    }

    #[test]
    fn windsurf_writes_server_url_for_new_remote_and_prefers_existing_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cfg = dir.path().join("cfg");
        let legacy_path = home
            .join(".codeium")
            .join("windsurf")
            .join("mcp_config.json");
        let devin_path = cfg.join("devin").join("mcp_config.json");

        // Neither exists -> defaults to legacy path
        assert_eq!(
            resolve_windsurf_path(Some(&home), Some(&cfg)).unwrap(),
            legacy_path
        );

        // Only devin exists -> chooses devin path
        std::fs::create_dir_all(devin_path.parent().unwrap()).unwrap();
        std::fs::write(&devin_path, r#"{"mcpServers":{}}"#).unwrap();
        assert_eq!(
            resolve_windsurf_path(Some(&home), Some(&cfg)).unwrap(),
            devin_path
        );

        // Both exist -> prefers legacy path (priority 1)
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        std::fs::write(&legacy_path, r#"{"mcpServers":{}}"#).unwrap();
        assert_eq!(
            resolve_windsurf_path(Some(&home), Some(&cfg)).unwrap(),
            legacy_path
        );
        assert!(resolve_windsurf_path(None, Some(&cfg)).is_err());

        // New remote entry writes "serverUrl" (not "url")
        let adapter = WindsurfAdapter::with_path(legacy_path);
        let remote = McpEntry {
            name: "remote".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://ws.example.com/new".into()),
            headers: Some(BTreeMap::from([("X-Key".into(), "k".into())])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&remote).unwrap();
        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["remote"]["serverUrl"],
            "https://ws.example.com/new"
        );
        assert!(root["mcpServers"]["remote"].get("url").is_none());
        assert_eq!(root["mcpServers"]["remote"]["headers"]["X-Key"], "k");
    }

    #[test]
    fn windsurf_preserves_existing_url_key_in_place_and_reads_both_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/windsurf_mcp.json"),
        )
        .unwrap();
        let adapter = WindsurfAdapter::with_path(path);

        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 3);
        let mut legacy = entries.into_iter().find(|e| e.name == "ws-legacy").unwrap();
        assert_eq!(
            legacy.url.as_deref(),
            Some("https://legacy.example.com/mcp")
        );
        assert!(!legacy.extras.contains_key("url"));

        // Edit in-place (same transport) -> preserves existing "url"
        legacy.url = Some("https://legacy.example.com/mcp/v2".into());
        adapter.upsert_entry(&legacy).unwrap();
        let after_edit: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            after_edit["mcpServers"]["ws-legacy"]["url"],
            "https://legacy.example.com/mcp/v2"
        );
        assert!(
            after_edit["mcpServers"]["ws-legacy"]
                .get("serverUrl")
                .is_none()
        );

        // Change transport -> switches to primary key "serverUrl"
        legacy.transport = Transport::Sse;
        adapter.upsert_entry(&legacy).unwrap();
        let after_switch: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            after_switch["mcpServers"]["ws-legacy"]["serverUrl"],
            "https://legacy.example.com/mcp/v2"
        );
        assert!(after_switch["mcpServers"]["ws-legacy"].get("url").is_none());
    }

    #[test]
    fn windsurf_upsert_creates_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        let adapter = WindsurfAdapter::with_path(path.clone());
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
}
