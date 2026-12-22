use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use cpui::{Align, Color, IconName, Sort, TableColumn, Ui};
use mcp_core::domain::{DocKind, DocRef, McpEntry, Transport};
use mcp_core::platform;
use mcp_core::runtime_ops::ProbeStatus;

use crate::app::{McpManagerApp, ProbeEntryState, ToastTone, ViewMode, doc_key};
use crate::syntax::{self, TokenKind};
use crate::theme::{SemanticPalette, semantic_colors};

const HEADER_HEIGHT: f32 = 52.0;
const TOOLBAR_HEIGHT: f32 = 40.0;
const STATUS_BAR_HEIGHT: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HealthDot {
    Ok,
    Err,
    Idle,
    Spinning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HealthDisplay {
    pub dot: HealthDot,
    pub text: String,
}

pub fn format_badge_label(format_id: &str) -> &'static str {
    match format_id {
        "dsh-cordis-patch-yaml" => "YAML",
        "codex-config-toml" => "TOML",
        "cursor-mcp-json" | "vscode-mcp-json" => "JSONC",
        _ => "JSON",
    }
}

pub fn entry_target(entry: &McpEntry) -> String {
    match entry.transport {
        Transport::Stdio => {
            let mut parts = Vec::new();
            if let Some(cmd) = &entry.command
                && !cmd.is_empty()
            {
                parts.push(cmd.as_str());
            }
            if let Some(args) = &entry.args {
                for arg in args {
                    parts.push(arg.as_str());
                }
            }
            if parts.is_empty() {
                cpui::t!("em-dash").to_string()
            } else {
                parts.join(" ")
            }
        }
        Transport::Http | Transport::Sse => entry
            .url
            .clone()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| cpui::t!("em-dash").to_string()),
        Transport::Other => entry
            .command
            .clone()
            .or_else(|| entry.url.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| cpui::t!("em-dash").to_string()),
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

pub(crate) fn format_health_cell(state: Option<&ProbeEntryState>) -> HealthDisplay {
    match state {
        None => HealthDisplay {
            dot: HealthDot::Idle,
            text: cpui::t!("status-untested").to_string(),
        },
        Some(ProbeEntryState::Testing { .. }) => HealthDisplay {
            dot: HealthDot::Spinning,
            text: cpui::t!("status-testing").to_string(),
        },
        Some(ProbeEntryState::Finished(res)) => match res.status {
            ProbeStatus::Connected => HealthDisplay {
                dot: HealthDot::Ok,
                text: format!("{}ms · {}", res.latency_ms, res.tools.len()),
            },
            ProbeStatus::TimedOut => HealthDisplay {
                dot: HealthDot::Err,
                text: cpui::t!("status-timeout").to_string(),
            },
            ProbeStatus::Unsupported => HealthDisplay {
                dot: HealthDot::Idle,
                text: cpui::t!("status-unsupported").to_string(),
            },
            ProbeStatus::Failed => HealthDisplay {
                dot: HealthDot::Err,
                text: match res.http_status {
                    Some(code) => format!("HTTP {code}"),
                    None => cpui::t!("status-failed").to_string(),
                },
            },
        },
    }
}

fn health_sort_key(state: Option<&ProbeEntryState>) -> (u8, u64) {
    match state {
        Some(ProbeEntryState::Finished(res)) => match res.status {
            ProbeStatus::Connected => (0, res.latency_ms),
            ProbeStatus::Failed => (2, res.latency_ms),
            ProbeStatus::TimedOut => (3, res.latency_ms),
            ProbeStatus::Unsupported => (4, res.latency_ms),
        },
        Some(ProbeEntryState::Testing { .. }) => (1, 0),
        None => (5, u64::MAX),
    }
}

fn transport_sort_rank(transport: Transport) -> u8 {
    match transport {
        Transport::Stdio => 0,
        Transport::Http => 1,
        Transport::Sse => 2,
        Transport::Other => 3,
    }
}

pub fn filter_and_sort_entries(
    entries: &[McpEntry],
    filter: &str,
    sort: Option<Sort>,
    doc_key: &str,
    probe_states: &HashMap<(String, String), ProbeEntryState>,
) -> Vec<usize> {
    let q = filter.trim().to_ascii_lowercase();
    let mut indices: Vec<usize> =
        entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                if q.is_empty() {
                    return true;
                }
                if entry.name.to_ascii_lowercase().contains(&q) {
                    return true;
                }
                if entry
                    .command
                    .as_deref()
                    .is_some_and(|cmd| cmd.to_ascii_lowercase().contains(&q))
                {
                    return true;
                }
                if entry.args.as_ref().is_some_and(|args| {
                    args.iter().any(|arg| arg.to_ascii_lowercase().contains(&q))
                }) {
                    return true;
                }
                entry
                    .url
                    .as_deref()
                    .is_some_and(|url| url.to_ascii_lowercase().contains(&q))
            })
            .map(|(idx, _)| idx)
            .collect();

    if let Some(sort) = sort {
        indices.sort_by(|&ia, &ib| {
            let a = &entries[ia];
            let b = &entries[ib];
            let cmp = match sort.column {
                0 => a
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
                1 => transport_sort_rank(a.transport)
                    .cmp(&transport_sort_rank(b.transport))
                    .then_with(|| a.name.cmp(&b.name)),
                2 => entry_target(a)
                    .to_ascii_lowercase()
                    .cmp(&entry_target(b).to_ascii_lowercase())
                    .then_with(|| a.name.cmp(&b.name)),
                3 => {
                    let ka = probe_states.get(&(doc_key.to_string(), a.name.clone()));
                    let kb = probe_states.get(&(doc_key.to_string(), b.name.clone()));
                    health_sort_key(ka)
                        .cmp(&health_sort_key(kb))
                        .then_with(|| a.name.cmp(&b.name))
                }
                _ => Ordering::Equal,
            };
            sort.order(cmp)
        });
    }

    indices
}

