use std::collections::BTreeSet;

use cpui::{IconName, TableColumn, Ui};
use mcp_core::domain::{DocKind, DocRef};
use mcp_core::sync::{self, FieldChange, SyncItemResult, SyncPlanStatus, SyncPreview, SyncRequest};

use crate::app::{McpManagerApp, ToastTone, doc_key};
use crate::theme::{SemanticPalette, semantic_colors};

const HEADER_HEIGHT: f32 = 52.0;
const TOOLBAR_HEIGHT: f32 = 40.0;
const FOOTER_HEIGHT: f32 = 48.0;
const DEFAULT_DIFF_PANE_HEIGHT: f32 = 180.0;

#[derive(Debug, Clone)]
pub struct SyncWorkbenchState {
    pub source_key: String,
    pub target_key: String,
    pub filter_text: String,
    pub preview_cache_key: Option<(String, String, u64)>,
    pub preview: Option<SyncPreview>,
    pub preview_error: Option<String>,
    pub selected_names: BTreeSet<String>,
    pub focused_name: Option<String>,
    pub confirm_open: bool,
    pub results: Option<Vec<SyncItemResult>>,
    pub results_target_name: Option<String>,
    pub diff_pane_height: f32,
}

impl Default for SyncWorkbenchState {
    fn default() -> Self {
        Self {
            source_key: String::new(),
            target_key: String::new(),
            filter_text: String::new(),
            preview_cache_key: None,
            preview: None,
            preview_error: None,
            selected_names: BTreeSet::new(),
            focused_name: None,
            confirm_open: false,
            results: None,
            results_target_name: None,
            diff_pane_height: DEFAULT_DIFF_PANE_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncSelectionSummary {
    pub selected_count: usize,
    pub added: usize,
    pub overwritten: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub will_create_target: bool,
}

pub fn compute_sync_summary(
    preview: &SyncPreview,
    selected_names: &BTreeSet<String>,
) -> SyncSelectionSummary {
    let mut added = 0usize;
    let mut overwritten = 0usize;
    let mut unchanged = 0usize;
    let mut skipped = 0usize;
    for item in &preview.items {
        if !selected_names.contains(&item.name) {
            continue;
        }
        match item.status {
            SyncPlanStatus::Added => added += 1,
            SyncPlanStatus::Overwritten => overwritten += 1,
            SyncPlanStatus::Unchanged => unchanged += 1,
            SyncPlanStatus::Skipped => skipped += 1,
        }
    }
    let selected_count = added + overwritten + unchanged + skipped;
    let will_create_target = preview.target_will_create_file && (added + overwritten > 0);
    SyncSelectionSummary {
        selected_count,
        added,
        overwritten,
        unchanged,
        skipped,
        will_create_target,
    }
}

fn find_doc_by_key<'a>(docs: &'a [DocRef], key: &str) -> Option<&'a DocRef> {
    docs.iter().find(|doc| doc_key(doc.kind, &doc.id) == key)
}

fn doc_option_label(doc: &DocRef) -> String {
    let kind_label = match doc.kind {
        DocKind::Agent => cpui::t!("kind-agent").to_string(),
        DocKind::Template => cpui::t!("kind-template").to_string(),
    };
    if doc.present {
        format!("{} · {kind_label}", doc.display_name)
    } else {
        format!(
            "{} · {kind_label} ({})",
            doc.display_name,
            cpui::t!("missing")
        )
    }
}

pub fn ensure_sync_defaults(app: &mut McpManagerApp) {
    let source_valid = !app.sync_state.source_key.is_empty()
        && find_doc_by_key(&app.docs, &app.sync_state.source_key).is_some();
    if !source_valid {
        let initial = app
            .docs
            .iter()
            .find(|doc| doc.present)
            .or_else(|| app.docs.first());
        app.sync_state.source_key = initial
            .map(|doc| doc_key(doc.kind, &doc.id))
            .unwrap_or_default();
        app.sync_state.preview_cache_key = None;
    }

    let target_valid = !app.sync_state.target_key.is_empty()
        && find_doc_by_key(&app.docs, &app.sync_state.target_key).is_some();
    if !target_valid {
        let source_key = app.sync_state.source_key.clone();
        let initial = app
            .docs
            .iter()
            .find(|doc| doc_key(doc.kind, &doc.id) != source_key)
            .or_else(|| app.docs.first());
        app.sync_state.target_key = initial
            .map(|doc| doc_key(doc.kind, &doc.id))
            .unwrap_or_default();
        app.sync_state.preview_cache_key = None;
    }
}

pub fn refresh_sync_preview(app: &mut McpManagerApp, reset_selection: bool) {
    ensure_sync_defaults(app);
    let source_key = app.sync_state.source_key.clone();
    let target_key = app.sync_state.target_key.clone();
    let docs_rev = app.docs_rev;

    let Some(source) = find_doc_by_key(&app.docs, &source_key).cloned() else {
        app.sync_state.preview = None;
        app.sync_state.preview_error = None;
        app.sync_state.preview_cache_key = Some((source_key, target_key, docs_rev));
        app.sync_state.selected_names.clear();
        app.sync_state.focused_name = None;
        return;
    };
    let Some(target) = find_doc_by_key(&app.docs, &target_key).cloned() else {
        app.sync_state.preview = None;
        app.sync_state.preview_error = None;
        app.sync_state.preview_cache_key = Some((source_key, target_key, docs_rev));
        app.sync_state.selected_names.clear();
        app.sync_state.focused_name = None;
        return;
    };

    if source.kind == target.kind && source.id == target.id {
        app.sync_state.preview = None;
        app.sync_state.preview_error = Some(cpui::t!("sync-same-doc").to_string());
        app.sync_state.preview_cache_key = Some((source_key, target_key, docs_rev));
        app.sync_state.selected_names.clear();
        app.sync_state.focused_name = None;
        return;
    }

    if !source.present {
        app.sync_state.preview = None;
        app.sync_state.preview_error = Some(cpui::t!("sync-source-missing").to_string());
        app.sync_state.preview_cache_key = Some((source_key, target_key, docs_rev));
        app.sync_state.selected_names.clear();
        app.sync_state.focused_name = None;
        return;
    }

    match sync::preview_sync(&app.data_root, &source, &target) {
        Ok(preview) => {
            if reset_selection {
                app.sync_state.selected_names = preview
                    .items
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.status,
                            SyncPlanStatus::Added | SyncPlanStatus::Overwritten
                        )
                    })
                    .map(|item| item.name.clone())
                    .collect();
            } else {
                let valid_names: BTreeSet<&str> = preview
                    .items
                    .iter()
                    .filter(|item| item.status != SyncPlanStatus::Skipped)
                    .map(|item| item.name.as_str())
                    .collect();
                app.sync_state
                    .selected_names
                    .retain(|name| valid_names.contains(name.as_str()));
            }

