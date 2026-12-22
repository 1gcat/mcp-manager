use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::{error, info};

use crate::adapters::template_format::TemplateAdapter;
use crate::adapters::{self, AgentAdapter};
use crate::domain::{DocKind, DocRef, McpEntry, Transport};
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SyncPlanStatus {
    Added,
    Overwritten,
    Unchanged,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncPreviewItem {
    pub name: String,
    pub status: SyncPlanStatus,
    pub reason: Option<String>,
    pub diffs: Vec<FieldChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncPreview {
    pub target_will_create_file: bool,
    pub items: Vec<SyncPreviewItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncRequest {
    pub source: DocRef,
    pub target: DocRef,
    pub names: Vec<String>,
    pub confirm_overwrite: bool,
    pub confirm_create_target: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncItemResult {
    pub name: String,
    pub status: String,
    pub message: Option<String>,
}

pub fn resolve_doc(data_root: &Path, doc: &DocRef) -> AppResult<Box<dyn AgentAdapter>> {
    match doc.kind {
        DocKind::Agent => adapters::resolve_agent_by_id(&doc.id, Some(PathBuf::from(&doc.path))),
        DocKind::Template => Ok(Box::new(TemplateAdapter::new(
            data_root.to_path_buf(),
            doc.id.clone(),
        ))),
    }
}

fn same_document(a: &DocRef, b: &DocRef) -> bool {
    a.kind == b.kind && a.id == b.id
}

fn validate_distinct_endpoints(source: &DocRef, target: &DocRef) -> AppResult<()> {
    if same_document(source, target) {
        return Err(AppError::Message(
            "source and target must be different documents".into(),
        ));
    }
    Ok(())
}

fn read_target_entries(target: &dyn AgentAdapter) -> AppResult<(bool, BTreeMap<String, McpEntry>)> {
    match target.list_entries() {
        Ok(entries) => Ok((
            false,
            entries.into_iter().map(|e| (e.name.clone(), e)).collect(),
        )),
        Err(err) if err.is_not_found() => Ok((true, BTreeMap::new())),
        Err(err) => Err(err),
    }
}

fn transport_label(transport: Transport) -> &'static str {
    match transport {
        Transport::Stdio => "stdio",
        Transport::Sse => "sse",
        Transport::Http => "http",
        Transport::Other => "other",
    }
}

fn normalize_for_target(
    entry: &McpEntry,
    source_fmt: &str,
    target_fmt: &str,
    target: &dyn AgentAdapter,
) -> Result<McpEntry, String> {
    if entry.name.trim().is_empty() {
        return Err("unsafe mapping: server name must not be empty".into());
    }
    if !target.supported_transports().contains(&entry.transport) {
        return Err(format!(
            "unsafe mapping: {} transport is not supported by {}",
            transport_label(entry.transport),
            target.display_name()
        ));
    }
    match entry.transport {
        Transport::Stdio => {
            if entry
                .command
                .as_deref()
                .is_none_or(|cmd| cmd.trim().is_empty())
            {
                return Err("unsafe mapping: stdio entry requires command".into());
            }
        }
        Transport::Http | Transport::Sse => {
            if entry.url.as_deref().is_none_or(|url| url.trim().is_empty()) {
                return Err(format!(
                    "unsafe mapping: {} entry requires url",
                    transport_label(entry.transport)
                ));
            }
        }
        Transport::Other => {
            return Err(format!(
                "unsafe mapping: transport cannot be represented by {}",
                target.display_name()
            ));
        }
    }

    let mut normalized = entry.clone();
    if source_fmt != target_fmt {
        if entry.extras.contains_key("jsEnv") || entry.extras.contains_key("jsHeaders") {
            return Err(
                "unsafe mapping: dynamic !!js cannot be mapped outside DeepSeek Harness".into(),
            );
        }
        normalized.extras.clear();
    }
    Ok(normalized)
}

fn format_opt_vec(values: Option<&[String]>) -> Option<String> {
    values.map(|v| serde_json::to_string(v).unwrap_or_default())
}

fn format_opt_map(map: Option<&BTreeMap<String, String>>) -> Option<String> {
    map.filter(|m| !m.is_empty())
        .map(|m| serde_json::to_string(m).unwrap_or_default())
}

fn format_extras(extras: &Map<String, Value>) -> Option<String> {
    (!extras.is_empty()).then(|| Value::Object(extras.clone()).to_string())
}

fn push_diff(
    diffs: &mut Vec<FieldChange>,
    field: &str,
    before: Option<String>,
    after: Option<String>,
) {
    if before != after {
        diffs.push(FieldChange {
            field: field.to_string(),
            before,
            after,
        });
    }
}

fn diff_entries(before: &McpEntry, after: &McpEntry, same_format: bool) -> Vec<FieldChange> {
    let mut diffs = Vec::new();
    push_diff(
        &mut diffs,
        "transport",
        Some(transport_label(before.transport).to_string()),
        Some(transport_label(after.transport).to_string()),
    );
    push_diff(
        &mut diffs,
        "command",
        before.command.clone(),
        after.command.clone(),
    );
    push_diff(
        &mut diffs,
        "args",
        format_opt_vec(before.args.as_deref()),
        format_opt_vec(after.args.as_deref()),
    );
    push_diff(&mut diffs, "url", before.url.clone(), after.url.clone());
    push_diff(
        &mut diffs,
        "headers",
        format_opt_map(before.headers.as_ref()),
        format_opt_map(after.headers.as_ref()),
    );
    push_diff(
        &mut diffs,
        "env",
        format_opt_map(before.env.as_ref()),
        format_opt_map(after.env.as_ref()),
    );
    if same_format {
        push_diff(
            &mut diffs,
            "extras",
            format_extras(&before.extras),
            format_extras(&after.extras),
        );
    }
    diffs
}

fn plan_preview_item(
    entry: &McpEntry,
    target_entries: &BTreeMap<String, McpEntry>,
    source_fmt: &str,
    target_fmt: &str,
    target: &dyn AgentAdapter,
) -> SyncPreviewItem {
    let normalized = match normalize_for_target(entry, source_fmt, target_fmt, target) {
        Ok(normalized) => normalized,
        Err(reason) => {
            return SyncPreviewItem {
                name: entry.name.clone(),
                status: SyncPlanStatus::Skipped,
                reason: Some(reason),
                diffs: Vec::new(),
            };
        }
    };

    let same_format = source_fmt == target_fmt;
    match target_entries.get(&normalized.name) {
        None => SyncPreviewItem {
            name: normalized.name,
            status: SyncPlanStatus::Added,
            reason: None,
            diffs: Vec::new(),
        },
        Some(existing) => {
            let diffs = diff_entries(existing, &normalized, same_format);
            if diffs.is_empty() {
                SyncPreviewItem {
                    name: normalized.name,
                    status: SyncPlanStatus::Unchanged,
                    reason: None,
                    diffs: Vec::new(),
                }
            } else {
                SyncPreviewItem {
                    name: normalized.name,
                    status: SyncPlanStatus::Overwritten,
                    reason: None,
                    diffs,
                }
            }
        }
    }
}

fn is_unmappable(err: &AppError) -> bool {
    err.to_string().contains("unsafe mapping")
}

fn log_sync_outcome(name: &str, path: &Path, status: &str, detail: Option<&str>) {
    let path = path.display();
    match status {
        "failed" | "skipped" => {
            error!(
                name = %name,
                path = %path,
                status = %status,
                detail = detail.unwrap_or(""),
                "sync item"
            );
        }
        _ => {
            info!(
                name = %name,
                path = %path,
                status = %status,
                detail = detail.unwrap_or(""),
                "sync item"
            );
        }
    }
}

pub fn preview_sync(data_root: &Path, source: &DocRef, target: &DocRef) -> AppResult<SyncPreview> {
    validate_distinct_endpoints(source, target)?;
    let source_adapter = resolve_doc(data_root, source)?;
    let target_adapter = resolve_doc(data_root, target)?;
    let source_entries = source_adapter.list_entries()?;
    let (target_will_create_file, target_entries) = read_target_entries(target_adapter.as_ref())?;
    let source_fmt = source_adapter.format_id();
    let target_fmt = target_adapter.format_id();

    let items = source_entries
        .iter()
        .map(|entry| {
            plan_preview_item(
                entry,
                &target_entries,
                source_fmt,
                target_fmt,
                target_adapter.as_ref(),
            )
        })
        .collect();

    Ok(SyncPreview {
        target_will_create_file,
        items,
    })
}

enum PlannedApplyAction {
    MissingInSource,
    Skipped(String),
    Unchanged,
    Write {
        status: &'static str,
        entry: McpEntry,
    },
}

fn plan_apply_item(
    name: &str,
    source_entries: &BTreeMap<String, McpEntry>,
    target_entries: &BTreeMap<String, McpEntry>,
    source_fmt: &str,
    target_fmt: &str,
    target: &dyn AgentAdapter,
) -> PlannedApplyAction {
    let Some(entry) = source_entries.get(name) else {
        return PlannedApplyAction::MissingInSource;
    };
    let normalized = match normalize_for_target(entry, source_fmt, target_fmt, target) {
        Ok(normalized) => normalized,
        Err(reason) => return PlannedApplyAction::Skipped(reason),
    };
    let same_format = source_fmt == target_fmt;
    match target_entries.get(&normalized.name) {
        None => PlannedApplyAction::Write {
            status: "added",
            entry: normalized,
        },
        Some(existing) if diff_entries(existing, &normalized, same_format).is_empty() => {
            PlannedApplyAction::Unchanged
        }
        Some(_) => PlannedApplyAction::Write {
            status: "overwritten",
            entry: normalized,
        },
    }
}

pub fn apply_sync(data_root: &Path, req: SyncRequest) -> AppResult<Vec<SyncItemResult>> {
    validate_distinct_endpoints(&req.source, &req.target)?;
    let source_adapter = resolve_doc(data_root, &req.source)?;
    let target_adapter = resolve_doc(data_root, &req.target)?;
    let target_path = target_adapter.config_path()?;
    let source_fmt = source_adapter.format_id();
    let target_fmt = target_adapter.format_id();
    let same_format = source_fmt == target_fmt;

    let source_entries: BTreeMap<String, McpEntry> = source_adapter
        .list_entries()?
        .into_iter()
        .map(|e| (e.name.clone(), e))
        .collect();
    let (target_will_create_file, mut target_entries) =
        read_target_entries(target_adapter.as_ref())?;

    let planned: Vec<(&String, PlannedApplyAction)> = req
        .names
        .iter()
        .map(|name| {
            let action = plan_apply_item(
                name,
                &source_entries,
                &target_entries,
                source_fmt,
                target_fmt,
                target_adapter.as_ref(),
            );
            (name, action)
        })
        .collect();

    if !req.confirm_overwrite {
        let would_overwrite = planned.iter().any(|(_, action)| {
            matches!(
                action,
                PlannedApplyAction::Write {
                    status: "overwritten",
                    ..
                }
            )
        });
        if would_overwrite {
            return Err(AppError::Message(
                "overwrite confirmation required for one or more entries".into(),
            ));
        }
    }

    if target_will_create_file && !req.confirm_create_target {
        let would_write = planned
            .iter()
            .any(|(_, action)| matches!(action, PlannedApplyAction::Write { .. }));
        if would_write {
            return Err(AppError::Message(
                "create target confirmation required before creating target config file".into(),
            ));
        }
    }

    let mut out = Vec::with_capacity(planned.len());
    for (name, action) in planned {
        let (planned_status, normalized) = match action {
            PlannedApplyAction::MissingInSource => {
                let item = SyncItemResult {
                    name: name.clone(),
                    status: "failed".into(),
                    message: Some(format!("entry `{name}` not found in source")),
                };
                log_sync_outcome(
                    &item.name,
                    &target_path,
                    &item.status,
                    item.message.as_deref(),
                );
                out.push(item);
                continue;
            }
            PlannedApplyAction::Skipped(reason) => {
                let item = SyncItemResult {
                    name: name.clone(),
                    status: "skipped".into(),
                    message: Some(reason),
                };
                log_sync_outcome(
                    &item.name,
                    &target_path,
                    &item.status,
                    item.message.as_deref(),
                );
                out.push(item);
                continue;
            }
            PlannedApplyAction::Unchanged => {
                let item = SyncItemResult {
                    name: name.clone(),
                    status: "unchanged".into(),
                    message: None,
                };
                log_sync_outcome(&item.name, &target_path, &item.status, None);
                out.push(item);
                continue;
            }
            PlannedApplyAction::Write { status, entry } => match target_entries.get(&entry.name) {
                Some(existing) if diff_entries(existing, &entry, same_format).is_empty() => {
                    let item = SyncItemResult {
                        name: name.clone(),
                        status: "unchanged".into(),
                        message: None,
                    };
                    log_sync_outcome(&item.name, &target_path, &item.status, None);
                    out.push(item);
                    continue;
                }
                Some(_) => ("overwritten", entry),
                None => (status, entry),
            },
        };

        let item = match target_adapter.upsert_entry(&normalized) {
            Ok(()) => {
                target_entries.insert(normalized.name.clone(), normalized);
                SyncItemResult {
                    name: name.clone(),
                    status: planned_status.into(),
                    message: None,
                }
            }
            Err(err) => {
                let status = if is_unmappable(&err) {
                    "skipped"
                } else {
                    "failed"
                };
                SyncItemResult {
                    name: name.clone(),
                    status: status.into(),
                    message: Some(err.to_string()),
                }
            }
        };
        log_sync_outcome(
            &item.name,
            &target_path,
            &item.status,
            item.message.as_deref(),
        );
        out.push(item);
    }

    Ok(out)
}

pub fn apply_sync_to_many(
    data_root: &Path,
    source: &DocRef,
    targets: &[DocRef],
    entry_name: &str,
    confirm_overwrite: bool,
    confirm_create_target: bool,
) -> Vec<(DocRef, AppResult<Vec<SyncItemResult>>)> {
    targets
        .iter()
        .map(|target| {
            let req = SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec![entry_name.to_string()],
                confirm_overwrite,
                confirm_create_target,
            };
            (target.clone(), apply_sync(data_root, req))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{Map, Value, json};

    use super::*;
    use crate::adapters::codex::CodexAdapter;
    use crate::adapters::cursor::CursorAdapter;
    use crate::domain::{DocKind, Transport};
    use crate::template_store;

    fn agent_doc(id: &str, display_name: &str, path: PathBuf, format_id: &str) -> DocRef {
        let present = path.is_file();
        DocRef {
            kind: DocKind::Agent,
            id: id.into(),
            display_name: display_name.into(),
            path: path.display().to_string(),
            format_id: format_id.into(),
            present,
            entry_count: None,
            shared_file: matches!(
                id,
                "codex" | "deepseek-global" | "deepseek-web" | "deepseek-desktop"
            ),
        }
    }

    fn template_doc(meta: &template_store::TemplateMeta, data_root: &Path) -> DocRef {
        let path = template_store::template_mcp_path(data_root, &meta.id).unwrap();
        DocRef {
            kind: DocKind::Template,
            id: meta.id.clone(),
            display_name: meta.display_name.clone(),
            path: path.display().to_string(),
            format_id: "template-mcp-json".into(),
            present: path.is_file(),
            entry_count: None,
            shared_file: false,
        }
    }

    #[test]
    fn cross_format_sync_strips_foreign_extras_for_codex_and_detects_field_diffs() {
        let data_root = tempfile::tempdir().unwrap();
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();

        let cursor_path = src_dir.path().join("mcp.json");
        let codex_path = dst_dir.path().join("config.toml");

        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"fs":{"command":"npx","autoApprove":true}}}"#,
        )
        .unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path.clone(), "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert!(preview.target_will_create_file);
        assert_eq!(preview.items.len(), 1);
        assert_eq!(preview.items[0].name, "fs");
        assert_eq!(preview.items[0].status, SyncPlanStatus::Added);
        assert!(preview.items[0].diffs.is_empty());

        let results = apply_sync(
            data_root.path(),
            SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec!["fs".into()],
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "fs");
        assert_eq!(results[0].status, "added");

        let raw_toml = std::fs::read_to_string(&codex_path).unwrap();
        assert!(!raw_toml.contains("autoApprove"), "{raw_toml}");
        assert!(raw_toml.contains("command = \"npx\""), "{raw_toml}");

        // Re-running preview shows Unchanged (canonical equality ignores source extras).
        let after_preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert!(!after_preview.target_will_create_file);
        assert_eq!(after_preview.items[0].status, SyncPlanStatus::Unchanged);
        assert!(after_preview.items[0].diffs.is_empty());

        // Add Codex-specific extra to target; cross-format preview remains Unchanged.
        let with_extra = format!("{raw_toml}\nstartup_timeout_sec = 20\n");
        std::fs::write(&codex_path, with_extra).unwrap();
        let with_extra_preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert_eq!(
            with_extra_preview.items[0].status,
            SyncPlanStatus::Unchanged
        );

        // Mutate canonical fields and source extras; only canonical fields appear in diffs.
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"fs":{"command":"node","args":["index.js"],"env":{"A":"1"},"autoApprove":false}}}"#,
        )
        .unwrap();
        let diff_preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert_eq!(diff_preview.items[0].status, SyncPlanStatus::Overwritten);
        let diff_fields: Vec<_> = diff_preview.items[0]
            .diffs
            .iter()
            .map(|d| d.field.as_str())
            .collect();
        assert_eq!(diff_fields, vec!["command", "args", "env"]);
        assert_eq!(
            diff_preview.items[0].diffs[0],
            FieldChange {
                field: "command".into(),
                before: Some("npx".into()),
                after: Some("node".into()),
            }
        );

        let overwrite_results = apply_sync(
            data_root.path(),
            SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec!["fs".into()],
                confirm_overwrite: true,
                confirm_create_target: false,
            },
        )
        .unwrap();
        assert_eq!(overwrite_results[0].status, "overwritten");

        let updated_toml = std::fs::read_to_string(&codex_path).unwrap();
        assert!(!updated_toml.contains("autoApprove"), "{updated_toml}");
        assert!(
            updated_toml.contains("command = \"node\""),
            "{updated_toml}"
        );
        let final_preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert_eq!(final_preview.items[0].status, SyncPlanStatus::Unchanged);
    }

    #[test]
    fn cross_format_sync_skips_deepseek_js_env_with_unsafe_mapping() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let web_path = dir.path().join("web.cordis.patch.yml");
        let desktop_path = dir.path().join("desktop.cordis.patch.yml");
        let cursor_path = dir.path().join("mcp.json");

        std::fs::write(
            &web_path,
            r#"- insert:
    - id: mcp-dyn
      name: "@deepseek-ai/dsh-mcp-client"
      config:
        serverName: dyn
        transport: stdio
        command: npx
        env:
          API_KEY: !!js process.env.API_KEY
    - id: mcp-plain
      name: "@deepseek-ai/dsh-mcp-client"
      config:
        serverName: plain
        transport: stdio
        command: uvx
"#,
        )
        .unwrap();
        std::fs::write(&cursor_path, r#"{"mcpServers":{}}"#).unwrap();

        let web = agent_doc(
            "deepseek-web",
            "DeepSeek Harness (Web)",
            web_path.clone(),
            "dsh-cordis-patch-yaml",
        );
        let desktop = agent_doc(
            "deepseek-desktop",
            "DeepSeek Harness (Desktop)",
            desktop_path.clone(),
            "dsh-cordis-patch-yaml",
        );
        let cursor = agent_doc("cursor", "Cursor", cursor_path.clone(), "cursor-mcp-json");

        let cross_preview = preview_sync(data_root.path(), &web, &cursor).unwrap();
        let dyn_item = cross_preview
            .items
            .iter()
            .find(|i| i.name == "dyn")
            .unwrap();
        assert_eq!(dyn_item.status, SyncPlanStatus::Skipped);
        let dyn_reason = dyn_item.reason.as_deref().unwrap_or("");
        assert!(dyn_reason.contains("unsafe mapping"), "{dyn_reason}");
        assert!(dyn_reason.contains("dynamic !!js"), "{dyn_reason}");
        let plain_item = cross_preview
            .items
            .iter()
            .find(|i| i.name == "plain")
            .unwrap();
        assert_eq!(plain_item.status, SyncPlanStatus::Added);

        let cross_results = apply_sync(
            data_root.path(),
            SyncRequest {
                source: web.clone(),
                target: cursor.clone(),
                names: vec!["dyn".into(), "plain".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap();
        assert_eq!(cross_results[0].name, "dyn");
        assert_eq!(cross_results[0].status, "skipped");
        let msg = cross_results[0].message.as_deref().unwrap_or("");
        assert!(msg.contains("unsafe mapping"), "{msg}");
        assert!(msg.contains("dynamic !!js"), "{msg}");
        assert_eq!(cross_results[1].name, "plain");
        assert_eq!(cross_results[1].status, "added");

        let cursor_entries = CursorAdapter::with_path(cursor_path)
            .list_entries()
            .unwrap();
        assert_eq!(cursor_entries.len(), 1);
        assert_eq!(cursor_entries[0].name, "plain");

        // Same-format DeepSeek Web -> DeepSeek Desktop preserves extras.jsEnv and succeeds.
        let same_preview = preview_sync(data_root.path(), &web, &desktop).unwrap();
        assert!(same_preview.target_will_create_file);
        let same_dyn = same_preview.items.iter().find(|i| i.name == "dyn").unwrap();
        assert_eq!(same_dyn.status, SyncPlanStatus::Added);

        let same_results = apply_sync(
            data_root.path(),
            SyncRequest {
                source: web.clone(),
                target: desktop.clone(),
                names: vec!["dyn".into()],
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(same_results[0].status, "added");

        let desktop_raw = std::fs::read_to_string(&desktop_path).unwrap();
        assert!(
            desktop_raw.contains("!!js process.env.API_KEY"),
            "{desktop_raw}"
        );
        let desktop_entries = resolve_doc(data_root.path(), &desktop)
            .unwrap()
            .list_entries()
            .unwrap();
        assert_eq!(
            desktop_entries[0].extras.get("jsEnv"),
            Some(&json!({ "API_KEY": "process.env.API_KEY" }))
        );

        // Changing jsEnv in DeepSeek Web shows an extras diff on same-format preview.
        let web_updated = std::fs::read_to_string(&web_path)
            .unwrap()
            .replace("process.env.API_KEY", "process.env.OTHER_KEY");
        std::fs::write(&web_path, web_updated).unwrap();
        let diff_preview = preview_sync(data_root.path(), &web, &desktop).unwrap();
        let diff_dyn = diff_preview.items.iter().find(|i| i.name == "dyn").unwrap();
        assert_eq!(diff_dyn.status, SyncPlanStatus::Overwritten);
        assert!(diff_dyn.diffs.iter().any(|d| d.field == "extras"));
    }

    #[test]
    fn normalize_for_target_rejects_js_headers_cross_format_and_preserves_same_format() {
        let mut extras = Map::new();
        extras.insert(
            "jsHeaders".into(),
            Value::Object(Map::from_iter([(
                "Authorization".into(),
                json!("`Bearer ${process.env.TOK}`"),
            )])),
        );
        let entry = McpEntry {
            name: "remote".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://example.com/mcp".into()),
            headers: None,
            env: None,
            extras,
        };
        let cursor = CursorAdapter::with_path(PathBuf::from("mcp.json"));
        let err = normalize_for_target(&entry, "dsh-cordis-patch-yaml", "cursor-mcp-json", &cursor)
            .unwrap_err();
        assert!(err.contains("unsafe mapping: dynamic !!js"), "{err}");

        let kept = normalize_for_target(
            &entry,
            "dsh-cordis-patch-yaml",
            "dsh-cordis-patch-yaml",
            &cursor,
        )
        .unwrap();
        assert!(kept.extras.contains_key("jsHeaders"));
    }

    #[test]
    fn sync_to_missing_agent_sets_will_create_and_requires_confirmation() {
        let data_root = tempfile::tempdir().unwrap();
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();

        let cursor_path = src_dir.path().join("mcp.json");
        let codex_path = dst_dir.path().join("nested").join("config.toml");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert!(preview.target_will_create_file);
        assert_eq!(preview.items[0].status, SyncPlanStatus::Added);

        let err = apply_sync(
            data_root.path(),
            SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec!["fs".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("create target"), "{err}");
        assert!(!codex_path.exists());

        let results = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["fs".into()],
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(results[0].status, "added");
        assert!(codex_path.is_file());
        let entries = CodexAdapter::with_path(codex_path).list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "fs");
    }

    #[test]
    fn sync_to_missing_target_does_not_require_confirmation_when_all_entries_skipped() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"sse_only":{"type":"sse","url":"https://example.com/sse"}}}"#,
        )
        .unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let results = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["sse_only".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap();
        assert_eq!(results[0].status, "skipped");
        assert!(!codex_path.exists());
    }

    #[test]
    fn sync_skips_unsupported_transport_and_missing_required_fields() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"sse_srv":{"type":"sse","url":"https://example.com/sse"}}}"#,
        )
        .unwrap();
        std::fs::write(&codex_path, "").unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert_eq!(preview.items[0].status, SyncPlanStatus::Skipped);
        assert!(
            preview.items[0]
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("unsafe mapping")
        );

        let results = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["sse_srv".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap();
        assert_eq!(results[0].status, "skipped");

        let codex = CodexAdapter::with_path(codex_path);
        let no_cmd = McpEntry {
            name: "bad-stdio".into(),
            transport: Transport::Stdio,
            command: Some("   ".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = normalize_for_target(&no_cmd, "cursor-mcp-json", "codex-config-toml", &codex)
            .unwrap_err();
        assert!(err.contains("unsafe mapping"), "{err}");

        let no_url = McpEntry {
            name: "bad-http".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = normalize_for_target(&no_url, "cursor-mcp-json", "codex-config-toml", &codex)
            .unwrap_err();
        assert!(err.contains("unsafe mapping"), "{err}");
    }

    #[test]
    fn sync_fails_immediately_on_corrupt_target() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&codex_path, "[mcp_servers.\n").unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc("codex", "OpenAI Codex", codex_path, "codex-config-toml");

        let err = preview_sync(data_root.path(), &source, &target).unwrap_err();
        assert!(matches!(err, AppError::Toml(_)), "{err:?}");
        let err2 = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["fs".into()],
                confirm_overwrite: true,
                confirm_create_target: true,
            },
        )
        .unwrap_err();
        assert!(matches!(err2, AppError::Toml(_)), "{err2:?}");
    }

    #[cfg(windows)]
    #[test]
    fn sync_fails_immediately_on_unreadable_target() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        let original = "[mcp_servers.existing]\ncommand = \"old\"\n";
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&codex_path, original).unwrap();

        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&codex_path);
        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let err = preview_sync(data_root.path(), &source, &target).unwrap_err();
        assert!(
            matches!(err, AppError::Io(_)) && !err.is_not_found(),
            "{err:?}"
        );
        let err2 = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["fs".into()],
                confirm_overwrite: true,
                confirm_create_target: true,
            },
        )
        .unwrap_err();
        assert!(
            matches!(err2, AppError::Io(_)) && !err2.is_not_found(),
            "{err2:?}"
        );

        drop(_guard);
        assert_eq!(std::fs::read_to_string(&codex_path).unwrap(), original);
    }

    #[test]
    fn apply_sync_requires_overwrite_confirmation_when_entry_exists() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&codex_path, "[mcp_servers.fs]\ncommand = \"old\"\n").unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let err = apply_sync(
            data_root.path(),
            SyncRequest {
                source,
                target,
                names: vec!["fs".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("overwrite confirmation"), "{err}");
        assert!(
            std::fs::read_to_string(&codex_path)
                .unwrap()
                .contains("command = \"old\"")
        );
    }

    #[test]
    fn apply_sync_to_many_syncs_multiple_targets_and_isolates_errors() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let meta = template_store::create_template(data_root.path(), "Dest").unwrap();

        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        let corrupt_path = dir.path().join("corrupt.json");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&corrupt_path, "{bad json").unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let tpl_target = template_doc(&meta, data_root.path());
        let codex_target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );
        let corrupt_target = agent_doc("qoder", "Qoder", corrupt_path, "qoder-mcp-json");

        let outcomes = apply_sync_to_many(
            data_root.path(),
            &source,
            &[
                tpl_target.clone(),
                source.clone(),
                codex_target.clone(),
                corrupt_target.clone(),
            ],
            "fs",
            false,
            true,
        );
        assert_eq!(outcomes.len(), 4);
        assert_eq!(outcomes[0].0.id, tpl_target.id);
        assert_eq!(outcomes[0].1.as_ref().unwrap()[0].status, "added");
        assert_eq!(outcomes[1].0.id, source.id);
        assert!(outcomes[1].1.is_err());
        assert_eq!(outcomes[2].0.id, codex_target.id);
        assert_eq!(outcomes[2].1.as_ref().unwrap()[0].status, "added");
        assert!(codex_path.is_file());
        assert_eq!(outcomes[3].0.id, corrupt_target.id);
        assert!(outcomes[3].1.is_err());
    }

    #[test]
    fn sync_rejects_same_source_and_target() {
        let data_root = tempfile::tempdir().unwrap();
        let meta = template_store::create_template(data_root.path(), "Same").unwrap();
        let doc = template_doc(&meta, data_root.path());

        let err = preview_sync(data_root.path(), &doc, &doc).unwrap_err();
        assert!(err.to_string().contains("different documents"), "{err}");
        let err2 = apply_sync(
            data_root.path(),
            SyncRequest {
                source: doc.clone(),
                target: doc,
                names: vec!["x".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap_err();
        assert!(err2.to_string().contains("different documents"), "{err2}");
    }

    #[test]
    fn cross_format_diff_treats_empty_env_map_as_unchanged() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"fs":{"command":"npx","env":{}}}}"#,
        )
        .unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc("codex", "OpenAI Codex", codex_path, "codex-config-toml");

        apply_sync(
            data_root.path(),
            SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec!["fs".into()],
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();

        let preview = preview_sync(data_root.path(), &source, &target).unwrap();
        assert_eq!(preview.items[0].status, SyncPlanStatus::Unchanged);
        assert!(preview.items[0].diffs.is_empty());
    }

    #[test]
    fn confirm_overwrite_false_allows_unchanged_skipped_and_missing_source_entries() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        let fresh_tpl = template_store::create_template(data_root.path(), "Fresh").unwrap();
        std::fs::remove_file(
            template_store::template_mcp_path(data_root.path(), &fresh_tpl.id).unwrap(),
        )
        .unwrap();

        std::fs::write(
            &cursor_path,
            r#"{
              "mcpServers": {
                "same": { "command": "npx" },
                "unsafe_srv": { "type": "sse", "url": "https://example.com/sse" }
              }
            }"#,
        )
        .unwrap();
        let original_codex = r#"[mcp_servers.same]