fn token_highlight_fill(token: TokenKind, dark: bool) -> Option<Color> {
    // cpui 0.4.3's TextInput::highlight paints a background rect behind foreground text.
    // Keep fills translucent so token colors remain legible without obscuring glyphs.
    let alpha = match (dark, token) {
        (_, TokenKind::Punctuation) => return None,
        (false, TokenKind::Key) => 0.08,
        (false, TokenKind::String) => 0.12,
        (false, TokenKind::Number) => 0.12,
        (false, TokenKind::Keyword) => 0.12,
        (false, TokenKind::Comment) => 0.10,
        (true, TokenKind::Key) => 0.10,
        (true, TokenKind::String) => 0.16,
        (true, TokenKind::Number) => 0.16,
        (true, TokenKind::Keyword) => 0.16,
        (true, TokenKind::Comment) => 0.14,
    };
    Some(syntax::token_color(token, dark).alpha(alpha))
}

pub fn render_document_workspace(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);

    let Some(doc) = app.active_doc().cloned() else {
        ui.column().fill().center().children(|ui| {
            ui.empty(cpui::t!("empty-select-title"))
                .icon(IconName::Server)
                .description(cpui::t!("empty-select-body"));
        });
        return;
    };

    let current_doc_key = doc_key(doc.kind, &doc.id);
    let is_batch_running = app.batch_probing_doc.as_deref() == Some(current_doc_key.as_str());

    let mut action_test_all = false;
    let mut action_cancel_batch = false;
    let mut action_add_server = false;
    let mut action_create_config = false;
    let mut action_open_paste_json = false;
    let mut action_reveal_file = false;
    let mut action_rename_template = false;
    let mut action_delete_template = false;
    let mut action_save_source = false;
    let mut action_revert_source = false;
    let mut action_switch_to_source = false;

    ui.column().fill().bg(t.background).children(|ui| {
        // 52px architectural header with 1px bottom hairline.
        render_header(
            app,
            ui,
            &doc,
            is_dark,
            palette,
            is_batch_running,
            &mut action_test_all,
            &mut action_cancel_batch,
            &mut action_add_server,
            &mut action_rename_template,
            &mut action_delete_template,
        );
        ui.row().w_fill().h(1).bg(t.border);

        match app.view_mode {
            ViewMode::Form => {
                if !doc.present && app.doc_entries.is_empty() && !app.inspector_open {
                    render_missing_config_state(
                        ui,
                        &doc,
                        &mut action_create_config,
                        &mut action_add_server,
                    );
                } else {
                    render_filter_toolbar(
                        app,
                        ui,
                        &doc,
                        &mut action_open_paste_json,
                        &mut action_reveal_file,
                    );
                    ui.row().w_fill().h(1).bg(t.border);

                    if let Some(err) = app.doc_error.clone() {
                        ui.column().fill().p(16).gap(12).children(|ui| {
                            ui.alert(err).danger();
                            ui.row().gap(8).children(|ui| {
                                if ui
                                    .button(cpui::t!("source"))
                                    .outline()
                                    .small()
                                    .icon(IconName::FileCode)
                                    .clicked()
                                {
                                    action_switch_to_source = true;
                                }
                            });
                        });
                    } else {
                        render_servers_body(
                            app,
                            ui,
                            &current_doc_key,
                            palette,
                            &mut action_add_server,
                            &mut action_open_paste_json,
                        );
                    }
                }
            }
            ViewMode::Source => {
                render_source_editor(
                    app,
                    ui,
                    &doc,
                    is_dark,
                    palette,
                    &mut action_save_source,
                    &mut action_revert_source,
                );
            }
        }
    });

    if action_rename_template {
        app.request_rename_template(doc.id.clone(), doc.display_name.clone());
    }
    if action_delete_template {
        app.request_delete_template(doc.id.clone(), doc.display_name.clone());
    }
    if action_cancel_batch {
        app.cancel_probe_batch();
    } else if action_test_all {
        let entries = app.doc_entries.clone();
        app.begin_probe_batch(current_doc_key, entries);
    }
    if action_add_server {
        app.open_add_server_draft();
    }
    if action_create_config {
        let _ = app.create_active_config_file();
    }
    if action_open_paste_json {
        app.paste_json_open = true;
    }
    if action_reveal_file && let Err(err) = platform::reveal_in_file_manager(Path::new(&doc.path)) {
        app.push_toast(ToastTone::Danger, err.to_string(), None);
    }
    if action_save_source {
        let _ = app.save_active_source();
    }
    if action_revert_source {
        app.revert_active_source();
    }
    if action_switch_to_source {
        app.view_mode = ViewMode::Source;
    }
}

