use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema};
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const SCHEMA: JsonServerSchema = JsonServerSchema::standard();

pub struct QoderAdapter {
    path_override: Option<PathBuf>,
}

impl QoderAdapter {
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
        let env_dir = std::env::var_os("QODER_CONFIG_DIR");
        let home = dirs::home_dir();
        resolve_qoder_path(env_dir.as_deref(), home.as_deref())
    }
}

fn resolve_qoder_path(env_dir: Option<&OsStr>, home: Option<&Path>) -> AppResult<PathBuf> {
    if let Some(dir) = crate::adapters::non_empty_env_dir(env_dir) {
        return Ok(PathBuf::from(dir).join("settings.json"));
    }
    let home = home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
    Ok(home.join(".qoder").join("settings.json"))
}

impl Default for QoderAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for QoderAdapter {
    fn id(&self) -> &'static str {
        "qoder"
    }

    fn display_name(&self) -> &'static str {
        "Qoder"
    }

    fn format_id(&self) -> &'static str {
        "qoder-settings-json"
    }

    fn brand_key(&self) -> &'static str {
        "qoder"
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
    fn qoder_honors_qoder_config_dir_and_falls_back_to_home() {
        let custom = resolve_qoder_path(
            Some(OsStr::new("/custom/qoder")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(custom, PathBuf::from("/custom/qoder").join("settings.json"));

        let fallback =
            resolve_qoder_path(Some(OsStr::new("   ")), Some(Path::new("/home/u"))).unwrap();
        assert_eq!(
            fallback,
            PathBuf::from("/home/u")
                .join(".qoder")
                .join("settings.json")
        );

        let default_path = resolve_qoder_path(None, Some(Path::new("/home/u"))).unwrap();
        assert_eq!(
            default_path,
            PathBuf::from("/home/u")
                .join(".qoder")
                .join("settings.json")
        );
    }

    #[test]
    fn qoder_detect_false_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let adapter = QoderAdapter::with_path(path);
        assert!(!adapter.detect().unwrap());
    }

    #[test]
    fn qoder_list_reads_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/qoder_settings.json"),
        )
        .unwrap();
        let adapter = QoderAdapter::with_path(path);
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "fs");
    }

    #[test]
    fn qoder_upsert_preserves_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/qoder_settings.json"),
        )
        .unwrap();
        let adapter = QoderAdapter::with_path(path);

        let new_entry = McpEntry {
            name: "memory".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            headers: None,
            env: None,
            extras: serde_json::Map::new(),
        };
        adapter.upsert_entry(&new_entry).unwrap();

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert_eq!(root.get("model").and_then(|v| v.as_str()), Some("keep-me"));
        assert_eq!(adapter.list_entries().unwrap().len(), 2);
    }

    #[test]
    fn qoder_upsert_creates_default_skeleton_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let adapter = QoderAdapter::with_path(path.clone());

        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: serde_json::Map::new(),
        };
        adapter.upsert_entry(&entry).unwrap();
        assert!(path.is_file());

        let root: Value = serde_json::from_str(&adapter.read_raw().unwrap()).unwrap();
        assert!(root.get("mcpServers").is_some());
    }

    #[cfg(windows)]
    #[test]
    fn qoder_upsert_and_replace_all_keep_model_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = include_str!("../../tests/fixtures/qoder_settings.json");
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = QoderAdapter::with_path(path.clone());
        let entry = McpEntry {
            name: "fresh".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: serde_json::Map::new(),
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
        assert!(original.contains("keep-me"));
    }
}