command = "npx"

[mcp_servers.unsafe_srv]
command = "old"

[mcp_servers.ghost]
command = "keep"
"#;
        std::fs::write(&codex_path, original_codex).unwrap();

        let source = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let target = agent_doc(
            "codex",
            "OpenAI Codex",
            codex_path.clone(),
            "codex-config-toml",
        );

        let results = apply_sync(
            data_root.path(),
            SyncRequest {
                source: source.clone(),
                target: target.clone(),
                names: vec!["same".into(), "unsafe_srv".into(), "ghost".into()],
                confirm_overwrite: false,
                confirm_create_target: false,
            },
        )
        .unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].name, "same");
        assert_eq!(results[0].status, "unchanged");
        assert_eq!(results[1].name, "unsafe_srv");
        assert_eq!(results[1].status, "skipped");
        assert!(
            results[1]
                .message
                .as_deref()
                .unwrap_or("")
                .contains("unsafe mapping")
        );
        assert_eq!(results[2].name, "ghost");
        assert_eq!(results[2].status, "failed");
        assert!(
            results[2]
                .message
                .as_deref()
                .unwrap_or("")
                .contains("not found in source")
        );
        assert_eq!(
            std::fs::read_to_string(&codex_path).unwrap(),
            original_codex
        );

        // apply_sync_to_many with confirm_overwrite=false succeeds when one target is already unchanged.
        let tpl_target = template_doc(&fresh_tpl, data_root.path());
        let outcomes = apply_sync_to_many(
            data_root.path(),
            &source,
            &[target, tpl_target],
            "same",
            false,
            true,
        );
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0].1.as_ref().unwrap()[0].status, "unchanged");
        assert_eq!(outcomes[1].1.as_ref().unwrap()[0].status, "added");
    }

    #[test]
    fn resolve_doc_handles_agents_legacy_deepseek_and_templates() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let dsh_path = dir.path().join("cordis.patch.yml");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"a":{"command":"npx"}}}"#).unwrap();

        let cursor_adapter = resolve_doc(
            data_root.path(),
            &agent_doc("cursor", "Cursor", cursor_path.clone(), "cursor-mcp-json"),
        )
        .unwrap();
        assert_eq!(cursor_adapter.id(), "cursor");
        assert_eq!(cursor_adapter.config_path().unwrap(), cursor_path);
        assert_eq!(cursor_adapter.list_entries().unwrap().len(), 1);

        let legacy_adapter = resolve_doc(
            data_root.path(),
            &agent_doc(
                "deepseek",
                "DeepSeek",
                dsh_path.clone(),
                "dsh-cordis-patch-yaml",
            ),
        )
        .unwrap();
        assert_eq!(legacy_adapter.id(), "deepseek-web");
        assert_eq!(legacy_adapter.config_path().unwrap(), dsh_path);

        let global_adapter = resolve_doc(
            data_root.path(),
            &agent_doc(
                "deepseek-global",
                "DeepSeek Harness (Global)",
                dsh_path.clone(),
                "dsh-cordis-patch-yaml",
            ),
        )
        .unwrap();
        assert_eq!(global_adapter.id(), "deepseek-global");
        assert_eq!(global_adapter.config_path().unwrap(), dsh_path);

        let meta = template_store::create_template(data_root.path(), "T1").unwrap();
        let tpl_adapter =
            resolve_doc(data_root.path(), &template_doc(&meta, data_root.path())).unwrap();
        assert_eq!(tpl_adapter.id(), "template");
        assert_eq!(
            tpl_adapter.config_path().unwrap(),
            template_store::template_mcp_path(data_root.path(), &meta.id).unwrap()
        );
    }

    #[test]
    fn deepseek_sync_uses_manager_server_for_web_desktop_and_client_for_global() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let web_path = dir.path().join("web.cordis.patch.yml");
        let desktop_path = dir.path().join("desktop.cordis.patch.yml");
        let global_path = dir.path().join("global.cordis.patch.yml");

        std::fs::write(
            &web_path,
            r#"- id: mcp-manager
  config:
    servers:
      from-mgr:
        transport: streamable-http
        url: https://mgr.example.com/mcp
        headers:
          Authorization: 'Bearer ${credential:MGR_TOKEN}'
        enabled: false
"#,
        )
        .unwrap();

        let web = agent_doc(
            "deepseek-web",
            "DeepSeek Harness (Web)",
            web_path,
            "dsh-cordis-patch-yaml",
        );
        let desktop = agent_doc(
            "deepseek-desktop",
            "DeepSeek Harness (Desktop)",
            desktop_path.clone(),
            "dsh-cordis-patch-yaml",
        );
        let global = agent_doc(
            "deepseek-global",
            "DeepSeek Harness (Global)",
            global_path.clone(),
            "dsh-cordis-patch-yaml",
        );

        let names = vec!["from-mgr".to_string()];
        let to_desktop = apply_sync(
            data_root.path(),
            SyncRequest {
                source: web.clone(),
                target: desktop,
                names: names.clone(),
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(to_desktop.len(), 1);
        assert_eq!(to_desktop[0].status, "added");
        let desktop_raw = std::fs::read_to_string(&desktop_path).unwrap();
        assert!(desktop_raw.contains("@deepseek-ai/dsh-mcp-manager/server"));
        assert!(desktop_raw.contains("disabled: true"));
        assert!(!desktop_raw.contains("enabled:"));
        assert!(desktop_raw.contains("${credential:MGR_TOKEN}"));

        let to_global = apply_sync(
            data_root.path(),
            SyncRequest {
                source: web,
                target: global,
                names,
                confirm_overwrite: false,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(to_global.len(), 1);
        assert_eq!(to_global[0].status, "added");
        let global_raw = std::fs::read_to_string(&global_path).unwrap();
        assert!(global_raw.contains("@deepseek-ai/dsh-mcp-client"));
        assert!(global_raw.contains("${credential:MGR_TOKEN}"));
    }

    #[test]
    fn cross_format_sync_preserves_sse_and_converges_to_unchanged() {
        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let gemini_path = dir.path().join("gemini.json");
        let cursor_path = dir.path().join("cursor.json");
        let vscode_path = dir.path().join("vscode.json");
        let windsurf_path = dir.path().join("windsurf.json");

        std::fs::write(
            &gemini_path,
            r#"{"mcpServers":{"events":{"url":"https://mcp.example.com/sse"}}}"#,
        )
        .unwrap();
        let tpl = template_store::create_template(data_root.path(), "SseTemplate").unwrap();

        let gemini = agent_doc(
            "gemini-cli",
            "Gemini CLI",
            gemini_path,
            "gemini-cli-settings-json",
        );
        let cursor = agent_doc("cursor", "Cursor", cursor_path, "cursor-mcp-json");
        let vscode = agent_doc("vscode", "VS Code", vscode_path, "vscode-mcp-json");
        let windsurf = agent_doc("windsurf", "Windsurf", windsurf_path, "windsurf-mcp-json");
        let template = template_doc(&tpl, data_root.path());

        let chain = [gemini, cursor, vscode, windsurf, template];
        for pair in chain.windows(2) {
            let src = &pair[0];
            let dst = &pair[1];
            let results = apply_sync(
                data_root.path(),
                SyncRequest {
                    source: src.clone(),
                    target: dst.clone(),
                    names: vec!["events".into()],
                    confirm_overwrite: true,
                    confirm_create_target: true,
                },
            )
            .unwrap();
            assert_eq!(results[0].status, "added", "{} -> {}", src.id, dst.id);

            let dst_entries = resolve_doc(data_root.path(), dst)
                .unwrap()
                .list_entries()
                .unwrap();
            assert_eq!(
                dst_entries[0].transport,
                Transport::Sse,
                "{} -> {}",
                src.id,
                dst.id
            );

            let followup = preview_sync(data_root.path(), src, dst).unwrap();
            assert_eq!(
                followup.items[0].status,
                SyncPlanStatus::Unchanged,
                "{} -> {}",
                src.id,
                dst.id
            );
        }

        // Syncing back Template -> Gemini CLI also preserves SSE and stays Unchanged.
        let src = chain.last().unwrap();
        let dst = chain.first().unwrap();
        let back = apply_sync(
            data_root.path(),
            SyncRequest {
                source: src.clone(),
                target: dst.clone(),
                names: vec!["events".into()],
                confirm_overwrite: true,
                confirm_create_target: true,
            },
        )
        .unwrap();
        assert_eq!(back[0].status, "unchanged");
        let back_entries = resolve_doc(data_root.path(), dst)
            .unwrap()
            .list_entries()
            .unwrap();
        assert_eq!(back_entries[0].transport, Transport::Sse);
    }
}
