use std::collections::HashSet;

use cpui::{CursorIcon, IconName, Key, Ui};
use mcp_core::adapters::json_mcp_servers::{self, JsonServerSchema, UrlKeyMode};
use mcp_core::adapters::jsonc;
use mcp_core::domain::{DocKind, DocRef, McpEntry, Transport};

use crate::app::{McpManagerApp, NavTarget, ViewMode};
use crate::theme::semantic_colors;

const PASTE_MCP_SERVERS_SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["mcpServers"],
    url_mode: UrlKeyMode::PreferUrlAcceptServerUrl,
    allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
};

const PASTE_VSCODE_SERVERS_SCHEMA: JsonServerSchema = JsonServerSchema {
    servers_path: &["servers"],
    url_mode: UrlKeyMode::PreferUrlAcceptServerUrl,
    allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
};

fn validate_non_empty_entry(entry: &McpEntry) -> Result<(), String> {
    let has_command = entry
        .command
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_url = entry.url.as_deref().is_some_and(|s| !s.trim().is_empty());
    if !has_command && !has_url {
        return if entry.name.is_empty() {
            Err("server entry must specify a command or url".into())
        } else {
            Err(format!(
                "server `{}` must specify a command or url",
                entry.name
            ))
        };
    }
    Ok(())
}

