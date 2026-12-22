use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["mcpServers"],
    url_mode: UrlKeyMode::SplitHttpUrlAndSseUrl,
    allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
};

pub struct GeminiCliAdapter {
    path_override: Option<PathBuf>,
}

impl GeminiCliAdapter {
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
        resolve_gemini_cli_path(home.as_deref())
    }
}

fn resolve_gemini_cli_path(home: Option<&Path>) -> AppResult<PathBuf> {
    let home = home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
    Ok(home.join(".gemini").join("settings.json"))
}

impl Default for GeminiCliAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for GeminiCliAdapter {
    fn id(&self) -> &'static str {
        "gemini-cli"
    }

    fn display_name(&self) -> &'static str {
        "Gemini CLI"
    }

    fn format_id(&self) -> &'static str {
        "gemini-cli-settings-json"
    }

    fn brand_key(&self) -> &'static str {
        "gemini"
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
    use serde_json::Value;

    use super::*;

    #[test]
    fn gemini_cli_metadata_and_default_path() {
        let adapter = GeminiCliAdapter::new();
        assert_eq!(adapter.id(), "gemini-cli");
        assert_eq!(adapter.display_name(), "Gemini CLI");
        assert_eq!(adapter.format_id(), "gemini-cli-settings-json");
        assert_eq!(adapter.brand_key(), "gemini");
        assert!(adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Sse, Transport::Http]
        );
        assert_eq!(
            resolve_gemini_cli_path(Some(Path::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u")
                .join(".gemini")
                .join("settings.json")
        );
        assert!(resolve_gemini_cli_path(None).is_err());
    }

    #[test]
    fn gemini_cli_maps_http_to_http_url_and_sse_to_url_clearing_opposite_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/gemini_settings.json"),
        )
        .unwrap();
        let adapter = GeminiCliAdapter::with_path(path);

        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 3);
        let mut http_srv = entries
            .iter()
            .find(|e| e.name == "http-srv")
            .unwrap()
            .clone();
        let mut sse_srv = entries
            .iter()
            .find(|e| e.name == "sse-srv")
            .unwrap()
            .clone();
        assert_eq!(http_srv.transport, Transport::Http);
        assert_eq!(
            http_srv.url.as_deref(),
            Some("https://gemini.example.com/http")
        );
        assert_eq!(sse_srv.transport, Transport::Sse);
        assert_eq!(
            sse_srv.url.as_deref(),
            Some("https://gemini.example.com/sse")
        );

        // Switch Http -> Sse removes httpUrl and writes url
        http_srv.transport = Transport::Sse;
        adapter.upsert_entry(&http_srv).unwrap();
        // Switch Sse -> Http removes url and writes httpUrl
        sse_srv.transport = Transport::Http;
        adapter.upsert_entry(&sse_srv).unwrap();

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root["theme"], "Default");
        assert_eq!(root["model"], "gemini-2.5-pro");
        assert_eq!(
            root["mcpServers"]["http-srv"]["url"],
            "https://gemini.example.com/http"
        );
        assert!(root["mcpServers"]["http-srv"].get("httpUrl").is_none());
        assert_eq!(
            root["mcpServers"]["sse-srv"]["httpUrl"],
            "https://gemini.example.com/sse"
        );
        assert!(root["mcpServers"]["sse-srv"].get("url").is_none());

        adapter.replace_all_entries(&[sse_srv]).unwrap();
        let replaced: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(replaced["theme"], "Default");
        assert_eq!(replaced["model"], "gemini-2.5-pro");
        assert!(replaced["mcpServers"].get("local").is_none());
        assert_eq!(
            replaced["mcpServers"]["sse-srv"]["httpUrl"],
            "https://gemini.example.com/sse"
        );
    }

    #[test]
    fn gemini_cli_upsert_creates_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let adapter = GeminiCliAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());
        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://gemini.example.com/mcp".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["first"]["httpUrl"],
            "https://gemini.example.com/mcp"
        );
    }

    #[cfg(windows)]
    #[test]
    fn gemini_cli_upsert_and_replace_all_keep_settings_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = include_str!("../../tests/fixtures/gemini_settings.json");
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = GeminiCliAdapter::with_path(path.clone());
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
            .expect_err("unreadable settings must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[entry])
            .expect_err("unreadable settings must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn gemini_cli_strips_stale_type_and_prefers_http_url_and_url_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"s":{"httpUrl":"https://gemini.example.com/mcp","type":"sse","transport":"sse"}}}"#,
        )
        .unwrap();
        let adapter = GeminiCliAdapter::with_path(path);

        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].transport, Transport::Http);

        let mut updated_entry = entries[0].clone();
        updated_entry
            .extras
            .insert("type".into(), Value::String("sse".into()));
        updated_entry
            .extras
            .insert("transport".into(), Value::String("sse".into()));
        adapter.upsert_entry(&updated_entry).unwrap();

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["s"]["httpUrl"],
            "https://gemini.example.com/mcp"
        );
        assert!(root["mcpServers"]["s"].get("type").is_none());
        assert!(root["mcpServers"]["s"].get("transport").is_none());
        assert_eq!(
            adapter.list_entries().unwrap()[0].transport,
            Transport::Http
        );
    }
}