            let keep_focus = app
                .sync_state
                .focused_name
                .as_deref()
                .is_some_and(|name| preview.items.iter().any(|item| item.name == name));
            if !keep_focus {
                app.sync_state.focused_name = preview
                    .items
                    .iter()
                    .find(|item| item.status == SyncPlanStatus::Overwritten)
                    .or_else(|| preview.items.first())
                    .map(|item| item.name.clone());
            }

            app.sync_state.preview = Some(preview);
            app.sync_state.preview_error = None;
        }
        Err(err) => {
            app.sync_state.preview = None;
            app.sync_state.preview_error = Some(err.to_string());
            app.sync_state.selected_names.clear();
            app.sync_state.focused_name = None;
        }
    }
    app.sync_state.preview_cache_key = Some((source_key, target_key, docs_rev));
}

pub fn ensure_preview_fresh(app: &mut McpManagerApp) {
    ensure_sync_defaults(app);
    let desired = (
        app.sync_state.source_key.clone(),
        app.sync_state.target_key.clone(),
        app.docs_rev,
    );
    let needs_refresh = app.sync_state.preview_cache_key.as_ref() != Some(&desired);
    if needs_refresh {
        let pair_changed = app
            .sync_state
            .preview_cache_key
            .as_ref()
            .is_none_or(|(src, dst, _)| src != &desired.0 || dst != &desired.1);
        if pair_changed {
            app.sync_state.results = None;
            app.sync_state.results_target_name = None;
        }
        refresh_sync_preview(app, pair_changed);
    }
}

pub fn select_all_sync_items(app: &mut McpManagerApp) {
    if let Some(preview) = &app.sync_state.preview {
        let visible = filter_preview_indices(preview, &app.sync_state.filter_text);
        app.sync_state.selected_names = visible
            .into_iter()
            .map(|idx| &preview.items[idx])
            .filter(|item| item.status != SyncPlanStatus::Skipped)
            .map(|item| item.name.clone())
            .collect();
    }
}

pub fn select_changed_sync_items(app: &mut McpManagerApp) {
    if let Some(preview) = &app.sync_state.preview {
        let visible = filter_preview_indices(preview, &app.sync_state.filter_text);
        app.sync_state.selected_names = visible
            .into_iter()
            .map(|idx| &preview.items[idx])
            .filter(|item| {
                matches!(
                    item.status,
                    SyncPlanStatus::Added | SyncPlanStatus::Overwritten
                )
            })
            .map(|item| item.name.clone())
            .collect();
    }
}

