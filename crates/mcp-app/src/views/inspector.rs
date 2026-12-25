use std::collections::{BTreeMap, HashMap};

use cpui::{Align, IconName, Ui};
use mcp_core::domain::{DocKind, DocRef, McpEntry, Transport};
use mcp_core::runtime_ops::{ProbeResult, ProbeStatus};
use mcp_core::sync::{self, SyncPlanStatus};
use serde_json::{Map, Value};

use crate::app::{McpManagerApp, ProbeEntryState, ToastTone, doc_key};
use crate::syntax::{self, SourceLang};
use crate::theme::{SemanticPalette, semantic_colors};

const HEADER_HEIGHT: f32 = 52.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Diagnostics,
    Configuration,
    Json,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InspectorDraft {
    pub original_name: Option<String>,
    pub is_new: bool,
    pub name: String,
    pub transport: Transport,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub headers_rows: Vec<(String, String)>,
    pub env_rows: Vec<(String, String)>,
    pub original_extras: Map<String, Value>,
    pub original_transport: Transport,
    pub original_other_command: Option<String>,
    pub original_other_args: Option<Vec<String>>,
    pub original_other_url: Option<String>,
    pub doc_id: Option<String>,
    pub validation_error: Option<String>,
}

impl InspectorDraft {
    pub fn new_empty(default_transport: Transport) -> Self {
        Self {
            original_name: None,
            is_new: true,
            name: String::new(),
            transport: default_transport,
            command: String::new(),
            args_text: String::new(),
            url: String::new(),
            headers_rows: Vec::new(),
            env_rows: Vec::new(),
            original_extras: Map::new(),
            original_transport: default_transport,
            original_other_command: None,
            original_other_args: None,
            original_other_url: None,
            doc_id: None,
            validation_error: None,
        }
    }

    pub fn from_entry(entry: &McpEntry) -> Self {
        let headers_rows = entry
            .headers
            .as_ref()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        let env_rows = entry
            .env
            .as_ref()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        let args_text = entry
            .args
            .as_ref()
            .map(|args| args.join("\n"))
            .unwrap_or_default();
        Self {
            original_name: Some(entry.name.clone()),
            is_new: false,
            name: entry.name.clone(),
            transport: entry.transport,
            command: entry.command.clone().unwrap_or_default(),
            args_text,
            url: entry.url.clone().unwrap_or_default(),
            headers_rows,
            env_rows,
            original_extras: entry.extras.clone(),
            original_transport: entry.transport,
            original_other_command: (entry.transport == Transport::Other)
                .then(|| entry.command.clone())
                .flatten(),
            original_other_args: (entry.transport == Transport::Other)
                .then(|| entry.args.clone())
                .flatten(),
            original_other_url: (entry.transport == Transport::Other)
                .then(|| entry.url.clone())
                .flatten(),
            doc_id: None,
            validation_error: None,
        }
    }

    pub fn for_doc(mut self, doc_id: impl Into<String>) -> Self {
        self.doc_id = Some(doc_id.into());
        self
    }

    pub fn build_entry(&self, supported_transports: &[Transport]) -> Result<McpEntry, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(cpui::t!("field-name-required").to_string());
        }

        if !supported_transports.contains(&self.transport) {
            return Err(format!(
                "Transport '{}' is not supported by this document.",
                transport_key(self.transport)
            ));
        }

        let (command, args, url, headers) = match self.transport {
            Transport::Stdio => {
                let cmd = self.command.trim();
                if cmd.is_empty() {
                    return Err(cpui::t!("field-command-required").to_string());
                }
                let parsed_args = parse_args_lines(&self.args_text);
                (Some(cmd.to_string()), parsed_args, None, None)
            }
            Transport::Http | Transport::Sse => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err(cpui::t!("field-url-required").to_string());
                }
                let headers = parse_kv_rows(&self.headers_rows)?;
                (None, None, Some(url.to_string()), headers)
            }
            Transport::Other => (
                self.original_other_command.clone(),
                self.original_other_args.clone(),
                self.original_other_url.clone(),
                parse_kv_rows(&self.headers_rows)?,
            ),
        };

        let env = parse_kv_rows(&self.env_rows)?;
        let extras = self.build_extras();

        Ok(McpEntry {
            name: name.to_string(),
            transport: self.transport,
            command,
            args,
            url,
            headers,
            env,
            extras,
        })
    }

    pub fn preview_entry(&self) -> McpEntry {
        let (command, args, url, headers) = match self.transport {
            Transport::Stdio => (
                non_empty_trimmed(&self.command),
                parse_args_lines(&self.args_text),
                None,
                None,
            ),
            Transport::Http | Transport::Sse => (
                None,
                None,
                non_empty_trimmed(&self.url),
                preview_kv_rows(&self.headers_rows),
            ),
            Transport::Other => (
                self.original_other_command.clone(),
                self.original_other_args.clone(),
                self.original_other_url.clone(),
                preview_kv_rows(&self.headers_rows),
            ),
        };
        McpEntry {
            name: self.name.trim().to_string(),
            transport: self.transport,
            command,
            args,
            url,
            headers,
            env: preview_kv_rows(&self.env_rows),
            extras: self.build_extras(),
        }
    }

    fn build_extras(&self) -> Map<String, Value> {
        let mut extras = self.original_extras.clone();
        if matches!(self.doc_id.as_deref(), Some("gemini-cli" | "codex")) {
            extras.remove("type");
            extras.remove("transport");
            return extras;
        }
        if self.transport != self.original_transport {
            match self.transport {
                Transport::Stdio => {
                    extras.remove("type");
                    extras.remove("transport");
                }
                Transport::Http => {
                    if extras.contains_key("type") {
                        extras.insert("type".into(), Value::String("http".into()));
                    }
                    if extras.contains_key("transport") {
                        extras.insert("transport".into(), Value::String("http".into()));
                    }
                }
                Transport::Sse => {
                    let type_is_sse = extras
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.eq_ignore_ascii_case("sse"));
                    let transport_is_sse = extras
                        .get("transport")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.eq_ignore_ascii_case("sse"));
                    if !type_is_sse && (extras.contains_key("type") || !transport_is_sse) {
                        extras.insert("type".into(), Value::String("sse".into()));
                    }
                    if extras.contains_key("transport") && !transport_is_sse {
                        extras.remove("transport");
                    }
                }
                Transport::Other => {}
            }
        }
        extras
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncTargetPreview {
    Add,
    Overwrite,
    CreateFile,
    Unchanged,
    Skipped(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub(crate) struct InspectorSyncCache {
    pub doc_key: String,
    pub entry_name: String,
    pub by_target: HashMap<String, SyncTargetPreview>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingInspectorSync {
    pub source: DocRef,
    pub targets: Vec<DocRef>,
    pub entry_name: String,
    pub confirm_overwrite: bool,
    pub confirm_create_target: bool,
}

fn transport_key(transport: Transport) -> &'static str {
    match transport {
        Transport::Stdio => "stdio",
        Transport::Http => "http",
        Transport::Sse => "sse",
        Transport::Other => "other",
    }
}

fn transport_label(transport: Transport) -> String {
    match transport {
        Transport::Stdio => cpui::t!("proto-stdio").to_string(),
        Transport::Http => cpui::t!("proto-http").to_string(),
        Transport::Sse => cpui::t!("proto-sse").to_string(),
        Transport::Other => cpui::t!("proto-other").to_string(),
    }
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn parse_args_lines(raw: &str) -> Option<Vec<String>> {
    let args: Vec<String> = raw
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.trim().is_empty())
        .map(ToString::to_string)
        .collect();
    (!args.is_empty()).then_some(args)
}

fn parse_kv_rows(rows: &[(String, String)]) -> Result<Option<BTreeMap<String, String>>, String> {
    let mut map = BTreeMap::new();
    for (raw_key, raw_val) in rows {
        let key = raw_key.trim();
        if key.is_empty() && raw_val.trim().is_empty() {
            continue;
        }
        if key.is_empty() {
            return Err(cpui::t!("empty-key").to_string());
        }
        if map.contains_key(key) {
            return Err(cpui::t!("duplicate-key", key = key).to_string());
        }
        map.insert(key.to_string(), raw_val.clone());
    }
    Ok((!map.is_empty()).then_some(map))
}

fn preview_kv_rows(rows: &[(String, String)]) -> Option<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (raw_key, raw_val) in rows {
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }
        map.insert(key.to_string(), raw_val.clone());
    }
    (!map.is_empty()).then_some(map)
}