#[allow(clippy::too_many_arguments)]
fn render_header(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    doc: &DocRef,
    is_dark: bool,
    palette: SemanticPalette,
    is_batch_running: bool,
    action_test_all: &mut bool,
    action_cancel_batch: &mut bool,
    action_add_server: &mut bool,
    action_rename_template: &mut bool,
    action_delete_template: &mut bool,
) {
    let t = ui.theme();
    let logo = if doc.kind == DocKind::Agent {
        app.brand_for_agent(&doc.id)
            .and_then(|brand| app.logos.for_brand(brand, is_dark))
            .cloned()
    } else {
        None
    };

    ui.row()
        .w_fill()
        .h(HEADER_HEIGHT)
        .px(16)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.row().fill().gap(10).items_center().children(|ui| {
                if let Some(bitmap) = logo {
                    ui.image(&bitmap).size(20, 20);
                } else {
                    ui.icon(IconName::FileCode)
                        .size(18)
                        .text_color(t.muted_foreground);
                }

                ui.column().fill().gap(1).children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(&doc.display_name)
                            .text_size(14)
                            .font_semibold()
                            .truncate();
                        ui.row()
                            .px(5)
                            .py(1)
                            .bg(palette.row_hover)
                            .rounded_sm()
                            .children(|ui| {
                                ui.text(format_badge_label(&doc.format_id))
                                    .text_size(10)
                                    .mono()
                                    .text_color(palette.text_tertiary);
                            });
                        if doc.shared_file {
                            ui.text(cpui::t!("shared-config"))
                                .text_size(11)
                                .text_color(palette.text_tertiary)
                                .truncate();
                        }
                        if doc.kind == DocKind::Template {
                            if ui
                                .button(cpui::t!("rename"))
                                .ghost()
                                .small()
                                .icon(IconName::Edit)
                                .icon_only()
                                .tooltip(cpui::t!("rename-template"))
                                .aria_label(cpui::t!("rename-template"))
                                .clicked()
                            {
                                *action_rename_template = true;
                            }
                            if ui
                                .button(cpui::t!("delete"))
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .icon_only()
                                .tooltip(cpui::t!("delete-template-title"))
                                .aria_label(cpui::t!("delete-template-title"))
                                .clicked()
                            {
                                *action_delete_template = true;
                            }
                        }
                    });
                    ui.text(&doc.path)
                        .text_size(11)
                        .mono()
                        .text_color(palette.text_tertiary)
                        .truncate();
                });
            });

            ui.row().gap(8).items_center().children(|ui| {
                ui.segmented(&mut app.view_mode)
                    .small()
                    .aria_label(cpui::t!("servers"))
                    .children(|group| {
                        group.item(ViewMode::Form, cpui::t!("servers"));
                        group.item(ViewMode::Source, cpui::t!("source"));
                    });

                if is_batch_running {
                    if ui
                        .button(cpui::t!("cancel-tests"))
                        .outline()
                        .small()
                        .icon(IconName::Stop)
                        .clicked()
                    {
                        *action_cancel_batch = true;
                    }
                } else {
                    let disabled = !doc.present || app.doc_entries.is_empty();
                    if ui
                        .button(cpui::t!("test-all"))
                        .outline()
                        .small()
                        .icon(IconName::Play)
                        .disabled(disabled)
                        .clicked()
                    {
                        *action_test_all = true;
                    }
                }

                if ui
                    .button(cpui::t!("add-server"))
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .clicked()
                {
                    *action_add_server = true;
                }
            });
        });
}