pub fn apply_sync_workbench_now(
    app: &mut McpManagerApp,
    confirm_overwrite: bool,
    confirm_create_target: bool,
) -> Result<Vec<SyncItemResult>, String> {
    let Some(source) = find_doc_by_key(&app.docs, &app.sync_state.source_key).cloned() else {
        return Err(cpui::t!("select-source").to_string());
    };
    let Some(target) = find_doc_by_key(&app.docs, &app.sync_state.target_key).cloned() else {
        return Err(cpui::t!("select-target").to_string());
    };
    let names: Vec<String> = app.sync_state.selected_names.iter().cloned().collect();
    if names.is_empty() {
        return Err(cpui::t!("sync-no-selection").to_string());
    }

    let req = SyncRequest {
        source,
        target: target.clone(),
        names,
        confirm_overwrite,
        confirm_create_target,
    };

    let results = match sync::apply_sync(&app.data_root, req) {
        Ok(results) => results,
        Err(err) => {
            let msg = err.to_string();
            app.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }
    };

    let mut ok_count = 0usize;
    let mut skipped_count = 0usize;
    let mut failed_count = 0usize;
    let mut details = Vec::new();
    for item in &results {
        match item.status.as_str() {
            "added" | "overwritten" | "unchanged" => ok_count += 1,
            "skipped" => {
                skipped_count += 1;
                if let Some(msg) = item.message.as_deref().filter(|m| !m.trim().is_empty()) {
                    details.push(format!("{}: {msg}", item.name));
                }
            }
            _ => {
                failed_count += 1;
                let msg = item
                    .message
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(item.status.as_str());
                details.push(format!("{}: {msg}", item.name));
            }
        }
    }

    app.sync_state.results = Some(results.clone());
    app.sync_state.results_target_name = Some(target.display_name.clone());

    let desc = (!details.is_empty()).then(|| details.join("; "));
    if skipped_count == 0 && failed_count == 0 {
        app.push_toast(
            ToastTone::Success,
            cpui::t!("sync-summary-toast", ok = ok_count).to_string(),
            None,
        );
    } else {
        let tone = if failed_count > 0 {
            ToastTone::Danger
        } else {
            ToastTone::Warning
        };
        app.push_toast(
            tone,
            cpui::t!(
                "sync-summary-toast-partial",
                ok = ok_count,
                skipped = skipped_count,
                failed = failed_count
            )
            .to_string(),
            desc,
        );
    }

    app.bump_docs_rev();
    app.reload_active_doc_from_disk();
    app.trigger_rescan();
    refresh_sync_preview(app, false);
    let docs = app.docs.clone();
    app.send_git_command(crate::worker::WorkerCommand::GitRefreshStatus(docs));
    Ok(results)
}

fn filter_preview_indices(preview: &SyncPreview, filter: &str) -> Vec<usize> {
    let q = filter.trim().to_ascii_lowercase();
    preview
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            if q.is_empty() {
                return true;
            }
            item.name.to_ascii_lowercase().contains(&q)
                || item
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.to_ascii_lowercase().contains(&q))
                || item
                    .diffs
                    .iter()
                    .any(|d| d.field.to_ascii_lowercase().contains(&q))
        })
        .map(|(idx, _)| idx)
        .collect()
}