pub fn unique_copy_name(existing: &[McpEntry], base: &str) -> String {
    let candidate = format!("{base}-copy");
    if !existing.iter().any(|entry| entry.name == candidate) {
        return candidate;
    }
    let mut suffix = 2usize;
    loop {
        let next = format!("{base}-copy-{suffix}");
        if !existing.iter().any(|entry| entry.name == next) {
            return next;
        }
        suffix += 1;
    }
}

fn compute_sync_cache(
    app: &McpManagerApp,
    source: &DocRef,
    source_doc_key: &str,
    entry_name: &str,
) -> InspectorSyncCache {
    let mut by_target = HashMap::new();
    for target in &app.docs {
        if target.kind == source.kind && target.id == source.id {
            continue;
        }
        let target_key = doc_key(target.kind, &target.id);
        let state = match sync::preview_sync(&app.data_root, source, target) {
            Ok(preview) => {
                let item = preview.items.iter().find(|it| it.name == entry_name);
                match item {
                    Some(it) if it.status == SyncPlanStatus::Skipped => {
                        SyncTargetPreview::Skipped(it.reason.clone().unwrap_or_default())
                    }
                    Some(it) if it.status == SyncPlanStatus::Unchanged => {
                        SyncTargetPreview::Unchanged
                    }
                    Some(_) if preview.target_will_create_file => SyncTargetPreview::CreateFile,
                    Some(it) if it.status == SyncPlanStatus::Overwritten => {
                        SyncTargetPreview::Overwrite
                    }
                    Some(_) => SyncTargetPreview::Add,
                    None => SyncTargetPreview::Unchanged,
                }
            }
            Err(err) => SyncTargetPreview::Error(err.to_string()),
        };
        by_target.insert(target_key, state);
    }
    InspectorSyncCache {
        doc_key: source_doc_key.to_string(),
        entry_name: entry_name.to_string(),
        by_target,
    }
}

enum InspectorAction {
    None,
    Close,
    TestOne(McpEntry),
    Duplicate(McpEntry),
    Delete(String),
    Save { test_after: bool },
    CopiedToast,
    ApplySync(PendingInspectorSync, bool),
}