pub fn parse_pasted_mcp_snippet(raw: &str) -> Result<Vec<McpEntry>, String> {
    if raw.trim().is_empty() {
        return Err("JSON snippet is empty".into());
    }
    let mut root = jsonc::parse_value(raw).map_err(|err| err.to_string())?;
    if !root.is_object() {
        return Err("expected a JSON object".into());
    }

    let wrapper_key = {
        let obj = root.as_object().expect("checked object");
        if obj.contains_key("mcpServers") {
            Some(("mcpServers", &PASTE_MCP_SERVERS_SCHEMA))
        } else if obj.contains_key("servers") {
            Some(("servers", &PASTE_VSCODE_SERVERS_SCHEMA))
        } else {
            None
        }
    };

    if let Some((key, schema)) = wrapper_key {
        if let Some(servers) = root
            .as_object_mut()
            .and_then(|obj| obj.get_mut(key))
            .and_then(|v| v.as_object_mut())
        {
            for entry_val in servers.values_mut() {
                if let Some(entry_obj) = entry_val.as_object_mut() {
                    let has_primary = ["command", "url", "serverUrl"]
                        .iter()
                        .any(|k| entry_obj.get(*k).is_some_and(|v| !v.is_null()));
                    if !has_primary && let Some(http_url) = entry_obj.remove("httpUrl") {
                        entry_obj.insert("url".into(), http_url);
                    }
                }
            }
        }
        let normalized = root.to_string();
        let entries = json_mcp_servers::parse_servers_with(&normalized, schema)
            .map_err(|err| err.to_string())?;
        if entries.is_empty() {
            return Err(format!("no MCP servers found in {key}"));
        }
        for entry in &entries {
            validate_non_empty_entry(entry)?;
        }
        return Ok(entries);
    }

    let obj = root.as_object_mut().expect("checked object");
    if obj.contains_key("command")
        || obj.contains_key("url")
        || obj.contains_key("serverUrl")
        || obj.contains_key("httpUrl")
    {
        let has_primary = ["command", "url", "serverUrl"]
            .iter()
            .any(|k| obj.get(*k).is_some_and(|v| !v.is_null()));
        if !has_primary && let Some(http_url) = obj.remove("httpUrl") {
            obj.insert("url".into(), http_url);
        }
        let wrapped = format!(r#"{{"mcpServers":{{"":{root}}}}}"#);
        let entries = json_mcp_servers::parse_servers_with(&wrapped, &PASTE_MCP_SERVERS_SCHEMA)
            .map_err(|err| err.to_string())?;
        for entry in &entries {
            validate_non_empty_entry(entry)?;
        }
        return Ok(entries);
    }

    Err("expected mcpServers, servers, or a single server object with command or url".into())
}

pub fn render_dialogs(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    render_quick_jump(app, ui);
    render_create_template_dialog(app, ui);
    render_rename_template_dialog(app, ui);
    render_delete_template_dialog(app, ui);
    render_delete_mcp_dialog(app, ui);
    render_paste_json_dialog(app, ui);
    crate::views::inspector::render_sync_confirm_dialog(app, ui);
    crate::views::sync::render_sync_confirm_dialog(app, ui);
    crate::views::git_backup::render_git_restore_dialog(app, ui);
    crate::views::git_backup::render_git_delete_dialog(app, ui);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickJumpServerEntry {
    pub doc: DocRef,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickJumpGroup {
    Workflow,
    Agent,
    Template,
    Server,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickJumpAction {
    Nav(NavTarget),
    Server { doc: DocRef, entry_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickJumpItem {
    pub group: QuickJumpGroup,
    pub label: String,
    pub sublabel: String,
    pub agent_id: Option<String>,
    pub present: Option<bool>,
    pub action: QuickJumpAction,
}

pub fn build_quick_jump_items(
    docs: &[DocRef],
    active_doc: Option<&DocRef>,
    active_entries: &[McpEntry],
    server_index: &[QuickJumpServerEntry],
    query: &str,
) -> Vec<QuickJumpItem> {
    let q = query.trim().to_ascii_lowercase();
    let matches = |haystack: &str| q.is_empty() || haystack.to_ascii_lowercase().contains(&q);
    let mut items = Vec::new();

    let workflows = [
        (
            NavTarget::Sync,
            cpui::t!("sync-workbench").to_string(),
            "sync",
        ),
        (
            NavTarget::GitBackup,
            cpui::t!("git-snapshots").to_string(),
            "git backup snapshot",
        ),
        (
            NavTarget::Settings,
            cpui::t!("settings").to_string(),
            "settings theme language update updates 更新",
        ),
    ];
    for (target, label, extra) in workflows {
        if matches(&label) || (!q.is_empty() && extra.contains(&q)) {
            items.push(QuickJumpItem {
                group: QuickJumpGroup::Workflow,
                label,
                sublabel: String::new(),
                agent_id: None,
                present: None,
                action: QuickJumpAction::Nav(target),
            });
        }
    }

    for doc in docs.iter().filter(|d| d.kind == DocKind::Agent) {
        if matches(&doc.display_name) || matches(&doc.id) {
            let sublabel = if doc.present {
                cpui::t!("present").to_string()
            } else {
                cpui::t!("missing").to_string()
            };
            items.push(QuickJumpItem {
                group: QuickJumpGroup::Agent,
                label: doc.display_name.clone(),
                sublabel,
                agent_id: Some(doc.id.clone()),
                present: Some(doc.present),
                action: QuickJumpAction::Nav(NavTarget::Document {
                    kind: doc.kind,
                    id: doc.id.clone(),
                }),
            });
        }
    }

    for doc in docs.iter().filter(|d| d.kind == DocKind::Template) {
        if matches(&doc.display_name) || matches(&doc.id) {
            let sublabel = doc
                .entry_count
                .map(|count| cpui::t!("entries-count", count = count).to_string())
                .unwrap_or_default();
            items.push(QuickJumpItem {
                group: QuickJumpGroup::Template,
                label: doc.display_name.clone(),
                sublabel,
                agent_id: None,
                present: Some(doc.present),
                action: QuickJumpAction::Nav(NavTarget::Document {
                    kind: doc.kind,
                    id: doc.id.clone(),
                }),
            });
        }
    }

    let mut seen_servers: HashSet<(u8, String, String)> = HashSet::new();
    let push_server = |items: &mut Vec<QuickJumpItem>,
                       seen: &mut HashSet<(u8, String, String)>,
                       doc: &DocRef,
                       name: &str| {
        let kind_tag = u8::from(doc.kind == DocKind::Template);
        let key = (kind_tag, doc.id.clone(), name.to_string());
        if !seen.insert(key) {
            return;
        }
        if matches(name) || (!q.is_empty() && matches(&doc.display_name)) {
            items.push(QuickJumpItem {
                group: QuickJumpGroup::Server,
                label: name.to_string(),
                sublabel: doc.display_name.clone(),
                agent_id: (doc.kind == DocKind::Agent).then(|| doc.id.clone()),
                present: Some(doc.present),
                action: QuickJumpAction::Server {
                    doc: doc.clone(),
                    entry_name: name.to_string(),
                },
            });
        }
    };

    if let Some(doc) = active_doc {
        for entry in active_entries {
            push_server(&mut items, &mut seen_servers, doc, &entry.name);
        }
    }
    for indexed in server_index {
        push_server(&mut items, &mut seen_servers, &indexed.doc, &indexed.name);
    }

    items
}

fn quick_jump_group_title(group: QuickJumpGroup) -> String {
    match group {
        QuickJumpGroup::Workflow => cpui::t!("quick-jump-group-workflows").to_string(),
        QuickJumpGroup::Agent => cpui::t!("quick-jump-group-agents").to_string(),
        QuickJumpGroup::Template => cpui::t!("quick-jump-group-templates").to_string(),
        QuickJumpGroup::Server => cpui::t!("quick-jump-group-servers").to_string(),
    }
}

fn execute_quick_jump_action(app: &mut McpManagerApp, action: QuickJumpAction) {
    match action {
        QuickJumpAction::Nav(target) => {
            app.select_nav(target);
        }
        QuickJumpAction::Server { doc, entry_name } => {
            app.select_nav(NavTarget::Document {
                kind: doc.kind,
                id: doc.id,
            });
            app.view_mode = ViewMode::Form;
            app.open_entry_in_inspector(&entry_name);
        }
    }
}

pub fn render_quick_jump(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);
    let mut chosen_action: Option<QuickJumpAction> = None;

    ui.dialog("quick-jump")
        .title(cpui::t!("jump"))
        .children(|ui| {
            let nav_down = ui.take_key(Key::Down);
            let nav_up = ui.take_key(Key::Up);
            let nav_enter = ui.take_key(Key::Enter);

            ui.column().w_fill().gap(8).children(|ui| {
                let input_resp = ui
                    .text_input(&mut app.quick_jump_query)
                    .icon(IconName::Search)
                    .placeholder(cpui::t!("quick-jump-placeholder"))
                    .autofocus()
                    .w_fill()
                    .response();
                if input_resp.changed() {
                    app.quick_jump_selected_idx = 0;
                    app.quick_jump_hovered_idx = None;
                }

                let active_doc = app.active_doc();
                let items = build_quick_jump_items(
                    &app.docs,
                    active_doc,
                    &app.doc_entries,
                    &app.quick_jump_server_index,
                    &app.quick_jump_query,
                );

                if items.is_empty() {
                    app.quick_jump_selected_idx = 0;
                } else {
                    if app.quick_jump_selected_idx >= items.len() {
                        app.quick_jump_selected_idx = items.len() - 1;
                    }
                    if nav_down {
                        app.quick_jump_selected_idx =
                            (app.quick_jump_selected_idx + 1) % items.len();
                    }
                    if nav_up {
                        app.quick_jump_selected_idx = if app.quick_jump_selected_idx == 0 {
                            items.len() - 1
                        } else {
                            app.quick_jump_selected_idx - 1
                        };
                    }
                    if nav_enter {
                        chosen_action = items
                            .get(app.quick_jump_selected_idx)
                            .map(|item| item.action.clone());
                    }
                }

                ui.row().w_fill().h(1).bg(t.border);

                ui.scroll().max_h(320).w_fill().children(|ui| {
                    if items.is_empty() {
                        ui.row().w_fill().py(20).justify_center().children(|ui| {
                            ui.text(cpui::t!("quick-jump-empty")).text_sm().muted();
                        });
                        return;
                    }

                    let mut last_group: Option<QuickJumpGroup> = None;
                    let mut next_hovered_idx: Option<usize> = None;
                    for (idx, item) in items.iter().enumerate() {
                        if last_group != Some(item.group) {
                            last_group = Some(item.group);
                            ui.row()
                                .w_fill()
                                .px(8)
                                .pt(if idx == 0 { 2 } else { 8 })
                                .pb(3)
                                .children(|ui| {
                                    ui.text(quick_jump_group_title(item.group).to_uppercase())
                                        .text_size(10)
                                        .font_semibold()
                                        .text_color(palette.text_tertiary);
                                });
                        }

                        let active = idx == app.quick_jump_selected_idx;
                        let bg = if active {
                            palette.row_active
                        } else {
                            t.surface.alpha(0.0)
                        };
                        let row = ui
                            .row()
                            .w_fill()
                            .h(30)
                            .px(8)
                            .gap(8)
                            .items_center()
                            .rounded_sm()
                            .bg(bg)
                            .hover(|s| s.bg(palette.row_hover));
                        let (_, resp) = row.children_with_response(|ui| {
                            if let Some(agent_id) = &item.agent_id
                                && let Some(bitmap) = app
                                    .brand_for_agent(agent_id)
                                    .and_then(|brand| app.logos.for_brand(brand, is_dark))
                            {
                                ui.image(bitmap).size(15, 15);
                            } else {
                                let icon = match &item.action {
                                    QuickJumpAction::Nav(NavTarget::Sync) => {
                                        IconName::ArrowLeftRight
                                    }
                                    QuickJumpAction::Nav(NavTarget::GitBackup) => {
                                        IconName::GitBranch
                                    }
                                    QuickJumpAction::Nav(NavTarget::Settings) => IconName::Settings,
                                    QuickJumpAction::Nav(NavTarget::Document { .. }) => {
                                        IconName::FileJson
                                    }
                                    QuickJumpAction::Server { .. } => IconName::Server,
                                };
                                ui.icon(icon).size(14).text_color(t.muted_foreground);
                            }

                            if item.group == QuickJumpGroup::Server {
                                ui.text(&item.label).text_sm().mono().truncate();
                            } else {
                                ui.text(&item.label).text_sm().truncate();
                            }

                            ui.spacer();

                            if item.group == QuickJumpGroup::Agent
                                && let Some(present) = item.present
                            {
                                let dot = if present {
                                    palette.status_ok
                                } else {
                                    palette.status_idle
                                };
                                ui.column().size(6, 6).rounded_full().bg(dot);
                            }
                            if !item.sublabel.is_empty() {
                                ui.text(&item.sublabel)
                                    .text_size(11)
                                    .tabular_nums(true)
                                    .text_color(palette.text_tertiary);
                            }
                        });
                        if resp.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                            next_hovered_idx = Some(idx);
                        }
                        if resp.clicked() {
                            chosen_action = Some(item.action.clone());
                        }
                    }
                    if next_hovered_idx != app.quick_jump_hovered_idx {
                        if let Some(idx) = next_hovered_idx {
                            app.quick_jump_selected_idx = idx;
                        }
                        app.quick_jump_hovered_idx = next_hovered_idx;
                    }
                });

                ui.row().w_fill().h(1).bg(t.border);
                ui.row().w_fill().px(4).pt(2).children(|ui| {
                    ui.text(cpui::t!("quick-jump-hint"))
                        .text_size(11)
                        .text_color(palette.text_tertiary);
                });
            });
        });

    if let Some(action) = chosen_action {
        execute_quick_jump_action(app, action);
        ui.close_dialog("quick-jump");
    }
}

fn render_create_template_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let mut should_create = false;
    let mut should_close = false;

    ui.dialog("create-template")
        .title(cpui::t!("create-template"))
        .children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.text(cpui::t!("template-name")).text_sm().font_medium();
                if ui
                    .text_input(&mut app.create_template_name)
                    .placeholder(cpui::t!("template-name-placeholder"))
                    .autofocus()
                    .w_fill()
                    .submitted()
                {
                    should_create = true;
                }
                if let Some(err) = &app.create_template_error {
                    let danger = ui.theme().danger;
                    ui.text(err).text_sm().text_color(danger);
                }
                ui.row().w_fill().justify_end().gap(8).pt(4).children(|ui| {
                    if ui.button(cpui::t!("cancel")).outline().clicked() {
                        should_close = true;
                    }
                    if ui.button(cpui::t!("create")).primary().clicked() {
                        should_create = true;
                    }
                });
            });
        });

    if should_create {
        let name = app.create_template_name.clone();
        match app.create_template_now(&name) {
            Ok(_) => {
                app.create_template_error = None;
                should_close = true;
            }
            Err(err) => {
                app.create_template_error = Some(err);
            }
        }
    }
    if should_close {
        ui.close_dialog("create-template");
    }
}