fn render_filter_toolbar(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    doc: &DocRef,
    action_open_paste_json: &mut bool,
    action_reveal_file: &mut bool,
) {
    ui.row()
        .w_fill()
        .h(TOOLBAR_HEIGHT)
        .px(12)
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut app.filter_text)
                .small()
                .icon(IconName::Search)
                .clearable()
                .placeholder(cpui::t!("filter-placeholder"))
                .w(260);

            ui.spacer();

            if ui
                .button(cpui::t!("paste-json"))
                .ghost()
                .small()
                .icon(IconName::Clipboard)
                .clicked()
            {
                *action_open_paste_json = true;
            }

            if ui
                .button(cpui::t!("reveal-file"))
                .ghost()
                .small()
                .icon(IconName::FolderOpen)
                .disabled(!doc.present)
                .clicked()
            {
                *action_reveal_file = true;
            }
        });
}

fn render_missing_config_state(
    ui: &mut Ui<'_>,
    doc: &DocRef,
    action_create_config: &mut bool,
    action_add_server: &mut bool,
) {
    let t = ui.theme();
    let palette = semantic_colors(t.is_dark());
    ui.column().fill().center().children(|ui| {
        ui.empty(cpui::t!("missing-config"))
            .icon(IconName::FileCode)
            .description(cpui::t!("missing-config-hint"))
            .children(|ui| {
                ui.column().items_center().gap(12).children(|ui| {
                    ui.text(&doc.path)
                        .text_sm()
                        .mono()
                        .text_color(palette.text_tertiary);
                    ui.row().gap(8).children(|ui| {
                        if ui
                            .button(cpui::t!("create-config"))
                            .outline()
                            .icon(IconName::File)
                            .clicked()
                        {
                            *action_create_config = true;
                        }
                        if ui
                            .button(cpui::t!("add-server"))
                            .primary()
                            .icon(IconName::Plus)
                            .clicked()
                        {
                            *action_add_server = true;
                        }
                    });
                });
            });
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TableSelectionEvent {
    Unchanged,
    Selected(String),
    Deselected,
}

pub(crate) fn apply_table_selection(
    selected_entry_name: &mut Option<String>,
    inspector_open: &mut bool,
    inspector_creating: &mut bool,
    next_selected: Option<String>,
) {
    match next_selected {
        Some(name) => {
            *selected_entry_name = Some(name);
            *inspector_open = true;
            *inspector_creating = false;
        }
        None => {
            *selected_entry_name = None;
            *inspector_open = false;
            *inspector_creating = false;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_servers_body(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    current_doc_key: &str,
    palette: SemanticPalette,
    action_add_server: &mut bool,
    action_open_paste_json: &mut bool,
) {
    if app.inspector_open {
        let width_before = app.config.inspector_width;
        let mut inspector_width = width_before;
        let mut selection_event = TableSelectionEvent::Unchanged;

        ui.resizable(&mut inspector_width)
            .size_second()
            .min(290.0)
            .max(520.0)
            .min_rest(400.0)
            .first(|ui| {
                selection_event = render_table_pane(
                    ui,
                    &app.doc_entries,
                    &app.filter_text,
                    current_doc_key,
                    &app.probe_states,
                    &mut app.table_sort,
                    &mut app.table_column_widths,
                    app.selected_entry_name.as_deref(),
                    palette,
                    action_add_server,
                    action_open_paste_json,
                );
            })
            .second(|ui| {
                crate::views::inspector::render_inspector(app, ui);
            });

        app.config.inspector_width = inspector_width;
        let pointer_down = ui.input().down;
        app.record_inspector_width_change(width_before, pointer_down);

        match selection_event {
            TableSelectionEvent::Unchanged => {}
            TableSelectionEvent::Selected(name) => {
                app.open_entry_in_inspector(&name);
            }
            TableSelectionEvent::Deselected => {
                app.close_inspector();
            }
        }
    } else {
        let selection_event = render_table_pane(
            ui,
            &app.doc_entries,
            &app.filter_text,
            current_doc_key,
            &app.probe_states,
            &mut app.table_sort,
            &mut app.table_column_widths,
            app.selected_entry_name.as_deref(),
            palette,
            action_add_server,
            action_open_paste_json,
        );
        match selection_event {
            TableSelectionEvent::Unchanged => {}
            TableSelectionEvent::Selected(name) => {
                app.open_entry_in_inspector(&name);
            }
            TableSelectionEvent::Deselected => {
                app.close_inspector();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table_pane(
    ui: &mut Ui<'_>,
    entries: &[McpEntry],
    filter_text: &str,
    current_doc_key: &str,
    probe_states: &HashMap<(String, String), ProbeEntryState>,
    table_sort: &mut Option<Sort>,
    table_column_widths: &mut Vec<f32>,
    selected_entry_name: Option<&str>,
    palette: SemanticPalette,
    action_add_server: &mut bool,
    action_open_paste_json: &mut bool,
) -> TableSelectionEvent {
    if entries.is_empty() {
        ui.column().fill().center().children(|ui| {
            ui.empty(cpui::t!("no-servers"))
                .icon(IconName::Server)
                .children(|ui| {
                    ui.row().gap(8).children(|ui| {
                        if ui
                            .button(cpui::t!("paste-json"))
                            .outline()
                            .icon(IconName::Clipboard)
                            .clicked()
                        {
                            *action_open_paste_json = true;
                        }
                        if ui
                            .button(cpui::t!("add-server"))
                            .primary()
                            .icon(IconName::Plus)
                            .clicked()
                        {
                            *action_add_server = true;
                        }
                    });
                });
        });
        return TableSelectionEvent::Unchanged;
    }

    let filtered = filter_and_sort_entries(
        entries,
        filter_text,
        *table_sort,
        current_doc_key,
        probe_states,
    );
    if filtered.is_empty() {
        ui.column().fill().center().children(|ui| {
            ui.empty(cpui::t!("no-servers-filtered"))
                .icon(IconName::Search);
        });
        return TableSelectionEvent::Unchanged;
    }

    let t = ui.theme();
    let mut table_theme = t;
    table_theme.radius = 0.0;
    table_theme.muted = palette.row_hover;

    let col_server = cpui::t!("col-server").to_string();
    let col_proto = cpui::t!("col-proto").to_string();
    let col_target = cpui::t!("col-target").to_string();
    let col_health = cpui::t!("col-health").to_string();

    let columns = [
        TableColumn::new(&col_server).w(190).sortable().resizable(),
        TableColumn::new(&col_proto).w(80).sortable().resizable(),
        TableColumn::new(&col_target)
            .w_fill()
            .sortable()
            .resizable(),
        TableColumn::new(&col_health)
            .w(140)
            .align(Align::End)
            .sortable()
            .resizable(),
    ];

    let mut selected_row = selected_entry_name
        .and_then(|name| filtered.iter().position(|&idx| entries[idx].name == name));

    let mut event = TableSelectionEvent::Unchanged;
    ui.column().fill().children(|ui| {
        ui.with_theme(table_theme, |ui| {
            let resp = ui
                .table(&columns, filtered.len())
                .h_fill()
                .row_height(34)
                .selected(&mut selected_row)
                .sort(table_sort)
                .column_widths(table_column_widths)
                .show(|row, visible_idx| {
                    let entry = &entries[filtered[visible_idx]];
                    let probe =
                        probe_states.get(&(current_doc_key.to_string(), entry.name.clone()));
                    let health = format_health_cell(probe);

                    row.text(&entry.name).font_medium().truncate();
                    row.text(transport_label(entry.transport))
                        .mono()
                        .text_sm()
                        .text_color(t.muted_foreground);
                    row.text(entry_target(entry))
                        .mono()
                        .text_sm()
                        .text_color(t.muted_foreground)
                        .truncate();
                    row.cell(|ui| {
                        let (dot_color, text_color) = match health.dot {
                            HealthDot::Ok => (palette.status_ok, palette.status_ok),
                            HealthDot::Err => (palette.status_err, palette.status_err),
                            HealthDot::Idle => (palette.status_idle, palette.text_tertiary),
                            HealthDot::Spinning => (palette.text_tertiary, t.muted_foreground),
                        };
                        ui.row().gap(6).items_center().justify_end().children(|ui| {
                            if health.dot == HealthDot::Spinning {
                                ui.spinner().size(12);
                            } else {
                                ui.column().size(6, 6).rounded_full().bg(dot_color);
                            }
                            ui.text(&health.text)
                                .mono()
                                .text_sm()
                                .tabular_nums(true)
                                .text_color(text_color)
                                .truncate();
                        });
                    });
                });

            if resp.changed() || resp.activated().is_some() {
                if let Some(row_idx) = selected_row
                    && let Some(&entry_idx) = filtered.get(row_idx)
                {
                    event = TableSelectionEvent::Selected(entries[entry_idx].name.clone());
                } else {
                    event = TableSelectionEvent::Deselected;
                }
            }
        });
    });

    event
}

fn render_source_editor(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    doc: &DocRef,
    is_dark: bool,
    palette: SemanticPalette,
    action_save_source: &mut bool,
    action_revert_source: &mut bool,
) {
    let t = ui.theme();
    let lang = syntax::lang_for_format(&doc.format_id);
    app.source_highlights
        .refresh(&doc.format_id, lang, &app.source_buf);

    let is_valid = app.source_highlights.validation.is_ok();
    let line_count = app.source_buf.lines().count().max(1);

    ui.column().fill().children(|ui| {
        ui.column()
            .fill()
            .bg(palette.code_bg)
            .px(12)
            .py(8)
            .children(|ui| {
                let mut editor = ui
                    .textarea(&mut app.source_buf)
                    .w_fill()
                    .h_fill()
                    .mono()
                    .no_wrap()
                    .unframed();
                for span in &app.source_highlights.spans {
                    if let Some(fill) = token_highlight_fill(span.token, is_dark) {
                        editor = editor.highlight(span.range.clone(), fill);
                    }
                }
                if editor.changed() {
                    app.source_dirty = app.source_buf != app.doc_raw;
                }
            });

        ui.row().w_fill().h(1).bg(t.border);
        ui.row()
            .w_fill()
            .h(STATUS_BAR_HEIGHT)
            .px(12)
            .gap(10)
            .items_center()
            .bg(t.background)
            .children(|ui| {
                match &app.source_highlights.validation {
                    Ok(()) => {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.column().size(6, 6).rounded_full().bg(palette.status_ok);
                            ui.text(cpui::t!("valid-source"))
                                .text_sm()
                                .text_color(palette.status_ok);
                        });
                        ui.spacer();
                    }
                    Err(msg) => {
                        ui.row().fill().gap(6).items_center().children(|ui| {
                            ui.column().size(6, 6).rounded_full().bg(palette.status_err);
                            ui.text(cpui::t!("invalid-source", message = msg.as_str()))
                                .text_sm()
                                .text_color(palette.status_err)
                                .truncate();
                        });
                    }
                }

                if app.source_dirty {
                    ui.text(cpui::t!("unsaved-changes"))
                        .text_sm()
                        .text_color(palette.status_warn);
                }

                ui.text(cpui::t!("lines-count", count = line_count))
                    .text_sm()
                    .mono()
                    .tabular_nums(true)
                    .text_color(palette.text_tertiary);

                if ui
                    .button(cpui::t!("revert"))
                    .outline()
                    .small()
                    .icon(IconName::RotateCcw)
                    .disabled(!app.source_dirty)
                    .clicked()
                {
                    *action_revert_source = true;
                }

                let save_disabled = !is_valid
                    || !(app.source_dirty || (!doc.present && !app.source_buf.trim().is_empty()));
                if ui
                    .button(cpui::t!("save"))
                    .primary()
                    .small()
                    .icon(IconName::Save)
                    .disabled(save_disabled)
                    .clicked()
                {
                    *action_save_source = true;
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use cpui::Sort;
    use mcp_core::domain::{McpEntry, Transport};
    use mcp_core::runtime_ops::{DiscoveredTool, ProbeResult, ProbeStatus};

    use super::*;

    fn stdio_entry(name: &str, command: &str, args: &[&str]) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some(command.into()),
            args: Some(args.iter().map(|s| (*s).to_string()).collect()),
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        }
    }

    fn http_entry(name: &str, url: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some(url.into()),
            headers: None,
            env: None,
            extras: Default::default(),
        }
    }

    #[test]
    fn document_filter_matches_name_command_args_and_url_case_insensitively() {
        let entries = vec![
            stdio_entry("filesystem", "npx", &["-y", "server-fs"]),
            stdio_entry("git-tools", "uvx", &["mcp-server-git"]),
            http_entry("remote-docs", "https://Docs.Example.dev/mcp"),
        ];
        let probes = HashMap::new();

        assert_eq!(
            filter_and_sort_entries(&entries, "", None, "agent:cursor", &probes),
            vec![0, 1, 2]
        );
        assert_eq!(
            filter_and_sort_entries(&entries, "GIT", None, "agent:cursor", &probes),
            vec![1]
        );
        assert_eq!(
            filter_and_sort_entries(&entries, "server-fs", None, "agent:cursor", &probes),
            vec![0]
        );
        assert_eq!(
            filter_and_sort_entries(&entries, "example.dev", None, "agent:cursor", &probes),
            vec![2]
        );
        assert!(
            filter_and_sort_entries(&entries, "nope", None, "agent:cursor", &probes).is_empty()
        );
    }

    #[test]
    fn document_sort_orders_by_name_and_health_status() {
        let entries = vec![
            stdio_entry("zeta", "npx", &[]),
            stdio_entry("alpha", "uvx", &[]),
            http_entry("beta", "https://b.example/mcp"),
        ];
        let mut probes = HashMap::new();
        probes.insert(
            ("agent:cursor".into(), "beta".into()),
            ProbeEntryState::Finished(Box::new(ProbeResult {
                entry_name: "beta".into(),
                status: ProbeStatus::Connected,
                latency_ms: 42,
                protocol_version: Some("2025-03-26".into()),
                server_name: None,
                server_version: None,
                tools: vec![DiscoveredTool {
                    name: "t1".into(),
                    description: None,
                    required_params: vec![],
                    all_params: vec![],
                }],
                resources: vec![],
                prompts: vec![],
                http_status: None,
                error_summary: None,
                stderr_log: String::new(),
            })),
        );
        probes.insert(
            ("agent:cursor".into(), "zeta".into()),
            ProbeEntryState::Finished(Box::new(ProbeResult {
                entry_name: "zeta".into(),
                status: ProbeStatus::Failed,
                latency_ms: 15,
                protocol_version: None,
                server_name: None,
                server_version: None,
                tools: vec![],
                resources: vec![],
                prompts: vec![],
                http_status: Some(401),
                error_summary: Some("unauthorized".into()),
                stderr_log: String::new(),
            })),
        );

        let by_name_asc = filter_and_sort_entries(
            &entries,
            "",
            Some(Sort::ascending(0)),
            "agent:cursor",
            &probes,
        );
        assert_eq!(by_name_asc, vec![1, 2, 0]);

        let by_name_desc = filter_and_sort_entries(
            &entries,
            "",
            Some(Sort::descending(0)),
            "agent:cursor",
            &probes,
        );
        assert_eq!(by_name_desc, vec![0, 2, 1]);

        let by_health_asc = filter_and_sort_entries(
            &entries,
            "",
            Some(Sort::ascending(3)),
            "agent:cursor",
            &probes,
        );
        // Connected (beta=2) -> Failed (zeta=0) -> Untested (alpha=1)
        assert_eq!(by_health_asc, vec![2, 0, 1]);
    }

    #[test]
    fn format_badge_and_health_cell_display_precision_inspector_values() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        assert_eq!(format_badge_label("cursor-mcp-json"), "JSONC");
        assert_eq!(format_badge_label("vscode-mcp-json"), "JSONC");
        assert_eq!(format_badge_label("dsh-cordis-patch-yaml"), "YAML");
        assert_eq!(format_badge_label("codex-config-toml"), "TOML");
        assert_eq!(format_badge_label("template-mcp-json"), "JSON");

        assert_eq!(
            format_health_cell(None),
            HealthDisplay {
                dot: HealthDot::Idle,
                text: "Untested".into(),
            }
        );
        assert_eq!(
            format_health_cell(Some(&ProbeEntryState::Testing { batch_id: None })),
            HealthDisplay {
                dot: HealthDot::Spinning,
                text: "Testing…".into(),
            }
        );
        let ok = ProbeEntryState::Finished(Box::new(ProbeResult {
            entry_name: "a".into(),
            status: ProbeStatus::Connected,
            latency_ms: 78,
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: vec![
                DiscoveredTool {
                    name: "t1".into(),
                    description: None,
                    required_params: vec![],
                    all_params: vec![],
                },
                DiscoveredTool {
                    name: "t2".into(),
                    description: None,
                    required_params: vec![],
                    all_params: vec![],
                },
            ],
            resources: vec![],
            prompts: vec![],
            http_status: None,
            error_summary: None,
            stderr_log: String::new(),
        }));
        assert_eq!(format_health_cell(Some(&ok)).text, "78ms · 2");

        let unauthorized = ProbeEntryState::Finished(Box::new(ProbeResult {
            entry_name: "b".into(),
            status: ProbeStatus::Failed,
            latency_ms: 20,
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: vec![],
            resources: vec![],
            prompts: vec![],
            http_status: Some(401),
            error_summary: Some("unauthorized".into()),
            stderr_log: String::new(),
        }));
        assert_eq!(format_health_cell(Some(&unauthorized)).text, "HTTP 401");
    }

    #[test]
    fn token_highlight_fill_is_translucent_and_skips_punctuation() {
        for dark in [false, true] {
            assert!(token_highlight_fill(TokenKind::Punctuation, dark).is_none());
            for kind in [
                TokenKind::Key,
                TokenKind::String,
                TokenKind::Number,
                TokenKind::Keyword,
                TokenKind::Comment,
            ] {
                let color = token_highlight_fill(kind, dark).unwrap();
                assert!(
                    color.a > 0.0 && color.a <= 0.25,
                    "expected translucent tint for {kind:?} (dark={dark}), got alpha={}",
                    color.a
                );
            }
        }
    }

    #[test]
    fn document_workspace_renders_form_source_and_inspector_hook_without_panicking() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use cpui_test::Harness;
        use mcp_core::adapters::AgentAdapter;
        use mcp_core::adapters::template_format::TemplateAdapter;
        use mcp_core::template_store;

        use crate::app::NavTarget;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let data_root =
            std::env::temp_dir().join(format!("mcp-doc-view-test-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_root);
        mcp_core::paths::ensure_data_layout_at(&data_root).unwrap();

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let tpl = template_store::create_template(&data_root, "Demo").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id.clone());
        adapter
            .upsert_entry(&stdio_entry("fs", "npx", &["-y", "server-fs"]))
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id.clone(),
        });
        assert_eq!(app.doc_entries.len(), 1);

        let mut harness = Harness::new(app);
        // Form view with table.
        harness.app.inspector_open = true;
        harness.app.selected_entry_name = Some("fs".into());
        harness.frame();

        // Source view with syntax highlights + validation bar.
        harness.app.view_mode = ViewMode::Source;
        harness.frame();

        // Import pasted JSON entry and verify persistence + reload.
        let imported = harness
            .app
            .import_pasted_entries(vec![http_entry("ctx", "https://ctx.example/mcp")])
            .unwrap();
        assert_eq!(imported, 1);
        assert_eq!(harness.app.doc_entries.len(), 2);

        // Save edited source and revert path.
        harness.app.source_buf = r#"{"mcpServers":{"only":{"command":"uvx"}}}"#.into();
        harness.app.source_dirty = true;
        harness.app.save_active_source().unwrap();
        assert!(!harness.app.source_dirty);
        assert_eq!(harness.app.doc_entries.len(), 1);
        assert_eq!(harness.app.doc_entries[0].name, "only");

        harness.app.source_buf = "{broken".into();
        harness.app.source_dirty = true;
        harness.app.revert_active_source();
        assert!(!harness.app.source_dirty);
        assert!(harness.app.source_buf.contains("only"));

        // Delete entry, rename template, delete template.
        harness.app.delete_mcp_entry_now("only").unwrap();
        assert!(harness.app.doc_entries.is_empty());

        harness
            .app
            .rename_template_now(&tpl.id, "Renamed Demo")
            .unwrap();
        assert_eq!(
            harness.app.active_doc().unwrap().display_name,
            "Renamed Demo"
        );

        harness.app.delete_template_now(&tpl.id).unwrap();
        assert!(
            !harness
                .app
                .docs
                .iter()
                .any(|d| d.kind == DocKind::Template && d.id == tpl.id)
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn deselecting_table_row_closes_inspector_instead_of_entering_add_mode() {
        let mut selected = Some("fs".to_string());
        let mut inspector_open = true;
        let mut inspector_creating = false;

        // Selecting a row opens inspector and clears creating flag.
        apply_table_selection(
            &mut selected,
            &mut inspector_open,
            &mut inspector_creating,
            Some("ctx".into()),
        );
        assert_eq!(selected.as_deref(), Some("ctx"));
        assert!(inspector_open);
        assert!(!inspector_creating);

        // Deselecting clears selection and closes inspector cleanly.
        apply_table_selection(
            &mut selected,
            &mut inspector_open,
            &mut inspector_creating,
            None,
        );
        assert!(selected.is_none());
        assert!(!inspector_open);
        assert!(!inspector_creating);
    }

    #[test]
    fn source_highlight_cache_revalidates_when_format_changes() {
        let mut cache = crate::app::SourceHighlightCache::default();
        let jsonc = r#"{"mcpServers":{},}"#;
        cache.refresh("cursor-mcp-json", syntax::SourceLang::Json, jsonc);
        assert!(cache.validation.is_ok());

        // Same text, different format_id must refresh cached validation.
        cache.refresh("codex-config-toml", syntax::SourceLang::Toml, jsonc);
        assert!(cache.validation.is_err());
    }

    #[test]
    fn corrupt_config_hides_no_servers_empty_state_and_offers_source_switch() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use cpui_test::{Harness, Role};
        use mcp_core::template_store;

        use crate::app::NavTarget;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let data_root =
            std::env::temp_dir().join(format!("mcp-doc-corrupt-test-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_root);
        mcp_core::paths::ensure_data_layout_at(&data_root).unwrap();

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let tpl = template_store::create_template(&data_root, "Corrupt").unwrap();
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id,
        });
        app.doc_entries.clear();
        app.doc_error = Some("unexpected EOF".into());

        let mut harness = Harness::new(app);
        harness.frame();
        assert!(
            harness
                .find(Role::Label, "No MCP servers configured in this document.")
                .is_none()
        );
        assert!(
            !harness.all(Role::Alert).is_empty(),
            "expected danger alert for corrupt config"
        );

        // Clicking the recovery button switches to Source view.
        harness.click(Role::Button, "Source");
        assert_eq!(harness.app.view_mode, ViewMode::Source);

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