pub fn render_inspector(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(doc) = app.active_doc().cloned() else {
        return;
    };
    app.ensure_inspector_draft_synced();

    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);
    let current_doc_key = doc_key(doc.kind, &doc.id);
    let supported_transports = app.active_supported_transports();

    let current_entry = if app.inspector_creating {
        None
    } else {
        app.selected_entry_name.as_deref().and_then(|name| {
            app.doc_entries
                .iter()
                .find(|entry| entry.name == name)
                .cloned()
        })
    };

    let probe_state = current_entry
        .as_ref()
        .and_then(|entry| {
            app.probe_states
                .get(&(current_doc_key.clone(), entry.name.clone()))
        })
        .cloned();

    let mut action = InspectorAction::None;

    ui.column().fill().bg(t.background).children(|ui| {
        render_inspector_header(
            app,
            ui,
            &doc,
            &current_doc_key,
            current_entry.as_ref(),
            probe_state.as_ref(),
            is_dark,
            palette,
            &mut action,
        );
        ui.row().w_fill().h(1).bg(t.border);

        let tabs = [
            (
                InspectorTab::Diagnostics,
                cpui::t!("tab-diagnostics").to_string(),
            ),
            (
                InspectorTab::Configuration,
                cpui::t!("tab-configuration").to_string(),
            ),
            (InspectorTab::Json, cpui::t!("tab-json").to_string()),
        ];

        ui.row().w_fill().px(10).children(|ui| {
            ui.tabs(&mut app.inspector_tab, &tabs).line();
        });
        ui.row().w_fill().h(1).bg(t.border);

        match app.inspector_tab {
            InspectorTab::Diagnostics => {
                render_diagnostics_tab(
                    app,
                    ui,
                    current_entry.as_ref(),
                    probe_state.as_ref(),
                    palette,
                    &mut action,
                );
            }
            InspectorTab::Configuration => {
                render_configuration_tab(app, ui, &doc, supported_transports, palette, &mut action);
            }
            InspectorTab::Json => {
                render_json_tab(
                    app,
                    ui,
                    current_entry.as_ref(),
                    is_dark,
                    palette,
                    &mut action,
                );
            }
        }
    });

    match action {
        InspectorAction::None => {}
        InspectorAction::Close => {
            app.close_inspector();
        }
        InspectorAction::TestOne(entry) => {
            app.begin_probe_one(current_doc_key, &entry);
        }
        InspectorAction::Duplicate(entry) => {
            app.duplicate_entry_into_draft(&entry);
        }
        InspectorAction::Delete(name) => {
            app.request_delete_mcp(name);
        }
        InspectorAction::Save { test_after } => {
            let _ = app.save_inspector_draft(test_after);
        }
        InspectorAction::CopiedToast => {
            app.push_toast(ToastTone::Success, cpui::t!("copied").to_string(), None);
        }
        InspectorAction::ApplySync(pending, needs_confirm) => {
            if needs_confirm {
                app.inspector_sync_pending = Some(pending);
                app.inspector_sync_confirm_open = true;
            } else {
                app.apply_inspector_sync_now(pending);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_inspector_header(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    doc: &DocRef,
    current_doc_key: &str,
    current_entry: Option<&McpEntry>,
    probe_state: Option<&ProbeEntryState>,
    is_dark: bool,
    palette: SemanticPalette,
    action: &mut InspectorAction,
) {
    let title = if app.inspector_creating {
        cpui::t!("add-server").to_string()
    } else {
        current_entry
            .map(|e| e.name.clone())
            .or_else(|| app.selected_entry_name.clone())
            .unwrap_or_default()
    };

    let is_testing = matches!(probe_state, Some(ProbeEntryState::Testing { .. }));
    let dot_color = match probe_state {
        Some(ProbeEntryState::Finished(res)) => match res.status {
            ProbeStatus::Connected => palette.status_ok,
            ProbeStatus::Failed | ProbeStatus::TimedOut => palette.status_err,
            ProbeStatus::Unsupported => palette.status_idle,
        },
        _ => palette.status_idle,
    };

    ui.row()
        .w_fill()
        .h(HEADER_HEIGHT)
        .px(12)
        .gap(6)
        .items_center()
        .children(|ui| {
            if is_testing {
                ui.spinner().size(12);
            } else {
                ui.column().size(6, 6).rounded_full().bg(dot_color);
            }
            ui.text(&title).text_size(13).font_semibold().truncate();
            ui.spacer();

            let test_disabled = app.inspector_creating || is_testing || current_entry.is_none();
            if ui
                .button(cpui::t!("test"))
                .outline()
                .small()
                .icon(IconName::Play)
                .disabled(test_disabled)
                .clicked()
                && let Some(entry) = current_entry
            {
                *action = InspectorAction::TestOne(entry.clone());
            }

            let sync_disabled = app.inspector_creating || app.form_dirty || current_entry.is_none();
            let sync_btn = ui
                .button(cpui::t!("sync-to"))
                .outline()
                .small()
                .icon(IconName::ArrowLeftRight)
                .disabled(sync_disabled);
            let sync_btn = if app.form_dirty && !app.inspector_creating {
                sync_btn.tooltip(cpui::t!("sync-save-first"))
            } else {
                sync_btn
            };
            let sync_resp = sync_btn.response();

            if let Some(entry) = current_entry {
                if sync_resp.clicked() && !sync_disabled {
                    let cache = compute_sync_cache(app, doc, current_doc_key, &entry.name);
                    app.inspector_sync_previews = Some(cache);
                    app.inspector_sync_targets.clear();
                }

                let mut close_popover = false;
                ui.popover(&sync_resp)
                    .align(Align::End)
                    .w(320)
                    .children(|ui| {
                        let cache_matches = app.inspector_sync_previews.as_ref().is_some_and(|c| {
                            c.doc_key == current_doc_key && c.entry_name == entry.name
                        });
                        if !cache_matches {
                            app.inspector_sync_previews =
                                Some(compute_sync_cache(app, doc, current_doc_key, &entry.name));
                        }
                        render_sync_popover_body(
                            app,
                            ui,
                            doc,
                            entry,
                            is_dark,
                            palette,
                            action,
                            &mut close_popover,
                        );
                    });
                if close_popover {
                    ui.close_popover();
                }
            }

            let more_disabled = app.inspector_creating || current_entry.is_none();
            let more_resp = ui
                .button(cpui::t!("more-actions"))
                .ghost()
                .small()
                .icon(IconName::More)
                .icon_only()
                .tooltip(cpui::t!("more-actions"))
                .aria_label(cpui::t!("more-actions"))
                .disabled(more_disabled)
                .response();
            if let Some(entry) = current_entry {
                ui.dropdown_menu(&more_resp)
                    .align(Align::End)
                    .children(|ui| {
                        if ui
                            .menu_item(cpui::t!("duplicate"))
                            .icon(IconName::Copy)
                            .clicked()
                        {
                            *action = InspectorAction::Duplicate(entry.clone());
                        }
                        ui.menu_separator();
                        if ui
                            .menu_item(cpui::t!("delete"))
                            .icon(IconName::Trash)
                            .danger()
                            .clicked()
                        {
                            *action = InspectorAction::Delete(entry.name.clone());
                        }
                    });
            }

            if ui
                .button(cpui::t!("close"))
                .ghost()
                .small()
                .icon(IconName::Close)
                .icon_only()
                .tooltip(cpui::t!("close"))
                .aria_label(cpui::t!("close"))
                .clicked()
            {
                *action = InspectorAction::Close;
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_sync_popover_body(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    source_doc: &DocRef,
    entry: &McpEntry,
    is_dark: bool,
    palette: SemanticPalette,
    action: &mut InspectorAction,
    close_popover: &mut bool,
) {
    let t = ui.theme();
    let targets: Vec<DocRef> = app
        .docs
        .iter()
        .filter(|d| !(d.kind == source_doc.kind && d.id == source_doc.id))
        .cloned()
        .collect();

    ui.column().w_fill().gap(8).children(|ui| {
        ui.text(cpui::t!("sync-popover-title", name = entry.name.as_str()))
            .text_sm()
            .font_semibold()
            .truncate();

        if targets.is_empty() {
            ui.text(cpui::t!("sync-targets-empty")).text_sm().muted();
            return;
        }

        ui.scroll().max_h(240).w_fill().children(|ui| {
            for target in &targets {
                let target_key = doc_key(target.kind, &target.id);
                let preview = app
                    .inspector_sync_previews
                    .as_ref()
                    .and_then(|cache| cache.by_target.get(&target_key))
                    .cloned();

                let (status_label, status_color, disabled, reason) = match &preview {
                    Some(SyncTargetPreview::Overwrite) => (
                        cpui::t!("will-overwrite").to_string(),
                        palette.status_warn,
                        false,
                        None,
                    ),
                    Some(SyncTargetPreview::CreateFile) => (
                        cpui::t!("will-create-file").to_string(),
                        palette.status_warn,
                        false,
                        None,
                    ),
                    Some(SyncTargetPreview::Add) => (
                        cpui::t!("will-add").to_string(),
                        palette.status_ok,
                        false,
                        None,
                    ),
                    Some(SyncTargetPreview::Unchanged) => (
                        cpui::t!("status-unchanged").to_string(),
                        palette.text_tertiary,
                        false,
                        None,
                    ),
                    Some(SyncTargetPreview::Skipped(why)) => (
                        cpui::t!("status-skipped").to_string(),
                        palette.text_tertiary,
                        true,
                        Some(why.clone()),
                    ),
                    Some(SyncTargetPreview::Error(err)) => (
                        cpui::t!("sync-preview-error").to_string(),
                        palette.status_err,
                        true,
                        Some(err.clone()),
                    ),
                    None => (String::new(), palette.text_tertiary, true, None),
                };

                let mut checked = !disabled && app.inspector_sync_targets.contains(&target_key);
                let logo = if target.kind == DocKind::Agent {
                    app.brand_for_agent(&target.id)
                        .and_then(|brand| app.logos.for_brand(brand, is_dark))
                        .cloned()
                } else {
                    None
                };

                ui.row()
                    .w_fill()
                    .py(4)
                    .px(2)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        let cb = ui
                            .checkbox(&mut checked, "")
                            .aria_label(&target.display_name)
                            .disabled(disabled);
                        let cb_changed = if let Some(why) = &reason {
                            cb.tooltip(why).changed()
                        } else {
                            cb.changed()
                        };
                        if cb_changed && !disabled {
                            if checked {
                                app.inspector_sync_targets.insert(target_key.clone());
                            } else {
                                app.inspector_sync_targets.remove(&target_key);
                            }
                        }
                        if let Some(bitmap) = logo {
                            ui.image(&bitmap).size(15, 15);
                        } else {
                            ui.icon(IconName::FileCode)
                                .size(14)
                                .text_color(t.muted_foreground);
                        }
                        ui.text(&target.display_name).text_sm().truncate();
                        ui.spacer();
                        if !status_label.is_empty() {
                            ui.text(&status_label)
                                .text_size(11)
                                .text_color(status_color);
                        }
                    });
            }
        });

        ui.row().w_fill().h(1).bg(t.border);

        let selected_targets: Vec<DocRef> = targets
            .iter()
            .filter(|target| {
                app.inspector_sync_targets
                    .contains(&doc_key(target.kind, &target.id))
            })
            .cloned()
            .collect();

        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(selected_targets.len().to_string())
                .text_sm()
                .mono()
                .tabular_nums(true)
                .text_color(palette.text_tertiary);
            ui.spacer();
            if ui
                .button(cpui::t!("apply-sync"))
                .primary()
                .small()
                .disabled(selected_targets.is_empty())
                .clicked()
            {
                let mut needs_overwrite = false;
                let mut needs_create = false;
                if let Some(cache) = &app.inspector_sync_previews {
                    for target in &selected_targets {
                        let key = doc_key(target.kind, &target.id);
                        match cache.by_target.get(&key) {
                            Some(SyncTargetPreview::Overwrite) => needs_overwrite = true,
                            Some(SyncTargetPreview::CreateFile) => needs_create = true,
                            _ => {}
                        }
                    }
                }
                let pending = PendingInspectorSync {
                    source: source_doc.clone(),
                    targets: selected_targets,
                    entry_name: entry.name.clone(),
                    confirm_overwrite: needs_overwrite,
                    confirm_create_target: needs_create,
                };
                *action = InspectorAction::ApplySync(pending, needs_overwrite || needs_create);
                *close_popover = true;
            }
        });
    });
}

fn render_diagnostics_tab(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    current_entry: Option<&McpEntry>,
    probe_state: Option<&ProbeEntryState>,
    palette: SemanticPalette,
    action: &mut InspectorAction,
) {
    if app.inspector_creating || current_entry.is_none() {
        ui.column().fill().center().p(16).children(|ui| {
            ui.text(cpui::t!("no-probe-yet"))
                .text_sm()
                .text_color(palette.text_tertiary);
        });
        return;
    }

    match probe_state {
        None => {
            ui.column().fill().center().p(16).gap(12).children(|ui| {
                ui.text(cpui::t!("no-probe-yet"))
                    .text_sm()
                    .text_color(palette.text_tertiary);
                if ui
                    .button(cpui::t!("test"))
                    .outline()
                    .small()
                    .icon(IconName::Play)
                    .clicked()
                    && let Some(entry) = current_entry
                {
                    *action = InspectorAction::TestOne(entry.clone());
                }
            });
        }
        Some(ProbeEntryState::Testing { .. }) => {
            ui.column().fill().center().p(16).children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.spinner().size(14);
                    ui.text(cpui::t!("probe-running"))
                        .text_sm()
                        .text_color(palette.text_tertiary);
                });
            });
        }
        Some(ProbeEntryState::Finished(res)) => {
            render_probe_result(app, ui, res, palette, action);
        }
    }
}

