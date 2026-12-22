use std::path::PathBuf;

use crate::adapters::AgentAdapter;
use crate::adapters::json_mcp_servers::{self, JsonServerSchema};
use crate::domain::{McpEntry, Transport};
use crate::error::AppResult;
use crate::template_store;

const SCHEMA: JsonServerSchema = JsonServerSchema::standard();

pub struct TemplateAdapter {
    data_root: PathBuf,
    template_id: String,
}

impl TemplateAdapter {
    pub fn new(data_root: PathBuf, template_id: String) -> Self {
        Self {
            data_root,
            template_id,
        }
    }

    fn mcp_path(&self) -> AppResult<PathBuf> {
        template_store::template_mcp_path(&self.data_root, &self.template_id)
    }

    fn log_agent(&self) -> String {
        format!("template:{}", self.template_id)
    }
}

impl AgentAdapter for TemplateAdapter {
    fn id(&self) -> &'static str {
        "template"
    }

    fn display_name(&self) -> &'static str {
        "Template"
    }

    fn format_id(&self) -> &'static str {
        "template-mcp-json"
    }

    fn brand_key(&self) -> &'static str {
        "template"
    }

    fn is_shared_config(&self) -> bool {
        false
    }

    fn supported_transports(&self) -> &'static [Transport] {
        SCHEMA.allowed_transports
    }

    fn config_path(&self) -> AppResult<PathBuf> {
        self.mcp_path()
    }

    fn detect(&self) -> AppResult<bool> {
        Ok(self.mcp_path()?.is_file())
    }

    fn read_raw(&self) -> AppResult<String> {
        let path = self.mcp_path()?;
        crate::adapters::read_config_text(&self.log_agent(), &path)
    }

    fn write_raw(&self, raw: &str) -> AppResult<()> {
        let path = self.mcp_path()?;
        crate::adapters::write_config_json(&self.log_agent(), &path, raw)
    }

    fn list_entries(&self) -> AppResult<Vec<McpEntry>> {
        json_mcp_servers::parse_servers_with(&self.read_raw()?, &SCHEMA)
    }

    fn upsert_entry(&self, entry: &McpEntry) -> AppResult<()> {
        let path = self.mcp_path()?;
        let raw =
            crate::adapters::read_or_skeleton(&self.log_agent(), &path, self.read_raw(), || {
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
        let path = self.mcp_path()?;
        let raw =
            crate::adapters::read_or_skeleton(&self.log_agent(), &path, self.read_raw(), || {
                SCHEMA.skeleton()
            })?;
        let updated = json_mcp_servers::replace_all_with(&raw, entries, &SCHEMA)?;
        self.write_raw(&updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template_store;

    #[test]
    fn template_list_upsert_remove_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let meta = template_store::create_template(root.path(), "T1").unwrap();
        let adapter = TemplateAdapter::new(root.path().to_path_buf(), meta.id.clone());

        assert_eq!(adapter.format_id(), "template-mcp-json");
        assert_eq!(
            adapter.mcp_path().unwrap(),
            template_store::template_mcp_path(root.path(), &meta.id).unwrap()
        );
        assert_eq!(adapter.list_entries().unwrap(), vec![]);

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
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "memory");

        adapter.remove_entry("memory").unwrap();
        assert_eq!(adapter.list_entries().unwrap(), vec![]);
    }

    #[test]
    fn template_upsert_creates_skeleton_when_mcp_file_is_missing() {
        let root = tempfile::tempdir().unwrap();
        let meta = template_store::create_template(root.path(), "T1").unwrap();
        let path = template_store::template_mcp_path(root.path(), &meta.id).unwrap();
        std::fs::remove_file(&path).unwrap();
        let adapter = TemplateAdapter::new(root.path().to_path_buf(), meta.id);
        adapter
            .upsert_entry(&McpEntry {
                name: "first".into(),
                transport: Transport::Stdio,
                command: Some("npx".into()),
                args: None,
                url: None,
                headers: None,
                env: None,
                extras: Default::default(),
            })
            .unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("mcpServers"));
        assert!(raw.contains("first"));
    }

    #[cfg(windows)]
    #[test]
    fn template_upsert_and_replace_all_keep_sibling_keys_when_read_fails() {
        let root = tempfile::tempdir().unwrap();
        let meta = template_store::create_template(root.path(), "T1").unwrap();
        let path = template_store::template_mcp_path(root.path(), &meta.id).unwrap();
        let original = r#"{"note":"keep","mcpServers":{"memory":{"command":"old"}}}"#;
        std::fs::write(&path, original).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = TemplateAdapter::new(root.path().to_path_buf(), meta.id);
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
            .expect_err("unreadable template must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[entry])
            .expect_err("unreadable template must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}