fn render_rename_template_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let mut should_rename = false;
    let mut should_close = false;

    ui.dialog("rename-template")
        .title(cpui::t!("rename-template"))
        .children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.text(cpui::t!("template-name")).text_sm().font_medium();
                if ui
                    .text_input(&mut app.rename_template_name)
                    .placeholder(cpui::t!("template-name-placeholder"))
                    .autofocus()
                    .w_fill()
                    .submitted()
                {
                    should_rename = true;
                }
                if let Some(err) = &app.rename_template_error {
                    let danger = ui.theme().danger;
                    ui.text(err).text_sm().text_color(danger);
                }
                ui.row().w_fill().justify_end().gap(8).pt(4).children(|ui| {
                    if ui.button(cpui::t!("cancel")).outline().clicked() {
                        should_close = true;
                    }
                    if ui.button(cpui::t!("rename")).primary().clicked() {
                        should_rename = true;
                    }
                });
            });
        });

    if should_rename {
        if let Some(id) = app.rename_template_id.clone() {
            let name = app.rename_template_name.clone();
            match app.rename_template_now(&id, &name) {
                Ok(()) => {
                    app.rename_template_error = None;
                    app.rename_template_id = None;
                    should_close = true;
                }
                Err(err) => {
                    app.rename_template_error = Some(err);
                }
            }
        } else {
            should_close = true;
        }
    }
    if should_close {
        ui.close_dialog("rename-template");
    }
}