fn render_probe_result(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    res: &ProbeResult,
    palette: SemanticPalette,
    action: &mut InspectorAction,
) {
    let t = ui.theme();
    let (status_dot, status_text, status_color) = match res.status {
        ProbeStatus::Connected => (
            palette.status_ok,
            cpui::t!("status-connected").to_string(),
            palette.status_ok,
        ),
        ProbeStatus::Failed => (
            palette.status_err,
            cpui::t!("status-failed").to_string(),
            palette.status_err,
        ),
        ProbeStatus::TimedOut => (
            palette.status_err,
            cpui::t!("status-timeout").to_string(),
            palette.status_err,
        ),
        ProbeStatus::Unsupported => (
            palette.status_idle,
            cpui::t!("status-unsupported").to_string(),
            palette.text_tertiary,
        ),
    };

    ui.scroll().fill().p(14).children(|ui| {
        ui.column().w_fill().gap(16).children(|ui| {
            // Handshake summary — clean 2-column hairline key-value grid.
            ui.column().w_fill().gap(0).children(|ui| {
                ui.text(cpui::t!("handshake").to_string().to_uppercase())
                    .text_size(11)
                    .font_semibold()
                    .text_color(palette.text_tertiary);
                ui.column().h(6);
                ui.row().w_fill().h(1).bg(t.border);

                kv_summary_row(ui, cpui::t!("status-label"), |ui| {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.column().size(6, 6).rounded_full().bg(status_dot);
                        ui.text(&status_text)
                            .text_sm()
                            .font_medium()
                            .text_color(status_color);
                    });
                });
                kv_summary_row(ui, cpui::t!("latency-label"), |ui| {
                    ui.text(cpui::t!("latency-ms", ms = res.latency_ms))
                        .text_sm()
                        .mono()
                        .tabular_nums(true);
                });
                if let Some(proto) = &res.protocol_version {
                    kv_summary_row(ui, cpui::t!("protocol-label"), |ui| {
                        ui.text(proto).text_sm().mono();
                    });
                }
                if let Some(name) = &res.server_name {
                    kv_summary_row(ui, cpui::t!("server-name-label"), |ui| {
                        ui.text(name).text_sm().mono().truncate();
                    });
                }
                if let Some(version) = &res.server_version {
                    kv_summary_row(ui, cpui::t!("server-version-label"), |ui| {
                        ui.text(version).text_sm().mono();
                    });
                }
                if let Some(code) = res.http_status {
                    kv_summary_row(ui, cpui::t!("http-status"), |ui| {
                        let color = if code >= 400 {
                            palette.status_err
                        } else {
                            t.foreground
                        };
                        ui.text(code.to_string())
                            .text_sm()
                            .mono()
                            .tabular_nums(true)
                            .text_color(color);
                    });
                }
                if let Some(err) = &res.error_summary {
                    kv_summary_row(ui, cpui::t!("error-label"), |ui| {
                        ui.text(err)
                            .text_sm()
                            .text_color(palette.status_err)
                            .selectable();
                    });
                }
            });

            // Discovered Tools section (searchable).
            ui.column().w_fill().gap(6).children(|ui| {
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    ui.text(cpui::t!("discovered-tools").to_string().to_uppercase())
                        .text_size(11)
                        .font_semibold()
                        .text_color(palette.text_tertiary);
                    ui.text(res.tools.len().to_string())
                        .text_size(11)
                        .mono()
                        .tabular_nums(true)
                        .text_color(palette.text_tertiary);
                });

                if res.tools.is_empty() {
                    ui.text(cpui::t!("no-tools"))
                        .text_sm()
                        .text_color(palette.text_tertiary);
                } else {
                    ui.text_input(&mut app.inspector_tool_filter)
                        .small()
                        .icon(IconName::Search)
                        .clearable()
                        .placeholder(cpui::t!("filter-tools-placeholder"))
                        .w_fill();

                    let q = app.inspector_tool_filter.trim().to_ascii_lowercase();
                    let filtered: Vec<_> = res
                        .tools
                        .iter()
                        .filter(|tool| {
                            q.is_empty()
                                || tool.name.to_ascii_lowercase().contains(&q)
                                || tool
                                    .description
                                    .as_deref()
                                    .is_some_and(|d| d.to_ascii_lowercase().contains(&q))
                                || tool
                                    .all_params
                                    .iter()
                                    .any(|p| p.to_ascii_lowercase().contains(&q))
                        })
                        .collect();

                    if filtered.is_empty() {
                        ui.text(cpui::t!("no-tools-filtered"))
                            .text_sm()
                            .text_color(palette.text_tertiary);
                    } else {
                        ui.column().w_fill().gap(0).children(|ui| {
                            ui.row().w_fill().h(1).bg(t.border);
                            for tool in filtered {
                                let params = tool
                                    .all_params
                                    .iter()
                                    .map(|p| {
                                        if tool.required_params.contains(p) {
                                            format!("{p}*")
                                        } else {
                                            p.clone()
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");

                                ui.column().w_fill().py(7).gap(2).children(|ui| {
                                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                                        ui.text(&tool.name).text_sm().mono().font_medium();
                                        if !params.is_empty() {
                                            ui.text(&params)
                                                .text_size(11)
                                                .mono()
                                                .text_color(palette.text_tertiary)
                                                .truncate();
                                        }
                                    });
                                    if let Some(desc) = &tool.description
                                        && !desc.trim().is_empty()
                                    {
                                        ui.text(desc).text_size(11).muted();
                                    }
                                });
                                ui.row().w_fill().h(1).bg(t.border);
                            }
                        });
                    }
                }
            });

            // Resources section (when non-empty).
            if !res.resources.is_empty() {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(cpui::t!("resources").to_string().to_uppercase())
                            .text_size(11)
                            .font_semibold()
                            .text_color(palette.text_tertiary);
                        ui.text(res.resources.len().to_string())
                            .text_size(11)
                            .mono()
                            .tabular_nums(true)
                            .text_color(palette.text_tertiary);
                    });
                    ui.column().w_fill().gap(0).children(|ui| {
                        ui.row().w_fill().h(1).bg(t.border);
                        for item in &res.resources {
                            ui.column().w_fill().py(6).gap(2).children(|ui| {
                                ui.text(&item.name).text_sm().mono().truncate();
                                if let Some(desc) = &item.description
                                    && !desc.trim().is_empty()
                                {
                                    ui.text(desc).text_size(11).muted();
                                }
                            });
                            ui.row().w_fill().h(1).bg(t.border);
                        }
                    });
                });
            }

            // Prompts section (when non-empty).
            if !res.prompts.is_empty() {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(cpui::t!("prompts").to_string().to_uppercase())
                            .text_size(11)
                            .font_semibold()
                            .text_color(palette.text_tertiary);
                        ui.text(res.prompts.len().to_string())
                            .text_size(11)
                            .mono()
                            .tabular_nums(true)
                            .text_color(palette.text_tertiary);
                    });
                    ui.column().w_fill().gap(0).children(|ui| {
                        ui.row().w_fill().h(1).bg(t.border);
                        for item in &res.prompts {
                            ui.column().w_fill().py(6).gap(2).children(|ui| {
                                ui.text(&item.name).text_sm().mono().truncate();
                                if let Some(desc) = &item.description
                                    && !desc.trim().is_empty()
                                {
                                    ui.text(desc).text_size(11).muted();
                                }
                            });
                            ui.row().w_fill().h(1).bg(t.border);
                        }
                    });
                });
            }

            // Stderr log section.
            ui.column().w_fill().gap(6).children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(cpui::t!("stderr-log").to_string().to_uppercase())
                        .text_size(11)
                        .font_semibold()
                        .text_color(palette.text_tertiary);
                    ui.spacer();
                    if !res.stderr_log.is_empty()
                        && ui
                            .button(cpui::t!("copy-stderr"))
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .clicked()
                    {
                        ui.copy_text(&res.stderr_log);
                        *action = InspectorAction::CopiedToast;
                    }
                });

                if res.stderr_log.is_empty() {
                    ui.text(cpui::t!("no-stderr"))
                        .text_sm()
                        .text_color(palette.text_tertiary);
                } else {
                    ui.column()
                        .w_fill()
                        .p(8)
                        .bg(palette.code_bg)
                        .border(1, t.border)
                        .rounded_md()
                        .children(|ui| {
                            ui.text(&res.stderr_log)
                                .text_size(11)
                                .mono()
                                .muted()
                                .selectable();
                        });
                }
            });
        });
    });
}