pub fn render_sync_workbench(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    ensure_preview_fresh(app);

    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);

    let doc_options: Vec<(String, String)> = app
        .docs
        .iter()
        .map(|doc| (doc_key(doc.kind, &doc.id), doc_option_label(doc)))
        .collect();

    let source_doc = find_doc_by_key(&app.docs, &app.sync_state.source_key).cloned();
    let target_doc = find_doc_by_key(&app.docs, &app.sync_state.target_key).cloned();

    let mut action_refresh = false;
    let mut action_swap = false;
    let mut action_select_all = false;
    let mut action_select_changed = false;
    let mut action_select_none = false;
    let mut action_apply = false;
    let mut action_dismiss_results = false;
    let mut source_target_changed = false;

    ui.column().fill().bg(t.background).children(|ui| {
        // 52px header with 1px bottom hairline.
        ui.row()
            .w_fill()
            .h(HEADER_HEIGHT)
            .px(16)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.icon(IconName::ArrowLeftRight)
                    .size(16)
                    .text_color(t.muted_foreground);
                ui.column().fill().gap(1).children(|ui| {
                    ui.text(cpui::t!("sync-title"))
                        .text_size(14)
                        .font_semibold()
                        .truncate();
                    ui.text(cpui::t!("sync-subtitle"))
                        .text_size(11)
                        .text_color(palette.text_tertiary)
                        .truncate();
                });
                if ui
                    .button(cpui::t!("sync-refresh"))
                    .ghost()
                    .small()
                    .icon(IconName::Refresh)
                    .clicked()
                {
                    action_refresh = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        // Source & Target selector bar.
        ui.row()
            .w_fill()
            .px(16)
            .py(10)
            .gap(10)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                // Source picker
                ui.row().gap(6).items_center().fill().children(|ui| {
                    ui.text(cpui::t!("sync-source"))
                        .text_sm()
                        .font_medium()
                        .text_color(t.muted_foreground);
                    if let Some(doc) = &source_doc {
                        render_doc_glyph(app, ui, doc, is_dark);
                    }
                    if ui
                        .select(&mut app.sync_state.source_key, &doc_options)
                        .small()
                        .w_fill()
                        .changed()
                    {
                        source_target_changed = true;
                    }
                });

                if ui
                    .button(cpui::t!("sync-swap"))
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeftRight)
                    .icon_only()
                    .tooltip(cpui::t!("sync-swap"))
                    .aria_label(cpui::t!("sync-swap"))
                    .clicked()
                {
                    action_swap = true;
                }

                // Target picker
                ui.row().gap(6).items_center().fill().children(|ui| {
                    ui.text(cpui::t!("sync-target"))
                        .text_sm()
                        .font_medium()
                        .text_color(t.muted_foreground);
                    if let Some(doc) = &target_doc {
                        render_doc_glyph(app, ui, doc, is_dark);
                    }
                    if ui
                        .select(&mut app.sync_state.target_key, &doc_options)
                        .small()
                        .w_fill()
                        .changed()
                    {
                        source_target_changed = true;
                    }
                });

                if target_doc.as_ref().is_some_and(|d| !d.present) {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.column()
                            .size(6, 6)
                            .rounded_full()
                            .bg(palette.status_warn);
                        ui.text(cpui::t!("will-create-file"))
                            .text_size(11)
                            .text_color(palette.status_warn);
                    });
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        // Filter & bulk selection toolbar.
        let has_preview = app.sync_state.preview.is_some();
        ui.row()
            .w_fill()
            .h(TOOLBAR_HEIGHT)
            .px(12)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text_input(&mut app.sync_state.filter_text)
                    .small()
                    .icon(IconName::Search)
                    .clearable()
                    .placeholder(cpui::t!("sync-filter-placeholder"))
                    .w(240);
                ui.spacer();
                if ui
                    .button(cpui::t!("select-all"))
                    .ghost()
                    .small()
                    .disabled(!has_preview)
                    .clicked()
                {
                    action_select_all = true;
                }
                if ui
                    .button(cpui::t!("select-changed"))
                    .outline()
                    .small()
                    .disabled(!has_preview)
                    .clicked()
                {
                    action_select_changed = true;
                }
                if ui
                    .button(cpui::t!("select-none"))
                    .ghost()
                    .small()
                    .disabled(!has_preview)
                    .clicked()
                {
                    action_select_none = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        // Main content: error/empty OR split preview table + diff/results pane.
        if let Some(err) = app.sync_state.preview_error.clone() {
            ui.column().fill().p(16).children(|ui| {
                ui.alert(err).warning();
            });
        } else if let Some(preview) = app.sync_state.preview.clone() {
            if preview.items.is_empty() {
                ui.column().fill().center().children(|ui| {
                    ui.empty(cpui::t!("sync-no-source-entries"))
                        .icon(IconName::Server);
                });
            } else {
                let mut diff_height = app.sync_state.diff_pane_height;
                ui.resizable(&mut diff_height)
                    .vertical()
                    .size_second()
                    .min(120.0)
                    .max(340.0)
                    .min_rest(160.0)
                    .first(|ui| {
                        render_preview_table(app, ui, &preview, palette);
                    })
                    .second(|ui| {
                        if let Some(results) = app.sync_state.results.clone() {
                            let target_label = app
                                .sync_state
                                .results_target_name
                                .clone()
                                .unwrap_or_default();
                            render_results_strip(
                                ui,
                                &results,
                                &target_label,
                                palette,
                                &mut action_dismiss_results,
                            );
                        } else {
                            let focused_item = app
                                .sync_state
                                .focused_name
                                .as_deref()
                                .and_then(|name| preview.items.iter().find(|i| i.name == name));
                            render_field_diff_strip(ui, focused_item, palette);
                        }
                    });
                app.sync_state.diff_pane_height = diff_height;
            }
        } else {
            ui.column().fill().center().children(|ui| {
                ui.empty(cpui::t!("sync-preview-empty"))
                    .icon(IconName::ArrowLeftRight);
            });
        }

        // Action footer bar.
        ui.row().w_fill().h(1).bg(t.border);
        let summary = app
            .sync_state
            .preview
            .as_ref()
            .map(|p| compute_sync_summary(p, &app.sync_state.selected_names));
        ui.row()
            .w_fill()
            .h(FOOTER_HEIGHT)
            .px(16)
            .gap(12)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                if let Some(s) = summary {
                    ui.text(cpui::t!(
                        "sync-selection-summary",
                        count = s.selected_count,
                        added = s.added,
                        overwritten = s.overwritten
                    ))
                    .text_sm()
                    .tabular_nums(true)
                    .text_color(t.muted_foreground);

                    if s.will_create_target {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.column()
                                .size(6, 6)
                                .rounded_full()
                                .bg(palette.status_warn);
                            ui.text(cpui::t!("will-create-file"))
                                .text_size(11)
                                .text_color(palette.status_warn);
                        });
                    }
                } else {
                    ui.text(cpui::t!("sync-no-selection")).text_sm().muted();
                }

                ui.spacer();

                let can_apply = summary.is_some_and(|s| s.selected_count > 0);
                if ui
                    .button(cpui::t!("apply-sync"))
                    .primary()
                    .small()
                    .icon(IconName::ArrowRight)
                    .disabled(!can_apply)
                    .clicked()
                {
                    action_apply = true;
                }
            });
    });

    if source_target_changed {
        app.sync_state.results = None;
        app.sync_state.results_target_name = None;
        refresh_sync_preview(app, true);
    }
    if action_swap {
        std::mem::swap(
            &mut app.sync_state.source_key,
            &mut app.sync_state.target_key,
        );
        app.sync_state.results = None;
        app.sync_state.results_target_name = None;
        refresh_sync_preview(app, true);
    }
    if action_refresh {
        app.trigger_rescan();
        app.sync_state.preview_cache_key = None;
        refresh_sync_preview(app, false);
    }
    if action_select_all {
        select_all_sync_items(app);
    }
    if action_select_changed {
        select_changed_sync_items(app);
    }
    if action_select_none {
        app.sync_state.selected_names.clear();
    }
    if action_dismiss_results {
        app.sync_state.results = None;
        app.sync_state.results_target_name = None;
    }
    if action_apply && let Some(preview) = &app.sync_state.preview {
        let s = compute_sync_summary(preview, &app.sync_state.selected_names);
        if s.overwritten > 0 || s.will_create_target {
            app.sync_state.confirm_open = true;
        } else {
            let _ = apply_sync_workbench_now(app, false, false);
        }
    }
}