fn render_delete_template_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some((id, display_name)) = app.delete_template_target.clone() else {
        return;
    };
    let confirmed = ui
        .alert_dialog("delete-template", cpui::t!("delete-template-title"))
        .description(cpui::t!(
            "delete-template-body",
            name = display_name.as_str()
        ))
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("delete"))
        .danger()
        .confirmed();
    if confirmed {
        app.delete_template_target = None;
        let _ = app.delete_template_now(&id);
    }
}

fn render_delete_mcp_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(entry_name) = app.delete_mcp_name.clone() else {
        return;
    };
    let doc_name = app
        .active_doc()
        .map(|d| d.display_name.clone())
        .unwrap_or_default();
    let confirmed = ui
        .alert_dialog("delete-mcp", cpui::t!("delete-mcp-title"))
        .description(cpui::t!(
            "delete-mcp-body",
            name = entry_name.as_str(),
            doc = doc_name.as_str()
        ))
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("delete"))
        .danger()
        .confirmed();
    if confirmed {
        app.delete_mcp_name = None;
        let _ = app.delete_mcp_entry_now(&entry_name);
    }
}

fn render_paste_json_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let mut should_import: Option<Vec<McpEntry>> = None;
    let mut should_close = false;

    ui.dialog("paste-json")
        .title(cpui::t!("paste-json-title"))
        .children(|ui| {
            let t = ui.theme();
            let palette = crate::theme::semantic_colors(t.is_dark());
            ui.column().w_fill().gap(10).children(|ui| {
                ui.text(cpui::t!("paste-json-hint")).text_sm().muted();
                if ui
                    .textarea(&mut app.paste_json_raw)
                    .placeholder(cpui::t!("paste-json-placeholder"))
                    .multiline(8)
                    .mono()
                    .no_wrap()
                    .autofocus()
                    .w_fill()
                    .changed()
                {
                    app.paste_json_error = None;
                }

                let trimmed = app.paste_json_raw.trim();
                let parsed = if trimmed.is_empty() {
                    None
                } else {
                    Some(parse_pasted_mcp_snippet(trimmed))
                };

                let mut can_import = false;
                let mut ready_entries: Option<Vec<McpEntry>> = None;

                match parsed {
                    None => {}
                    Some(Err(err)) => {
                        ui.text(cpui::t!("paste-json-invalid", message = err.as_str()))
                            .text_sm()
                            .text_color(t.danger);
                    }
                    Some(Ok(entries)) => {
                        let needs_bare_name = entries.len() == 1 && entries[0].name.is_empty();
                        if needs_bare_name {
                            ui.column().gap(4).w_fill().children(|ui| {
                                ui.text(cpui::t!("field-name")).text_sm().font_medium();
                                ui.text_input(&mut app.paste_json_bare_name)
                                    .placeholder("server-name")
                                    .w_fill();
                                let bare_name = app.paste_json_bare_name.trim();
                                if bare_name.is_empty() {
                                    ui.text(cpui::t!("field-name-required"))
                                        .text_sm()
                                        .text_color(palette.text_tertiary);
                                } else {
                                    let mut named = entries;
                                    named[0].name = bare_name.to_string();
                                    can_import = true;
                                    ready_entries = Some(named);
                                }
                            });
                        } else {
                            let names = entries
                                .iter()
                                .map(|entry| entry.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            ui.row().gap(8).items_center().w_fill().children(|ui| {
                                ui.column().size(6, 6).rounded_full().bg(palette.status_ok);
                                ui.text(cpui::t!("entries-count", count = entries.len()))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .text_color(palette.status_ok);
                                ui.text(&names).text_sm().mono().muted().truncate();
                            });
                            can_import = true;
                            ready_entries = Some(entries);
                        }
                    }
                }

                if let Some(err) = &app.paste_json_error {
                    ui.text(err).text_sm().text_color(t.danger);
                }

                ui.row().w_fill().justify_end().gap(8).pt(4).children(|ui| {
                    if ui.button(cpui::t!("cancel")).outline().clicked() {
                        should_close = true;
                    }
                    if ui
                        .button(cpui::t!("import"))
                        .primary()
                        .disabled(!can_import)
                        .clicked()
                    {
                        should_import = ready_entries;
                    }
                });
            });
        });

    if let Some(entries) = should_import {
        match app.import_pasted_entries(entries) {
            Ok(_) => {
                app.paste_json_raw.clear();
                app.paste_json_bare_name.clear();
                app.paste_json_error = None;
                should_close = true;
            }
            Err(err) => {
                app.paste_json_error = Some(err);
            }
        }
    }
    if should_close {
        ui.close_dialog("paste-json");
    }
}