fn kv_summary_row(
    ui: &mut Ui<'_>,
    label: impl std::fmt::Display,
    render_val: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    ui.row()
        .w_fill()
        .py(6)
        .gap(10)
        .items_start()
        .children(|ui| {
            ui.row().w(88).children(|ui| {
                ui.text(label).text_sm().muted();
            });
            ui.column().fill().children(|ui| {
                render_val(ui);
            });
        });
    ui.row().w_fill().h(1).bg(t.border);
}

fn render_configuration_tab(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    doc: &DocRef,
    supported_transports: &[Transport],
    palette: SemanticPalette,
    action: &mut InspectorAction,
) {
    let t = ui.theme();
    let Some(draft) = app.inspector_draft.as_mut() else {
        return;
    };
    let mut dirty = false;

    ui.column().fill().children(|ui| {
        ui.scroll().fill().p(14).children(|ui| {
            ui.column().w_fill().gap(14).children(|ui| {
                if doc.shared_file {
                    ui.text(cpui::t!("shared-config-notice"))
                        .text_size(11)
                        .text_color(palette.text_tertiary);
                }

                // Name
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(cpui::t!("field-name")).text_sm().font_medium();
                    if ui
                        .text_input(&mut draft.name)
                        .small()
                        .mono()
                        .w_fill()
                        .placeholder("my-server")
                        .disabled(!draft.is_new)
                        .changed()
                    {
                        dirty = true;
                    }
                });

                // Transport segmented control (disables unsupported transports for current adapter)
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(cpui::t!("field-transport")).text_sm().font_medium();
                    let unsupported_tip =
                        cpui::t!("unsupported-transport", agent = doc.display_name.as_str())
                            .to_string();
                    if ui
                        .segmented(&mut draft.transport)
                        .small()
                        .w_fill()
                        .aria_label(cpui::t!("field-transport"))
                        .children(|group| {
                            for transport in [
                                Transport::Stdio,
                                Transport::Http,
                                Transport::Sse,
                                Transport::Other,
                            ] {
                                let supported = supported_transports.contains(&transport);
                                let item = group
                                    .item(transport, transport_label(transport))
                                    .disabled(!supported);
                                if !supported {
                                    drop(item.tooltip(&unsupported_tip));
                                }
                            }
                        })
                    {
                        dirty = true;
                    }

                    if !supported_transports.contains(&draft.transport) {
                        let msg = if draft.transport == Transport::Other {
                            cpui::t!("field-unsupported-other").to_string()
                        } else {
                            unsupported_tip
                        };
                        ui.alert(msg).warning();
                    }
                });

                // Transport-specific fields
                match draft.transport {
                    Transport::Stdio => {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(cpui::t!("field-command")).text_sm().font_medium();
                            if ui
                                .text_input(&mut draft.command)
                                .small()
                                .mono()
                                .w_fill()
                                .placeholder("npx")
                                .changed()
                            {
                                dirty = true;
                            }
                        });

                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                ui.text(cpui::t!("field-args")).text_sm().font_medium();
                                ui.spacer();
                                ui.text(cpui::t!("field-args-hint"))
                                    .text_size(11)
                                    .text_color(palette.text_tertiary);
                            });
                            if ui
                                .text_input(&mut draft.args_text)
                                .multiline(3)
                                .small()
                                .mono()
                                .w_fill()
                                .placeholder("-y\n@modelcontextprotocol/server-filesystem")
                                .changed()
                            {
                                dirty = true;
                            }
                        });
                    }
                    Transport::Http | Transport::Sse => {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(cpui::t!("field-url")).text_sm().font_medium();
                            if ui
                                .text_input(&mut draft.url)
                                .small()
                                .mono()
                                .w_fill()
                                .placeholder("https://example.com/mcp")
                                .changed()
                            {
                                dirty = true;
                            }
                        });

                        render_kv_editor(
                            ui,
                            cpui::t!("field-headers"),
                            &mut draft.headers_rows,
                            &mut dirty,
                            "headers",
                        );
                    }
                    Transport::Other => {}
                }

                // Environment variables key-value editor (never a raw JSON textarea).
                render_kv_editor(
                    ui,
                    cpui::t!("field-env"),
                    &mut draft.env_rows,
                    &mut dirty,
                    "env",
                );

                if let Some(err) = &draft.validation_error {
                    ui.alert(err).danger();
                }
            });
        });

        // Pinned footer action bar.
        ui.row().w_fill().h(1).bg(t.border);
        ui.row()
            .w_fill()
            .px(14)
            .py(10)
            .gap(8)
            .items_center()
            .bg(t.background)
            .children(|ui| {
                ui.spacer();
                if ui
                    .button(cpui::t!("save"))
                    .outline()
                    .small()
                    .icon(IconName::Save)
                    .clicked()
                {
                    *action = InspectorAction::Save { test_after: false };
                }
                if ui
                    .button(cpui::t!("save-and-test"))
                    .primary()
                    .small()
                    .icon(IconName::Play)
                    .clicked()
                {
                    *action = InspectorAction::Save { test_after: true };
                }
            });
    });

    if dirty {
        draft.validation_error = None;
        app.form_dirty = true;
    }
}