pub fn render_sync_confirm_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(preview) = &app.sync_state.preview else {
        return;
    };
    let s = compute_sync_summary(preview, &app.sync_state.selected_names);
    let target_name = find_doc_by_key(&app.docs, &app.sync_state.target_key)
        .map(|d| d.display_name.clone())
        .unwrap_or_default();

    let mut description = cpui::t!(
        "confirm-sync-summary",
        count = s.selected_count,
        target = target_name.as_str(),
        added = s.added,
        overwritten = s.overwritten
    )
    .to_string();
    if s.overwritten > 0 {
        description.push(' ');
        description.push_str(&cpui::t!("sync-overwrite-note").to_string());
    }
    if s.will_create_target {
        description.push(' ');
        description.push_str(&cpui::t!("sync-confirm-create-note").to_string());
    }

    let mut dialog = ui
        .alert_dialog("sync-workbench-confirm", cpui::t!("confirm-sync-title"))
        .description(description)
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("apply-sync"));
    if s.overwritten > 0 {
        dialog = dialog.danger();
    }
    if dialog.confirmed() {
        let _ = apply_sync_workbench_now(app, s.overwritten > 0, s.will_create_target);
    }
}

fn render_doc_glyph(app: &McpManagerApp, ui: &mut Ui<'_>, doc: &DocRef, is_dark: bool) {
    if doc.kind == DocKind::Agent
        && let Some(bitmap) = app
            .brand_for_agent(&doc.id)
            .and_then(|brand| app.logos.for_brand(brand, is_dark))
    {
        ui.image(bitmap).size(16, 16);
    } else {
        let color = ui.theme().muted_foreground;
        ui.icon(IconName::FileJson).size(15).text_color(color);
    }
}

fn render_preview_table(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    preview: &SyncPreview,
    palette: SemanticPalette,
) {
    let filtered = filter_preview_indices(preview, &app.sync_state.filter_text);
    if filtered.is_empty() {
        ui.column().fill().center().children(|ui| {
            ui.empty(cpui::t!("sync-no-filtered-entries"))
                .icon(IconName::Search);
        });
        return;
    }

    let t = ui.theme();
    let mut table_theme = t;
    table_theme.radius = 0.0;
    table_theme.muted = palette.row_hover;

    let col_server = cpui::t!("col-server").to_string();
    let col_status = cpui::t!("sync-col-status").to_string();
    let col_detail = cpui::t!("sync-col-detail").to_string();
    let columns = [
        TableColumn::new(&col_server).w(240).resizable(),
        TableColumn::new(&col_status).w(160).resizable(),
        TableColumn::new(&col_detail).w_fill(),
    ];

    let mut focused_row = app.sync_state.focused_name.as_deref().and_then(|name| {
        filtered
            .iter()
            .position(|&idx| preview.items[idx].name == name)
    });
    let mut toggles: Vec<(String, bool)> = Vec::new();

    ui.column().fill().children(|ui| {
        ui.with_theme(table_theme, |ui| {
            let resp = ui
                .table(&columns, filtered.len())
                .h_fill()
                .row_height(34)
                .selected(&mut focused_row)
                .show(|row, visible_idx| {
                    let item = &preview.items[filtered[visible_idx]];
                    let disabled = item.status == SyncPlanStatus::Skipped;
                    let mut checked = app.sync_state.selected_names.contains(&item.name);

                    row.cell(|ui| {
                        let cb = ui.checkbox(&mut checked, &item.name).disabled(disabled);
                        if cb.changed() && !disabled {
                            toggles.push((item.name.clone(), checked));
                        }
                    });
                    row.cell(|ui| {
                        let (dot_color, label) = match item.status {
                            SyncPlanStatus::Added => {
                                (palette.status_ok, cpui::t!("status-added").to_string())
                            }
                            SyncPlanStatus::Overwritten => (
                                palette.status_warn,
                                format!(
                                    "{} ({})",
                                    cpui::t!("status-overwritten"),
                                    item.diffs.len()
                                ),
                            ),
                            SyncPlanStatus::Unchanged => (
                                palette.status_idle,
                                cpui::t!("status-unchanged").to_string(),
                            ),
                            SyncPlanStatus::Skipped => (
                                palette.text_tertiary,
                                cpui::t!("status-skipped").to_string(),
                            ),
                        };
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.column().size(6, 6).rounded_full().bg(dot_color);
                            ui.text(&label)
                                .text_sm()
                                .tabular_nums(true)
                                .text_color(if item.status == SyncPlanStatus::Skipped {
                                    palette.text_tertiary
                                } else {
                                    t.foreground
                                })
                                .truncate();
                        });
                    });
                    let detail = match item.status {
                        SyncPlanStatus::Overwritten => item
                            .diffs
                            .iter()
                            .map(|d| d.field.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        SyncPlanStatus::Skipped => item.reason.clone().unwrap_or_default(),
                        SyncPlanStatus::Added | SyncPlanStatus::Unchanged => {
                            cpui::t!("em-dash").to_string()
                        }
                    };
                    row.text(&detail)
                        .mono()
                        .text_sm()
                        .text_color(t.muted_foreground)
                        .truncate();
                });

            if resp.changed()
                && let Some(row_idx) = focused_row
                && let Some(&item_idx) = filtered.get(row_idx)
            {
                app.sync_state.focused_name = Some(preview.items[item_idx].name.clone());
            }
        });
    });

    for (name, checked) in toggles {
        if checked {
            app.sync_state.selected_names.insert(name);
        } else {
            app.sync_state.selected_names.remove(&name);
        }
    }
}