#[cfg(test)]
mod tests {
    use mcp_core::domain::Transport;

    use super::*;

    #[test]
    fn paste_snippet_accepts_mcp_servers_wrapper_vscode_servers_and_single_server_object() {
        let wrapped = r#"{ "mcpServers": { "fs": { "command": "npx", "args": ["-y", "pkg"] } } }"#;
        let wrapped_parsed = parse_pasted_mcp_snippet(wrapped).unwrap();
        assert_eq!(wrapped_parsed.len(), 1);
        assert_eq!(wrapped_parsed[0].name, "fs");
        assert_eq!(wrapped_parsed[0].transport, Transport::Stdio);
        assert_eq!(wrapped_parsed[0].command.as_deref(), Some("npx"));

        let vscode = r#"{ "servers": { "ctx": { "url": "https://a/mcp" } } }"#;
        let vscode_parsed = parse_pasted_mcp_snippet(vscode).unwrap();
        assert_eq!(vscode_parsed.len(), 1);
        assert_eq!(vscode_parsed[0].name, "ctx");
        assert_eq!(vscode_parsed[0].transport, Transport::Http);
        assert_eq!(vscode_parsed[0].url.as_deref(), Some("https://a/mcp"));

        let bare = r#"{ "command": "uvx", "args": ["mcp-server-git"] }"#;
        let parsed = parse_pasted_mcp_snippet(bare).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "");
        assert_eq!(parsed[0].command.as_deref(), Some("uvx"));