fn render_kv_editor(
    ui: &mut Ui<'_>,
    label: impl std::fmt::Display,
    rows: &mut Vec<(String, String)>,
    dirty: &mut bool,
    key_prefix: &str,
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.row().w_fill().items_center().children(|ui| {
            ui.text(label).text_sm().font_medium();
            ui.spacer();
            if ui
                .button(cpui::t!("add-row"))
                .ghost()
                .small()
                .icon(IconName::Plus)
                .clicked()
            {
                rows.push((String::new(), String::new()));
                *dirty = true;
            }
        });

        let mut remove_idx: Option<usize> = None;
        let key_ph = cpui::t!("field-key-placeholder").to_string();
        let val_ph = cpui::t!("field-value-placeholder").to_string();
        let remove_label = cpui::t!("remove-row").to_string();

        for (idx, (key, value)) in rows.iter_mut().enumerate() {
            ui.key((key_prefix, idx), |ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    if ui
                        .text_input(key)
                        .small()
                        .mono()
                        .w(112)
                        .placeholder(&key_ph)
                        .changed()
                    {
                        *dirty = true;
                    }
                    if ui
                        .text_input(value)
                        .small()
                        .mono()
                        .w_fill()
                        .placeholder(&val_ph)
                        .changed()
                    {
                        *dirty = true;
                    }
                    if ui
                        .button(&remove_label)
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .icon_only()
                        .tooltip(&remove_label)
                        .aria_label(&remove_label)
                        .clicked()
                    {
                        remove_idx = Some(idx);
                    }
                });
            });
        }

        if let Some(idx) = remove_idx
            && rows.try_remove(idx).is_some()
        {
            *dirty = true;
        }
    });
}