fn render_field_diff_strip(
    ui: &mut Ui<'_>,
    focused_item: Option<&mcp_core::sync::SyncPreviewItem>,
    palette: SemanticPalette,
) {
    let t = ui.theme();
    ui.column().fill().bg(t.background).children(|ui| {
        ui.row()
            .w_fill()
            .h(32)
            .px(14)
            .gap(8)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                ui.text(cpui::t!("sync-diff-title"))
                    .text_size(12)
                    .font_semibold();
                if let Some(item) = focused_item {
                    ui.text(&item.name)
                        .text_size(12)
                        .mono()
                        .text_color(t.muted_foreground)
                        .truncate();
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        match focused_item {
            Some(item) if !item.diffs.is_empty() => {
                render_diffs_table(ui, &item.diffs, palette);
            }
            Some(item) if item.status == SyncPlanStatus::Skipped => {
                ui.column().fill().p(14).children(|ui| {
                    ui.text(item.reason.as_deref().unwrap_or(""))
                        .text_sm()
                        .mono()
                        .muted();
                });
            }
            Some(_) => {
                ui.column().fill().p(14).children(|ui| {
                    ui.text(cpui::t!("sync-diff-none")).text_sm().muted();
                });
            }
            None => {
                ui.column().fill().p(14).children(|ui| {
                    ui.text(cpui::t!("sync-diff-select-hint")).text_sm().muted();
                });
            }
        }
    });
}

fn render_diffs_table(ui: &mut Ui<'_>, diffs: &[FieldChange], palette: SemanticPalette) {
    let t = ui.theme();
    let mut table_theme = t;
    table_theme.radius = 0.0;
    table_theme.muted = palette.row_hover;

    let col_field = cpui::t!("sync-field-col").to_string();
    let col_before = cpui::t!("sync-before-col").to_string();
    let col_after = cpui::t!("sync-after-col").to_string();
    let columns = [
        TableColumn::new(&col_field).w(120),
        TableColumn::new(&col_before).w_fill(),
        TableColumn::new(&col_after).w_fill(),
    ];
    let dash = cpui::t!("em-dash").to_string();

    ui.column().fill().children(|ui| {
        ui.with_theme(table_theme, |ui| {
            ui.table(&columns, diffs.len())
                .h_fill()
                .row_height(30)
                .show(|row, idx| {
                    let change = &diffs[idx];
                    row.text(&change.field).mono().text_sm().font_medium();
                    row.text(change.before.as_deref().unwrap_or(&dash))
                        .mono()
                        .text_sm()
                        .text_color(t.muted_foreground)
                        .truncate();
                    row.text(change.after.as_deref().unwrap_or(&dash))
                        .mono()
                        .text_sm()
                        .text_color(t.foreground)
                        .truncate();
                });
        });
    });
}

fn render_results_strip(
    ui: &mut Ui<'_>,
    results: &[SyncItemResult],
    target_name: &str,
    palette: SemanticPalette,
    action_dismiss: &mut bool,
) {
    let t = ui.theme();
    let mut table_theme = t;
    table_theme.radius = 0.0;
    table_theme.muted = palette.row_hover;

    let col_server = cpui::t!("col-server").to_string();
    let col_status = cpui::t!("sync-col-status").to_string();
    let col_detail = cpui::t!("sync-col-detail").to_string();
    let columns = [
        TableColumn::new(&col_server).w(180),
        TableColumn::new(&col_status).w(120),
        TableColumn::new(&col_detail).w_fill(),
    ];
    let dash = cpui::t!("em-dash").to_string();

    ui.column().fill().bg(t.background).children(|ui| {
        ui.row()
            .w_fill()
            .h(32)
            .px(14)
            .gap(8)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                ui.text(cpui::t!("sync-results"))
                    .text_size(12)
                    .font_semibold();
                if !target_name.is_empty() {
                    ui.text(target_name)
                        .text_size(12)
                        .text_color(t.muted_foreground)
                        .truncate();
                }
                ui.spacer();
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
                    *action_dismiss = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);
        ui.column().fill().children(|ui| {
            ui.with_theme(table_theme, |ui| {
                ui.table(&columns, results.len())
                    .h_fill()
                    .row_height(30)
                    .show(|row, idx| {
                        let res = &results[idx];
                        row.text(&res.name).mono().text_sm().truncate();
                        row.cell(|ui| {
                            let (dot_color, label) = match res.status.as_str() {
                                "added" => {
                                    (palette.status_ok, cpui::t!("status-added").to_string())
                                }
                                "overwritten" => (
                                    palette.status_warn,
                                    cpui::t!("status-overwritten").to_string(),
                                ),
                                "unchanged" => (
                                    palette.status_idle,
                                    cpui::t!("status-unchanged").to_string(),
                                ),
                                "skipped" => (
                                    palette.text_tertiary,
                                    cpui::t!("status-skipped").to_string(),
                                ),
                                _ => (
                                    palette.status_err,
                                    cpui::t!("sync-result-failed").to_string(),
                                ),
                            };
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.column().size(6, 6).rounded_full().bg(dot_color);
                                ui.text(&label).text_sm();
                            });
                        });
                        row.text(res.message.as_deref().unwrap_or(&dash))
                            .mono()
                            .text_sm()
                            .text_color(t.muted_foreground)
                            .truncate();
                    });
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cpui::accesskit::Role;
    use cpui_test::Harness;
    use mcp_core::adapters::AgentAdapter;
    use mcp_core::adapters::template_format::TemplateAdapter;
    use mcp_core::domain::{McpEntry, Transport};
    use mcp_core::template_store;

    use super::*;
    use crate::app::NavTarget;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mcp-sync-view-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    fn stdio_entry(name: &str, cmd: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some(cmd.into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        }
    }

    #[test]
    fn sync_workbench_previews_diffs_selects_and_applies_entries() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("apply");
        let src = template_store::create_template(&data_root, "Source").unwrap();
        let dst = template_store::create_template(&data_root, "Target").unwrap();

        let src_adapter = TemplateAdapter::new(data_root.clone(), src.id.clone());
        src_adapter
            .upsert_entry(&stdio_entry("add-me", "npx"))
            .unwrap();
        src_adapter
            .upsert_entry(&stdio_entry("shared", "node"))
            .unwrap();
        src_adapter
            .upsert_entry(&stdio_entry("same", "uvx"))
            .unwrap();

        let dst_adapter = TemplateAdapter::new(data_root.clone(), dst.id.clone());
        dst_adapter
            .upsert_entry(&stdio_entry("shared", "deno"))
            .unwrap();
        dst_adapter
            .upsert_entry(&stdio_entry("same", "uvx"))
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.nav = Some(NavTarget::Sync);
        app.sync_state.source_key = doc_key(DocKind::Template, &src.id);
        app.sync_state.target_key = doc_key(DocKind::Template, &dst.id);

        let mut harness = Harness::new(app);
        harness.frame();

        let preview = harness
            .app
            .sync_state
            .preview
            .as_ref()
            .expect("preview cached");
        assert!(!preview.target_will_create_file);
        assert_eq!(preview.items.len(), 3);
        let summary = compute_sync_summary(preview, &harness.app.sync_state.selected_names);
        assert_eq!(summary.selected_count, 2);
        assert_eq!(summary.added, 1);
        assert_eq!(summary.overwritten, 1);

        // Overwritten row should be auto-focused so its field diff is visible.
        assert_eq!(
            harness.app.sync_state.focused_name.as_deref(),
            Some("shared")
        );
        let command_labels = harness
            .all(Role::Label)
            .into_iter()
            .filter(|el| el.name() == Some("command"))
            .count();
        assert!(
            command_labels >= 2,
            "expected command in preview detail and field diff table"
        );
        assert!(harness.find(Role::Label, "deno").is_some());
        assert!(harness.find(Role::Label, "node").is_some());

        // Clicking Apply sync opens confirmation dialog because `shared` is overwritten.
        harness.click(Role::Button, "Apply sync");
        harness.frame();
        assert!(
            harness
                .all(Role::Dialog)
                .into_iter()
                .chain(harness.all(Role::Label))
                .any(|el| el.name() == Some("Confirm sync")),
            "expected Confirm sync alert dialog"
        );

        // Confirm inside the AlertDialog and verify results + disk state.
        let confirm_btn = harness
            .all(Role::Button)
            .into_iter()
            .rfind(|el| el.name() == Some("Apply sync"))
            .expect("confirm Apply sync button inside dialog");
        harness.click_at(confirm_btn.center());
        harness.frame();

        assert!(harness.find(Role::Label, "Sync results").is_some());
        let results = harness
            .app
            .sync_state
            .results
            .as_ref()
            .expect("results stored");
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .any(|r| r.name == "add-me" && r.status == "added")
        );
        assert!(
            results
                .iter()
                .any(|r| r.name == "shared" && r.status == "overwritten")
        );
        let after = dst_adapter.list_entries().unwrap();
        assert_eq!(after.len(), 3);
        assert_eq!(
            after
                .iter()
                .find(|e| e.name == "shared")
                .unwrap()
                .command
                .as_deref(),
            Some("node")
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn sync_workbench_shows_same_doc_warning_and_will_create_file_notice() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("same-doc-missing");
        let src = template_store::create_template(&data_root, "Only").unwrap();
        let dst = template_store::create_template(&data_root, "NewTarget").unwrap();
        let _ =
            std::fs::remove_file(template_store::template_mcp_path(&data_root, &dst.id).unwrap());
        TemplateAdapter::new(data_root.clone(), src.id.clone())
            .upsert_entry(&stdio_entry("alpha", "npx"))
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.nav = Some(NavTarget::Sync);
        app.sync_state.source_key = doc_key(DocKind::Template, &src.id);
        app.sync_state.target_key = doc_key(DocKind::Template, &src.id);

        let mut harness = Harness::new(app);
        harness.frame();
        assert_eq!(
            harness.app.sync_state.preview_error.as_deref(),
            Some("Source and target must be different documents.")
        );
        let has_same_doc_notice = harness.all(Role::Alert).into_iter().any(|el| {
            el.node
                .value()
                .is_some_and(|v| v.contains("Source and target must be different"))
                || el
                    .name()
                    .is_some_and(|n| n.contains("Source and target must be different"))
        });
        assert!(has_same_doc_notice, "expected same-doc warning in UI");

        harness.app.sync_state.target_key = doc_key(DocKind::Template, &dst.id);
        harness.app.sync_state.preview_cache_key = None;
        harness.frame();
        assert!(
            harness
                .app
                .sync_state
                .preview
                .as_ref()
                .unwrap()
                .target_will_create_file
        );
        let create_labels = harness
            .all(Role::Label)
            .into_iter()
            .filter(|el| el.name() == Some("Will create file"))
            .count();
        assert!(
            create_labels >= 1,
            "expected Will create file notice in sync workbench"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn filtered_bulk_select_excludes_hidden_rows() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("filtered-select");
        let src = template_store::create_template(&data_root, "Source").unwrap();
        let dst = template_store::create_template(&data_root, "Target").unwrap();

        let src_adapter = TemplateAdapter::new(data_root.clone(), src.id.clone());
        src_adapter
            .upsert_entry(&stdio_entry("alpha-add", "npx"))
            .unwrap();
        src_adapter
            .upsert_entry(&stdio_entry("alpha-same", "uvx"))
            .unwrap();
        src_adapter
            .upsert_entry(&stdio_entry("beta-overwrite", "node"))
            .unwrap();

        let dst_adapter = TemplateAdapter::new(data_root.clone(), dst.id.clone());
        dst_adapter
            .upsert_entry(&stdio_entry("alpha-same", "uvx"))
            .unwrap();
        dst_adapter
            .upsert_entry(&stdio_entry("beta-overwrite", "deno"))
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = mcp_core::scan::scan_all(&data_root).unwrap();
        app.sync_state.source_key = doc_key(DocKind::Template, &src.id);
        app.sync_state.target_key = doc_key(DocKind::Template, &dst.id);
        refresh_sync_preview(&mut app, true);
        // Initially both alpha-add and beta-overwrite are selected.
        assert!(app.sync_state.selected_names.contains("alpha-add"));
        assert!(app.sync_state.selected_names.contains("beta-overwrite"));

        // Narrow filter to "alpha" and click Select all -> beta-overwrite must be excluded.
        app.sync_state.filter_text = "alpha".into();
        select_all_sync_items(&mut app);
        assert_eq!(
            app.sync_state.selected_names,
            ["alpha-add".to_string(), "alpha-same".to_string()]
                .into_iter()
                .collect()
        );

        // Select changed under "alpha" -> only alpha-add is selected; beta-overwrite stays excluded.
        select_changed_sync_items(&mut app);
        assert_eq!(
            app.sync_state.selected_names,
            ["alpha-add".to_string()].into_iter().collect()
        );
        let summary = compute_sync_summary(
            app.sync_state.preview.as_ref().unwrap(),
            &app.sync_state.selected_names,
        );
        assert_eq!(summary.overwritten, 0);
        assert_eq!(summary.added, 1);

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