        let bare_http = r#"{ "url": "https://b.example/mcp" }"#;
        let parsed_http = parse_pasted_mcp_snippet(bare_http).unwrap();
        assert_eq!(parsed_http.len(), 1);
        assert_eq!(parsed_http[0].name, "");
        assert_eq!(parsed_http[0].transport, Transport::Http);
        assert_eq!(parsed_http[0].url.as_deref(), Some("https://b.example/mcp"));
    }

    #[test]
    fn paste_snippet_accepts_jsonc_comments_and_trailing_commas() {
        let jsonc = r#"{
            // comment
            "mcpServers": {
                "alpha": {
                    "command": "npx",
                    "args": ["-y", "demo",], /* trailing comma */
                },
            },
        }"#;
        let parsed = parse_pasted_mcp_snippet(jsonc).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "alpha");
        assert_eq!(
            parsed[0].args.as_deref(),
            Some(&["-y".into(), "demo".into()][..])
        );
    }

    #[test]
    fn paste_snippet_rejects_invalid_and_empty_inputs() {
        assert!(parse_pasted_mcp_snippet("").is_err());
        assert!(parse_pasted_mcp_snippet("not json").is_err());
        assert!(parse_pasted_mcp_snippet("[]").is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "foo": "bar" }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "mcpServers": {} }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "servers": {} }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "command": 123 }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "command": "   " }"#).is_err());
    }

    #[test]
    fn paste_snippet_accepts_bare_http_url_and_server_url_keys() {
        let bare_server_url = r#"{ "serverUrl": "https://ws.example/mcp" }"#;
        let parsed = parse_pasted_mcp_snippet(bare_server_url).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].transport, Transport::Http);
        assert_eq!(parsed[0].url.as_deref(), Some("https://ws.example/mcp"));

        let bare_http_url = r#"{ "httpUrl": "https://g.example/mcp" }"#;
        let parsed_http = parse_pasted_mcp_snippet(bare_http_url).unwrap();
        assert_eq!(parsed_http.len(), 1);
        assert_eq!(parsed_http[0].transport, Transport::Http);
        assert_eq!(parsed_http[0].url.as_deref(), Some("https://g.example/mcp"));
        assert!(!parsed_http[0].extras.contains_key("httpUrl"));
    }

    #[test]
    fn paste_snippet_promotes_http_url_in_wrapped_objects_without_leaking_extras() {
        let wrapped = r#"{ "mcpServers": { "g": { "httpUrl": "https://g.example/mcp" } } }"#;
        let parsed = parse_pasted_mcp_snippet(wrapped).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "g");
        assert_eq!(parsed[0].transport, Transport::Http);
        assert_eq!(parsed[0].url.as_deref(), Some("https://g.example/mcp"));
        assert!(!parsed[0].extras.contains_key("httpUrl"));

        let vscode =
            r#"{ "servers": { "vg": { "httpUrl": "https://vg.example/mcp", "command": null } } }"#;
        let parsed_vs = parse_pasted_mcp_snippet(vscode).unwrap();
        assert_eq!(parsed_vs.len(), 1);
        assert_eq!(parsed_vs[0].name, "vg");
        assert_eq!(parsed_vs[0].transport, Transport::Http);
        assert_eq!(parsed_vs[0].url.as_deref(), Some("https://vg.example/mcp"));
        assert!(!parsed_vs[0].extras.contains_key("httpUrl"));

        // Preserve explicit url when both url and httpUrl are present.
        let both = r#"{ "mcpServers": { "dual": { "url": "https://sse.example/sse", "httpUrl": "https://http.example/mcp" } } }"#;
        let parsed_both = parse_pasted_mcp_snippet(both).unwrap();
        assert_eq!(
            parsed_both[0].url.as_deref(),
            Some("https://sse.example/sse")
        );
        assert!(parsed_both[0].extras.contains_key("httpUrl"));
    }

    #[test]
    fn paste_snippet_rejects_blank_or_empty_entries_in_wrapped_maps() {
        assert!(
            parse_pasted_mcp_snippet(r#"{ "mcpServers": { "bad": { "command": "   " } } }"#)
                .is_err()
        );
        assert!(parse_pasted_mcp_snippet(r#"{ "mcpServers": { "empty": {} } }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "servers": { "bad": { "url": "   " } } }"#).is_err());
        assert!(parse_pasted_mcp_snippet(r#"{ "servers": { "empty": {} } }"#).is_err());
        assert!(
            parse_pasted_mcp_snippet(r#"{ "mcpServers": { "bad_http": { "httpUrl": " " } } }"#)
                .is_err()
        );
        assert!(
            parse_pasted_mcp_snippet(r#"{ "mcpServers": { "bad_type": { "httpUrl": 42 } } }"#)
                .is_err()
        );
    }

    #[test]
    fn quick_jump_filters_workflows_agents_templates_and_servers() {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use cpui::accesskit::Role;
        use cpui_test::Harness;
        use mcp_core::adapters::AgentAdapter;
        use mcp_core::adapters::template_format::TemplateAdapter;
        use mcp_core::template_store;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let data_root: PathBuf =
            std::env::temp_dir().join(format!("mcp-quick-jump-test-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_root);
        mcp_core::paths::ensure_data_layout_at(&data_root).unwrap();

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let tpl = template_store::create_template(&data_root, "CoreStack").unwrap();
        TemplateAdapter::new(data_root.clone(), tpl.id.clone())
            .upsert_entry(&McpEntry {
                name: "playwright-mcp".into(),
                transport: Transport::Stdio,
                command: Some("npx".into()),
                args: None,
                url: None,
                headers: None,
                env: None,
                extras: Default::default(),
            })
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.refresh_quick_jump_index();

        let all = build_quick_jump_items(
            &app.docs,
            app.active_doc(),
            &app.doc_entries,
            &app.quick_jump_server_index,
            "",
        );
        assert!(
            all.iter()
                .filter(|i| i.group == QuickJumpGroup::Workflow)
                .count()
                == 3
        );
        assert!(
            all.iter()
                .filter(|i| i.group == QuickJumpGroup::Agent)
                .count()
                == 13
        );
        assert!(
            all.iter()
                .any(|i| i.group == QuickJumpGroup::Template && i.label == "CoreStack")
        );
        assert!(
            all.iter()
                .any(|i| i.group == QuickJumpGroup::Server && i.label == "playwright-mcp")
        );

        let filtered = build_quick_jump_items(
            &app.docs,
            app.active_doc(),
            &app.doc_entries,
            &app.quick_jump_server_index,
            "playwright",
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].label, "playwright-mcp");

        // Open dialog via Ctrl/Cmd+K shortcut and verify grouped labels & keyboard navigation.
        let mut harness = Harness::new(app);
        harness.frame();
        harness.shortcut(cpui::Shortcut::command('k'));
        harness.frame();
        assert!(harness.find(Role::Label, "WORKFLOWS").is_some());
        assert!(harness.find(Role::Label, "playwright-mcp").is_some());
        assert!(
            harness
                .all(Role::Label)
                .into_iter()
                .any(|el| el.name() == Some("CoreStack"))
        );
        assert_eq!(harness.app.quick_jump_selected_idx, 0);
        // Hovering row 0 does not snap keyboard navigation back on steady-state frames.
        let sync_row = harness
            .all(Role::Label)
            .into_iter()
            .find(|el| el.name() == Some("Sync Workbench"))
            .expect("Sync Workbench row in quick jump");
        harness.move_to(sync_row.center());
        assert_eq!(harness.app.quick_jump_hovered_idx, Some(0));
        assert_eq!(harness.app.quick_jump_selected_idx, 0);
        harness.key(Key::Down);
        assert_eq!(harness.app.quick_jump_selected_idx, 1);
        harness.frame();
        assert_eq!(
            harness.app.quick_jump_selected_idx, 1,
            "steady-state hover on row 0 must not reset keyboard selection"
        );
        harness.key(Key::Enter);
        assert_eq!(harness.app.nav, Some(NavTarget::GitBackup));

        // Direct server action opens the document and selects the entry in inspector.
        execute_quick_jump_action(&mut harness.app, filtered[0].action.clone());
        assert_eq!(
            harness.app.nav,
            Some(NavTarget::Document {
                kind: DocKind::Template,
                id: tpl.id,
            })
        );
        assert_eq!(
            harness.app.selected_entry_name.as_deref(),
            Some("playwright-mcp")
        );
        assert!(harness.app.inspector_open);

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn dialogs_fit_inner_controls_within_dialog_bounds() {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use cpui::accesskit::Role;
        use cpui_test::Harness;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let data_root: PathBuf =
            std::env::temp_dir().join(format!("mcp-dialog-bounds-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_root);
        mcp_core::paths::ensure_data_layout_at(&data_root).unwrap();

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.paste_json_open = true;

        let mut harness = Harness::new(app);
        harness.resize(1180.0, 760.0);
        harness.frame();

        let dialog = harness
            .all(Role::Dialog)
            .into_iter()
            .next()
            .expect("paste-json dialog");
        let dialog_rect = dialog.rect();
        let textarea = harness
            .all(Role::MultilineTextInput)
            .into_iter()
            .next()
            .expect("paste-json textarea");
        let import_btn = harness
            .find(Role::Button, "Import")
            .expect("paste-json Import button");

        assert!(
            textarea.rect().right() <= dialog_rect.right() - 16.0,
            "textarea right ({}) overflows dialog right ({})",
            textarea.rect().right(),
            dialog_rect.right()
        );
        assert!(
            import_btn.rect().right() <= dialog_rect.right() - 16.0,
            "Import button right ({}) overflows dialog right ({})",
            import_btn.rect().right(),
            dialog_rect.right()
        );

        // Quick-jump input must also stay within dialog padding bounds.
        harness.key(Key::Escape);
        harness.frame();
        harness.app.quick_jump_open = true;
        harness.frame();
        harness.frame();

        let qj_dialog = harness
            .all(Role::Dialog)
            .into_iter()
            .next()
            .expect("quick-jump dialog");
        let qj_input = harness
            .all(Role::TextInput)
            .into_iter()
            .next()
            .expect("quick-jump input");
        assert!(
            qj_input.rect().right() <= qj_dialog.rect().right() - 16.0,
            "quick-jump input right ({}) overflows dialog right ({})",
            qj_input.rect().right(),
            qj_dialog.rect().right()
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn quick_jump_matches_settings_for_update_query() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let items = build_quick_jump_items(&[], None, &[], &[], "update");
        assert!(
            items
                .iter()
                .any(|item| item.action == QuickJumpAction::Nav(NavTarget::Settings)),
            "expected 'update' query to match Settings workflow; got {items:?}"
        );
    }
}