fn render_json_tab(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    current_entry: Option<&McpEntry>,
    is_dark: bool,
    palette: SemanticPalette,
    action: &mut InspectorAction,
) {
    let t = ui.theme();
    let preview = if !app.inspector_creating && !app.form_dirty {
        current_entry.cloned()
    } else {
        app.inspector_draft
            .as_ref()
            .map(InspectorDraft::preview_entry)
    };
    let json = preview
        .as_ref()
        .and_then(|entry| serde_json::to_string_pretty(entry).ok())
        .unwrap_or_else(|| "{}".to_string());
    let spans = syntax::highlight_source(SourceLang::Json, &json);

    ui.column().fill().children(|ui| {
        ui.row()
            .w_fill()
            .px(14)
            .py(6)
            .items_center()
            .bg(t.background)
            .children(|ui| {
                ui.text("JSON")
                    .text_size(11)
                    .mono()
                    .text_color(palette.text_tertiary);
                ui.spacer();
                if ui
                    .button(cpui::t!("copy-json"))
                    .ghost()
                    .small()
                    .icon(IconName::Copy)
                    .clicked()
                {
                    ui.copy_text(&json);
                    *action = InspectorAction::CopiedToast;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);
        ui.scroll().fill().bg(palette.code_bg).p(12).children(|ui| {
            ui.rich_text::<()>(|rt| {
                let mut cursor = 0usize;
                for span in &spans {
                    if span.range.start > cursor {
                        rt.text(&json[cursor..span.range.start])
                            .mono()
                            .text_color(palette.text_tertiary);
                    }
                    rt.text(&json[span.range.clone()])
                        .mono()
                        .text_color(syntax::token_color(span.token, is_dark));
                    cursor = span.range.end;
                }
                if cursor < json.len() {
                    rt.text(&json[cursor..])
                        .mono()
                        .text_color(palette.text_tertiary);
                }
            })
            .text_sm()
            .w_fill()
            .selectable();
        });
    });
}

pub fn render_sync_confirm_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(pending) = app.inspector_sync_pending.clone() else {
        return;
    };
    let confirmed = ui
        .alert_dialog("inspector-sync-confirm", cpui::t!("confirm-sync-title"))
        .description(cpui::t!(
            "sync-confirm-body",
            name = pending.entry_name.as_str(),
            count = pending.targets.len()
        ))
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("apply-sync"))
        .confirmed();
    if confirmed {
        app.inspector_sync_pending = None;
        app.apply_inspector_sync_now(pending);
    } else if ui.dialog_dismissed("inspector-sync-confirm") {
        app.inspector_sync_pending = None;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cpui_test::{Harness, Role};
    use mcp_core::adapters::AgentAdapter;
    use mcp_core::adapters::template_format::TemplateAdapter;
    use mcp_core::domain::DocKind;
    use mcp_core::runtime_ops::{DiscoveredItem, DiscoveredTool, ProbeResult, ProbeStatus};
    use mcp_core::template_store;
    use serde_json::json;

    use super::*;
    use crate::app::{NavTarget, ProbeEntryState, doc_key};

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mcp-inspector-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    fn all_three() -> &'static [Transport] {
        &[Transport::Stdio, Transport::Http, Transport::Sse]
    }

    #[test]
    fn inspector_draft_validates_duplicate_headers_and_env_keys_and_preserves_extras() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let mut extras = Map::new();
        extras.insert("type".into(), json!("http"));
        extras.insert("autoApprove".into(), json!(true));
        extras.insert("timeout".into(), json!(30));

        let original = McpEntry {
            name: "remote-api".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://api.example.com/mcp".into()),
            headers: Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer old".into(),
            )])),
            env: Some(BTreeMap::from([("TOKEN".into(), "abc".into())])),
            extras: extras.clone(),
        };

        let mut draft = InspectorDraft::from_entry(&original);
        assert!(!draft.is_new);
        assert_eq!(draft.original_name.as_deref(), Some("remote-api"));
        assert_eq!(draft.name, "remote-api");
        assert_eq!(draft.transport, Transport::Http);
        assert_eq!(draft.url, "https://api.example.com/mcp");
        assert_eq!(
            draft.headers_rows,
            vec![("Authorization".into(), "Bearer old".into())]
        );
        assert_eq!(draft.env_rows, vec![("TOKEN".into(), "abc".into())]);

        // Duplicate header key -> Err
        draft.headers_rows = vec![
            ("X-Token".into(), "1".into()),
            (" X-Token ".into(), "2".into()),
        ];
        let err = draft.build_entry(all_three()).unwrap_err();
        assert!(err.contains("X-Token"), "unexpected error: {err}");

        // Empty header key with non-empty value -> Err
        draft.headers_rows = vec![("   ".into(), "secret".into())];
        assert!(draft.build_entry(all_three()).is_err());

        // Duplicate env key -> Err
        draft.headers_rows = vec![("Authorization".into(), "Bearer new".into())];
        draft.env_rows = vec![
            ("API_KEY".into(), "1".into()),
            ("API_KEY".into(), "2".into()),
        ];
        let err = draft.build_entry(all_three()).unwrap_err();
        assert!(err.contains("API_KEY"), "unexpected error: {err}");

        // Empty env key with non-empty value -> Err
        draft.env_rows = vec![("".into(), "val".into())];
        assert!(draft.build_entry(all_three()).is_err());

        // Blank rows are skipped cleanly, valid headers + env preserved, extras preserved untouched
        draft.headers_rows = vec![
            ("".into(), "   ".into()),
            ("Authorization".into(), "Bearer new".into()),
        ];
        draft.env_rows = vec![("".into(), "".into()), ("REGION".into(), "us-east".into())];
        let built = draft.build_entry(all_three()).unwrap();
        assert_eq!(built.name, "remote-api");
        assert_eq!(built.transport, Transport::Http);
        assert_eq!(built.url.as_deref(), Some("https://api.example.com/mcp"));
        assert!(built.command.is_none());
        assert!(built.args.is_none());
        assert_eq!(
            built.headers,
            Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer new".into()
            )]))
        );
        assert_eq!(
            built.env,
            Some(BTreeMap::from([("REGION".into(), "us-east".into())]))
        );
        assert_eq!(built.extras, extras);
    }

    #[test]
    fn inspector_draft_validates_required_fields_and_adapter_transport_support() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        // Empty name -> Err
        let mut draft = InspectorDraft::new_empty(Transport::Stdio);
        draft.command = "npx".into();
        assert!(draft.build_entry(all_three()).is_err());

        // Stdio missing command -> Err
        draft.name = "local".into();
        draft.command = "   ".into();
        assert!(draft.build_entry(all_three()).is_err());

        // Stdio valid with multiline args (blank lines dropped)
        draft.command = "npx".into();
        draft.args_text = "-y\n\n@modelcontextprotocol/server-fs\r\n   \nC:\\work".into();
        let built_stdio = draft.build_entry(&[Transport::Stdio]).unwrap();
        assert_eq!(built_stdio.transport, Transport::Stdio);
        assert_eq!(built_stdio.command.as_deref(), Some("npx"));
        assert_eq!(
            built_stdio.args,
            Some(vec![
                "-y".into(),
                "@modelcontextprotocol/server-fs".into(),
                "C:\\work".into(),
            ])
        );
        assert!(built_stdio.url.is_none());
        assert!(built_stdio.headers.is_none());

        // Http/Sse missing URL -> Err
        draft.transport = Transport::Http;
        draft.url = "  ".into();
        assert!(draft.build_entry(all_three()).is_err());

        // Claude Desktop supports only Stdio -> rejects Http & Sse
        draft.url = "https://example.com/mcp".into();
        assert!(draft.build_entry(&[Transport::Stdio]).is_err());
        draft.transport = Transport::Sse;
        assert!(draft.build_entry(&[Transport::Stdio]).is_err());

        // Antigravity / Codex / DeepSeek support Stdio + Http -> rejects Sse
        assert!(
            draft
                .build_entry(&[Transport::Stdio, Transport::Http])
                .is_err()
        );
        draft.transport = Transport::Http;
        assert!(
            draft
                .build_entry(&[Transport::Stdio, Transport::Http])
                .is_ok()
        );

        // Transport::Other is rejected when not supported
        draft.transport = Transport::Other;
        assert!(draft.build_entry(all_three()).is_err());
    }

    #[test]
    fn inspector_draft_updates_or_strips_type_and_transport_extras_when_transport_changes() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let mut extras = Map::new();
        extras.insert("type".into(), json!("sse"));
        extras.insert("transport".into(), json!("sse"));
        extras.insert("customFlag".into(), json!(true));

        let sse_entry = McpEntry {
            name: "stream".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://stream.example/sse".into()),
            headers: None,
            env: None,
            extras,
        };

        // SSE -> HTTP updates type & transport, preserves customFlag
        let mut draft = InspectorDraft::from_entry(&sse_entry);
        draft.transport = Transport::Http;
        let http_entry = draft.build_entry(all_three()).unwrap();
        assert_eq!(http_entry.extras.get("type"), Some(&json!("http")));
        assert_eq!(http_entry.extras.get("transport"), Some(&json!("http")));
        assert_eq!(http_entry.extras.get("customFlag"), Some(&json!(true)));

        // SSE -> Stdio strips type & transport, preserves customFlag
        let mut draft_stdio = InspectorDraft::from_entry(&sse_entry);
        draft_stdio.transport = Transport::Stdio;
        draft_stdio.command = "uvx".into();
        let stdio_entry = draft_stdio.build_entry(all_three()).unwrap();
        assert!(!stdio_entry.extras.contains_key("type"));
        assert!(!stdio_entry.extras.contains_key("transport"));
        assert_eq!(stdio_entry.extras.get("customFlag"), Some(&json!(true)));

        // Stdio -> SSE adds type: "sse" so JSON adapters don't reload it as HTTP
        let mut new_sse = InspectorDraft::new_empty(Transport::Stdio);
        new_sse.name = "events".into();
        new_sse.transport = Transport::Sse;
        new_sse.url = "https://events.example/sse".into();
        let built_sse = new_sse.build_entry(all_three()).unwrap();
        assert_eq!(built_sse.extras.get("type"), Some(&json!("sse")));

        // Gemini CLI and Codex never receive injected/stale type or transport keys.
        let mut gemini_sse = InspectorDraft::new_empty(Transport::Stdio).for_doc("gemini-cli");
        gemini_sse.name = "gem-events".into();
        gemini_sse.transport = Transport::Sse;
        gemini_sse.url = "https://events.example/sse".into();
        gemini_sse
            .original_extras
            .insert("transport".into(), json!("http"));
        let built_gem = gemini_sse.build_entry(all_three()).unwrap();
        assert!(!built_gem.extras.contains_key("type"));
        assert!(!built_gem.extras.contains_key("transport"));

        let mut codex_http = InspectorDraft::new_empty(Transport::Stdio).for_doc("codex");
        codex_http.name = "codex-http".into();
        codex_http.transport = Transport::Http;
        codex_http.url = "https://api.example/mcp".into();
        codex_http
            .original_extras
            .insert("type".into(), json!("sse"));
        let built_codex = codex_http
            .build_entry(&[Transport::Stdio, Transport::Http])
            .unwrap();
        assert!(!built_codex.extras.contains_key("type"));
        assert!(!built_codex.extras.contains_key("transport"));
    }

    #[test]
    fn unique_copy_name_avoids_collisions() {
        let mk = |name: &str| McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        };
        let existing = vec![mk("fs"), mk("fs-copy"), mk("fs-copy-2")];
        assert_eq!(unique_copy_name(&existing, "fs"), "fs-copy-3");
        assert_eq!(unique_copy_name(&existing, "git"), "git-copy");
    }

    #[test]
    fn inspector_renders_diagnostics_configuration_json_and_sync_popover() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("render");
        let tpl_src = template_store::create_template(&data_root, "Source").unwrap();
        let _tpl_dst = template_store::create_template(&data_root, "Target").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl_src.id.clone());
        let entry = McpEntry {
            name: "filesystem".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "server-fs".into()]),
            url: None,
            headers: None,
            env: Some(BTreeMap::from([("DEBUG".into(), "1".into())])),
            extras: Map::new(),
        };
        adapter.upsert_entry(&entry).unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl_src.id.clone(),
        });
        let dk = doc_key(DocKind::Template, &tpl_src.id);
        app.probe_states.insert(
            (dk, "filesystem".into()),
            ProbeEntryState::Finished(Box::new(ProbeResult {
                entry_name: "filesystem".into(),
                status: ProbeStatus::Connected,
                latency_ms: 42,
                protocol_version: Some("2025-03-26".into()),
                server_name: Some("fs-server".into()),
                server_version: Some("1.2.3".into()),
                tools: vec![
                    DiscoveredTool {
                        name: "read_file".into(),
                        description: Some("Read a file".into()),
                        required_params: vec!["path".into()],
                        all_params: vec!["path".into(), "encoding".into()],
                    },
                    DiscoveredTool {
                        name: "write_file".into(),
                        description: Some("Write a file".into()),
                        required_params: vec!["path".into(), "content".into()],
                        all_params: vec!["path".into(), "content".into()],
                    },
                ],
                resources: vec![DiscoveredItem {
                    name: "file:///root".into(),
                    description: Some("Root directory".into()),
                }],
                prompts: vec![DiscoveredItem {
                    name: "summarize".into(),
                    description: Some("Summarize file".into()),
                }],
                http_status: None,
                error_summary: None,
                stderr_log: "server ready\n".into(),
            })),
        );
        app.selected_entry_name = Some("filesystem".into());
        app.inspector_open = true;

        let mut harness = Harness::new(app);
        harness.frame();
        assert!(harness.find(Role::Label, "Connected").is_some());
        assert!(harness.find(Role::Label, "read_file").is_some());
        assert!(harness.find(Role::Label, "file:///root").is_some());
        assert!(harness.find(Role::Label, "summarize").is_some());
        assert!(harness.find(Role::Button, "Copy log").is_some());

        // Switch to Configuration tab
        harness.click(Role::Tab, "Configuration");
        assert!(harness.find(Role::Button, "Save & Test").is_some());
        assert!(harness.find(Role::Label, "Environment variables").is_some());

        // Switch to JSON tab
        harness.click(Role::Tab, "JSON");
        assert!(harness.find(Role::Button, "Copy JSON").is_some());

        // Open Sync to… popover
        harness.click(Role::Button, "Sync to…");
        assert!(harness.find(Role::Button, "Apply sync").is_some());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn add_server_on_missing_config_opens_inspector_configuration_tab() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("missing-config-add");
        let tpl = template_store::create_template(&data_root, "Empty").unwrap();
        let mcp_path = template_store::template_mcp_path(&data_root, &tpl.id).unwrap();
        let _ = std::fs::remove_file(&mcp_path);

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id,
        });
        assert!(!app.active_doc().unwrap().present);

        let mut harness = Harness::new(app);
        harness.frame();
        let add_btn = harness
            .all(Role::Button)
            .into_iter()
            .find(|el| el.name() == Some("Add server"))
            .expect("Add server button");
        harness.click_at(add_btn.center());
        assert!(harness.app.inspector_open);
        assert!(harness.app.inspector_creating);
        assert_eq!(harness.app.inspector_tab, InspectorTab::Configuration);
        assert!(harness.find(Role::Button, "Save & Test").is_some());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn save_inspector_draft_writes_entry_and_updates_app_state() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("save-draft");
        let tpl = template_store::create_template(&data_root, "Work").unwrap();
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id.clone(),
        });

        app.open_add_server_draft();
        assert_eq!(app.inspector_tab, InspectorTab::Configuration);
        let draft = app.inspector_draft.as_mut().expect("draft initialized");
        draft.name = "git-tools".into();
        draft.command = "uvx".into();
        draft.args_text = "mcp-server-git".into();
        draft.env_rows = vec![("FOO".into(), "bar".into())];
        app.form_dirty = true;

        let saved = app.save_inspector_draft(false).unwrap();
        assert_eq!(saved.name, "git-tools");
        assert!(!app.form_dirty);
        assert!(!app.inspector_creating);
        assert_eq!(app.selected_entry_name.as_deref(), Some("git-tools"));
        assert_eq!(app.doc_entries.len(), 1);

        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id);
        let on_disk = adapter.list_entries().unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].name, "git-tools");
        assert_eq!(
            on_disk[0].env,
            Some(BTreeMap::from([("FOO".into(), "bar".into())]))
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn duplicate_and_save_and_test_update_inspector_state() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("dup-and-test");
        let tpl = template_store::create_template(&data_root, "Work").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id.clone());
        let orig = McpEntry {
            name: "alpha".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "demo".into()]),
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        };
        adapter.upsert_entry(&orig).unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id.clone(),
        });
        app.duplicate_entry_into_draft(&orig);
        assert!(app.inspector_creating);
        assert_eq!(app.inspector_tab, InspectorTab::Configuration);
        assert_eq!(app.inspector_draft.as_ref().unwrap().name, "alpha-copy");

        let saved = app.save_inspector_draft(true).unwrap();
        assert_eq!(saved.name, "alpha-copy");
        assert_eq!(app.inspector_tab, InspectorTab::Diagnostics);
        let dk = doc_key(DocKind::Template, &tpl.id);
        assert!(matches!(
            app.probe_states.get(&(dk, "alpha-copy".into())),
            Some(ProbeEntryState::Testing { batch_id: None })
        ));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn saving_source_refreshes_open_unmodified_inspector_draft() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("refresh-draft-on-source-save");
        let tpl = template_store::create_template(&data_root, "Work").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id.clone());
        adapter
            .upsert_entry(&McpEntry {
                name: "alpha".into(),
                transport: Transport::Stdio,
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "old-pkg".into()]),
                url: None,
                headers: None,
                env: None,
                extras: Map::new(),
            })
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id,
        });
        app.open_entry_in_inspector("alpha");
        assert_eq!(app.inspector_draft.as_ref().unwrap().command, "npx");
        assert!(!app.form_dirty);

        // Save an updated version of `alpha` via Source editor.
        app.source_buf = r#"{"mcpServers":{"alpha":{"command":"uvx","args":["new-pkg"]}}}"#.into();
        app.source_dirty = true;
        app.save_active_source().unwrap();

        // Draft was cleared on Source save and rebuilds with the newer on-disk entry.
        assert!(app.inspector_draft.is_none());
        app.ensure_inspector_draft_synced();
        let refreshed = app.inspector_draft.as_ref().expect("rebuilt draft");
        assert_eq!(refreshed.command, "uvx");
        assert_eq!(refreshed.args_text, "new-pkg");

        // Saving the inspector draft preserves the newer Source edit instead of clobbering it.
        app.save_inspector_draft(false).unwrap();
        let on_disk = adapter.list_entries().unwrap();
        assert_eq!(on_disk[0].command.as_deref(), Some("uvx"));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn creating_or_duplicating_with_existing_name_refuses_overwrite_and_sets_validation_error() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("name-collision-guard");
        let tpl = template_store::create_template(&data_root, "Work").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id.clone());
        let orig = McpEntry {
            name: "alpha".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "keep-me".into()]),
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        };
        adapter.upsert_entry(&orig).unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id,
        });

        // Duplicate entry, then rename back to colliding "alpha".
        app.duplicate_entry_into_draft(&orig);
        let draft = app.inspector_draft.as_mut().unwrap();
        draft.name = "alpha".into();
        draft.command = "evil-overwrite".into();

        let err = app.save_inspector_draft(false).unwrap_err();
        assert!(err.contains("alpha"), "unexpected error: {err}");
        assert_eq!(
            app.inspector_draft
                .as_ref()
                .and_then(|d| d.validation_error.as_deref()),
            Some(err.as_str())
        );

        let on_disk = adapter.list_entries().unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].command.as_deref(), Some("npx"));
        assert_eq!(on_disk[0].args, Some(vec!["-y".into(), "keep-me".into()]));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn failed_inspector_sync_surfaces_error_details_in_toast_description() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("sync-error-details");
        let tpl_src = template_store::create_template(&data_root, "Source").unwrap();
        let tpl_bad = template_store::create_template(&data_root, "BrokenTarget").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl_src.id.clone());
        adapter
            .upsert_entry(&McpEntry {
                name: "alpha".into(),
                transport: Transport::Stdio,
                command: Some("npx".into()),
                args: None,
                url: None,
                headers: None,
                env: None,
                extras: Map::new(),
            })
            .unwrap();
        // Corrupt the target config so apply_sync fails with a parse error.
        let bad_path = template_store::template_mcp_path(&data_root, &tpl_bad.id).unwrap();
        std::fs::write(&bad_path, "{broken json").unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        let source = app
            .docs
            .iter()
            .find(|d| d.kind == DocKind::Template && d.id == tpl_src.id)
            .cloned()
            .unwrap();
        let target = app
            .docs
            .iter()
            .find(|d| d.kind == DocKind::Template && d.id == tpl_bad.id)
            .cloned()
            .unwrap();

        app.pending_toasts.clear();
        app.apply_inspector_sync_now(PendingInspectorSync {
            source,
            targets: vec![target],
            entry_name: "alpha".into(),
            confirm_overwrite: true,
            confirm_create_target: true,
        });

        let toast = app.pending_toasts.last().expect("failure toast queued");
        assert_eq!(toast.tone, ToastTone::Danger);
        let desc = toast
            .description
            .as_deref()
            .expect("expected sync error details in toast description");
        assert!(
            desc.contains("BrokenTarget:"),
            "expected target display name in description: {desc}"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
