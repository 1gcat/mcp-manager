use std::path::Path;

use crate::adapters;
use crate::adapters::AgentAdapter;
use crate::adapters::template_format::TemplateAdapter;
use crate::domain::{DocKind, DocRef};
use crate::error::AppResult;
use crate::template_store;

pub fn scan_all(data_root: &Path) -> AppResult<Vec<DocRef>> {
    let mut docs = Vec::new();

    for adapter in adapters::all_agent_adapters() {
        let path = adapter.config_path()?;
        let present = path.is_file();
        let entry_count = if present {
            read_entry_count(adapter.as_ref(), &path)
        } else {
            None
        };
        docs.push(DocRef {
            kind: DocKind::Agent,
            id: adapter.id().to_string(),
            display_name: adapter.display_name().to_string(),
            path: path.display().to_string(),
            format_id: adapter.format_id().to_string(),
            present,
            entry_count,
            shared_file: adapter.is_shared_config(),
        });
    }

    for meta in template_store::list_templates(data_root)? {
        let adapter = TemplateAdapter::new(data_root.to_path_buf(), meta.id.clone());
        let path = template_store::template_mcp_path(data_root, &meta.id)?;
        let present = path.is_file();
        let entry_count = if present {
            read_entry_count(&adapter, &path)
        } else {
            None
        };
        docs.push(DocRef {
            kind: DocKind::Template,
            id: meta.id,
            display_name: meta.display_name,
            path: path.display().to_string(),
            format_id: adapter.format_id().to_string(),
            present,
            entry_count,
            shared_file: false,
        });
    }

    Ok(docs)
}

fn read_entry_count(adapter: &dyn AgentAdapter, path: &Path) -> Option<usize> {
    match adapter.list_entries() {
        Ok(entries) => Some(entries.len()),
        Err(err) => {
            tracing::error!(
                doc_id = adapter.id(),
                path = %path.display(),
                error = %err,
                "failed to count MCP entries during scan"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::codex::CodexAdapter;
    use crate::domain::{McpEntry, Transport};

    #[test]
    fn scan_all_returns_all_thirteen_agents_with_antigravity_first() {
        let data_root = tempfile::tempdir().unwrap();
        let docs = scan_all(data_root.path()).unwrap();
        let ids: Vec<_> = docs
            .iter()
            .filter(|d| d.kind == DocKind::Agent)
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(ids.len(), 13);
        assert_eq!(ids[0], "antigravity");
        assert_eq!(
            ids,
            vec![
                "antigravity",
                "cursor",
                "claude-code",
                "claude-desktop",
                "codex",
                "vscode",
                "windsurf",
                "gemini-cli",
                "zcode",
                "qoder",
                "deepseek-global",
                "deepseek-web",
                "deepseek-desktop",
            ]
        );
        let codex = docs.iter().find(|d| d.id == "codex").unwrap();
        assert_eq!(codex.format_id, "codex-config-toml");
        assert!(codex.shared_file);
    }

    #[test]
    fn scan_all_populates_template_counts_and_handles_missing_or_corrupt_files() {
        let data_root = tempfile::tempdir().unwrap();

        let empty = template_store::create_template(data_root.path(), "Empty").unwrap();
        let two = template_store::create_template(data_root.path(), "Two").unwrap();
        let corrupt = template_store::create_template(data_root.path(), "Corrupt").unwrap();
        let missing = template_store::create_template(data_root.path(), "Missing").unwrap();

        let two_adapter = TemplateAdapter::new(data_root.path().to_path_buf(), two.id.clone());
        for name in ["alpha", "beta"] {
            two_adapter
                .upsert_entry(&McpEntry {
                    name: name.into(),
                    transport: Transport::Stdio,
                    command: Some("npx".into()),
                    args: None,
                    url: None,
                    headers: None,
                    env: None,
                    extras: Default::default(),
                })
                .unwrap();
        }
        std::fs::write(
            template_store::template_mcp_path(data_root.path(), &corrupt.id).unwrap(),
            "{not valid json",
        )
        .unwrap();
        std::fs::remove_file(
            template_store::template_mcp_path(data_root.path(), &missing.id).unwrap(),
        )
        .unwrap();

        let docs = scan_all(data_root.path()).unwrap();
        let find = |id: &str| {
            docs.iter()
                .find(|d| d.kind == DocKind::Template && d.id == id)
                .unwrap()
        };

        let empty_doc = find(&empty.id);
        assert!(empty_doc.present);
        assert_eq!(empty_doc.entry_count, Some(0));
        assert!(!empty_doc.shared_file);

        let two_doc = find(&two.id);
        assert!(two_doc.present);
        assert_eq!(two_doc.entry_count, Some(2));

        let corrupt_doc = find(&corrupt.id);
        assert!(corrupt_doc.present);
        assert_eq!(corrupt_doc.entry_count, None);

        let missing_doc = find(&missing.id);
        assert!(!missing_doc.present);
        assert_eq!(missing_doc.entry_count, None);
    }

    #[test]
    fn read_entry_count_handles_valid_and_corrupt_codex_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, include_str!("../tests/fixtures/codex_config.toml")).unwrap();
        let adapter = CodexAdapter::with_path(path.clone());
        assert_eq!(read_entry_count(&adapter, &path), Some(1));

        std::fs::write(&path, "[mcp_servers.\n").unwrap();
        assert_eq!(read_entry_count(&adapter, &path), None);
    }
}
