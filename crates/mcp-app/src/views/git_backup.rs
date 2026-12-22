use std::collections::BTreeSet;

use cpui::{Align, IconName, TableColumn, Ui};
use mcp_core::git::{
    RestoreSelection, SnapshotChange, SnapshotChangeKind, SnapshotCommit, SnapshotItemKind,
};

use crate::app::McpManagerApp;
use crate::theme::{SemanticPalette, semantic_colors};
use crate::worker::WorkerCommand;

const HEADER_HEIGHT: f32 = 52.0;
const DEFAULT_HISTORY_WIDTH: f32 = 340.0;

#[derive(Debug, Clone)]
pub struct GitBackupState {
    pub commit_message: String,
    pub remote_url_buf: String,
    pub remote_url_dirty: bool,
    pub selected_sha: Option<String>,
    pub restore_selected: BTreeSet<(SnapshotItemKind, String)>,
    pub restore_confirm_open: bool,
    pub delete_target: Option<SnapshotCommit>,
    pub delete_confirm_open: bool,
    pub history_pane_width: f32,
}

impl Default for GitBackupState {
    fn default() -> Self {
        Self {
            commit_message: String::new(),
            remote_url_buf: String::new(),
            remote_url_dirty: false,
            selected_sha: None,
            restore_selected: BTreeSet::new(),
            restore_confirm_open: false,
            delete_target: None,
            delete_confirm_open: false,
            history_pane_width: DEFAULT_HISTORY_WIDTH,
        }
    }
}

pub fn format_snapshot_time(raw: &str) -> String {
    if raw.is_ascii() && raw.len() >= 16 && raw.as_bytes().get(10) == Some(&b'T') {
        format!("{} {}", &raw[0..10], &raw[11..16])
    } else {
        raw.to_string()
    }
}

fn change_meta(kind: SnapshotChangeKind, palette: SemanticPalette) -> (cpui::Color, String) {
    match kind {
        SnapshotChangeKind::Added => (palette.status_ok, cpui::t!("git-change-added").to_string()),
        SnapshotChangeKind::Modified => (
            palette.status_warn,
            cpui::t!("git-change-modified").to_string(),
        ),
        SnapshotChangeKind::Deleted => (
            palette.status_err,
            cpui::t!("git-change-deleted").to_string(),
        ),
        SnapshotChangeKind::Unchanged => (
            palette.status_idle,
            cpui::t!("git-change-unchanged").to_string(),
        ),
    }
}

fn is_restorable(change: &SnapshotChange) -> bool {
    change.change != SnapshotChangeKind::Added
}

pub fn render_git_backup(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);
    let busy = app.is_git_busy();

    let mut action_refresh = false;
    let mut action_create_snapshot = false;
    let mut action_save_remote = false;
    let mut action_pull = false;
    let mut action_push = false;
    let mut action_select_sha: Option<String> = None;
    let mut action_retry_diff: Option<String> = None;
    let mut action_clear_selection = false;
    let mut action_select_all_restore = false;
    let mut action_select_changed_restore = false;
    let mut action_select_none_restore = false;
    let mut action_open_restore_confirm = false;
    let mut action_open_delete_confirm: Option<String> = None;

    let status_ref = app.git_status.as_ref();
    let git_unavailable = status_ref.is_some_and(|s| !s.git_available);
    let has_remote = status_ref.is_some_and(|s| s.remote_url.is_some());
    let has_commits =
        !app.git_history.is_empty() || status_ref.is_some_and(|s| s.last_commit.is_some());
    let pending_count = status_ref.map_or(0, |s| s.pending_changes.len());
    let initialized = status_ref.is_some_and(|s| s.initialized);
    let last_commit = status_ref.and_then(|s| s.last_commit.clone());

    ui.column().fill().bg(t.background).children(|ui| {
        // 52px header with 1px hairline bottom.
        ui.row()
            .w_fill()
            .h(HEADER_HEIGHT)
            .px(16)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.icon(IconName::GitBranch)
                    .size(16)
                    .text_color(t.muted_foreground);
                ui.column().fill().gap(1).children(|ui| {
                    ui.text(cpui::t!("git-title"))
                        .text_size(14)
                        .font_semibold()
                        .truncate();
                    ui.text(cpui::t!("git-subtitle"))
                        .text_size(11)
                        .text_color(palette.text_tertiary)
                        .truncate();
                });
                if busy {
                    ui.spinner();
                }
                if ui
                    .button(cpui::t!("git-refresh"))
                    .ghost()
                    .small()
                    .icon(IconName::Refresh)
                    .disabled(busy)
                    .clicked()
                {
                    action_refresh = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        if git_unavailable {
            ui.column().fill().center().p(24).children(|ui| {
                ui.empty(cpui::t!("git-unavailable"))
                    .icon(IconName::Warning)
                    .description(cpui::t!("git-unavailable-hint"));
            });
            return;
        }

        // Status + Create Snapshot strip.
        ui.row()
            .w_fill()
            .px(16)
            .py(10)
            .gap(16)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                ui.row().gap(16).items_center().fill().children(|ui| {
                    // Last snapshot summary.
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.text(cpui::t!("git-last-snapshot"))
                            .text_sm()
                            .text_color(palette.text_tertiary);
                        if let Some(commit) = &last_commit {
                            ui.text(&commit.short_sha).text_sm().mono().font_medium();
                            ui.text(format_snapshot_time(&commit.timestamp))
                                .text_size(12)
                                .tabular_nums(true)
                                .text_color(t.muted_foreground);
                        } else if !initialized {
                            ui.text(cpui::t!("git-not-initialized")).text_sm().muted();
                        } else {
                            ui.text(cpui::t!("git-no-snapshot-yet")).text_sm().muted();
                        }
                    });

                    // Pending changes count dot.
                    ui.row().gap(6).items_center().children(|ui| {
                        let dot_color = if pending_count > 0 {
                            palette.status_warn
                        } else {
                            palette.status_ok
                        };
                        ui.column().size(6, 6).rounded_full().bg(dot_color);
                        let label = if pending_count > 0 {
                            cpui::t!("git-pending-count", count = pending_count).to_string()
                        } else {
                            cpui::t!("git-clean").to_string()
                        };
                        ui.text(&label).text_sm().tabular_nums(true);
                    });
                });

                ui.row().gap(8).items_center().children(|ui| {
                    if ui
                        .text_input(&mut app.git_state.commit_message)
                        .small()
                        .placeholder(cpui::t!("commit-message-placeholder"))
                        .w(240)
                        .submitted()
                        && !busy
                    {
                        action_create_snapshot = true;
                    }
                    if ui
                        .button(cpui::t!("create-snapshot"))
                        .primary()
                        .small()
                        .icon(IconName::GitCommit)
                        .disabled(busy)
                        .clicked()
                    {
                        action_create_snapshot = true;
                    }
                });
            });
        ui.row().w_fill().h(1).bg(t.border);

        // Remote URL bar.
        ui.row()
            .w_fill()
            .px(16)
            .py(8)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(cpui::t!("remote-url"))
                    .text_sm()
                    .font_medium()
                    .text_color(t.muted_foreground);
                if ui
                    .text_input(&mut app.git_state.remote_url_buf)
                    .small()
                    .mono()
                    .placeholder(cpui::t!("remote-url-placeholder"))
                    .w_fill()
                    .changed()
                {
                    app.git_state.remote_url_dirty = true;
                }
                if ui
                    .button(cpui::t!("save-remote"))
                    .outline()
                    .small()
                    .icon(IconName::Save)
                    .disabled(busy)
                    .clicked()
                {
                    action_save_remote = true;
                }
                if ui
                    .button(cpui::t!("pull"))
                    .outline()
                    .small()
                    .icon(IconName::DownloadLine)
                    .disabled(busy || !has_remote)
                    .clicked()
                {
                    action_pull = true;
                }
                if ui
                    .button(cpui::t!("push"))
                    .outline()
                    .small()
                    .icon(IconName::UploadLine)
                    .disabled(busy || !has_remote || !has_commits)
                    .clicked()
                {
                    action_push = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        let showing_inline_diff_error = app.git_state.selected_sha.as_deref().is_some_and(|sha| {
            !busy
                && app.git_error.is_some()
                && !app
                    .git_diff
                    .as_ref()
                    .is_some_and(|(diff_sha, _)| diff_sha == sha)
        });
        if let Some(err) = app.git_error.clone()
            && !showing_inline_diff_error
        {
            ui.column().w_fill().px(16).py(8).children(|ui| {
                ui.alert(err).danger();
            });
            ui.row().w_fill().h(1).bg(t.border);
        }

        // Split lower area: History table | Pending or Selected Commit Diff & Restore.
        let mut history_width = app.git_state.history_pane_width;
        ui.resizable(&mut history_width)
            .min(240.0)
            .max(560.0)
            .min_rest(320.0)
            .first(|ui| {
                render_history_pane(
                    app,
                    ui,
                    palette,
                    busy,
                    &mut action_select_sha,
                    &mut action_clear_selection,
                    &mut action_open_delete_confirm,
                );
            })
            .second(|ui| {
                render_detail_pane(
                    app,
                    ui,
                    is_dark,
                    palette,
                    busy,
                    &mut action_select_all_restore,
                    &mut action_select_changed_restore,
                    &mut action_select_none_restore,
                    &mut action_open_restore_confirm,
                    &mut action_open_delete_confirm,
                    &mut action_retry_diff,
                );
            });
        app.git_state.history_pane_width = history_width;
    });

    if action_refresh {
        let docs = app.docs.clone();
        app.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        app.send_git_command(WorkerCommand::GitLoadHistory);
    }
    if action_create_snapshot {
        let docs = app.docs.clone();
        let message = app.git_state.commit_message.trim().to_string();
        app.send_git_command(WorkerCommand::GitCreateSnapshot { docs, message });
    }
    if action_save_remote {
        let url = app.git_state.remote_url_buf.trim().to_string();
        app.send_git_command(WorkerCommand::GitSetRemote(url));
    }
    if action_pull {
        app.send_git_command(WorkerCommand::GitPull);
    }
    if action_push {
        app.send_git_command(WorkerCommand::GitPush);
    }
    if let Some(sha) = action_select_sha {
        app.git_error = None;
        app.git_state.selected_sha = Some(sha.clone());
        app.git_state.restore_selected.clear();
        let docs = app.docs.clone();
        app.send_git_command(WorkerCommand::GitDiffCommit { docs, sha });
    }
    if let Some(sha) = action_retry_diff {
        app.git_error = None;
        let docs = app.docs.clone();
        app.send_git_command(WorkerCommand::GitDiffCommit { docs, sha });
    }
    if action_clear_selection {
        app.git_state.selected_sha = None;
        app.git_state.restore_selected.clear();
    }
    if action_select_all_restore
        && let Some((diff_sha, changes)) = &app.git_diff
        && app.git_state.selected_sha.as_deref() == Some(diff_sha.as_str())
    {
        app.git_state.restore_selected = changes
            .iter()
            .filter(|c| is_restorable(c))
            .map(|c| (c.kind, c.id.clone()))
            .collect();
    }
    if action_select_changed_restore
        && let Some((diff_sha, changes)) = &app.git_diff
        && app.git_state.selected_sha.as_deref() == Some(diff_sha.as_str())
    {
        app.git_state.restore_selected = changes
            .iter()
            .filter(|c| {
                matches!(
                    c.change,
                    SnapshotChangeKind::Modified | SnapshotChangeKind::Deleted
                )
            })
            .map(|c| (c.kind, c.id.clone()))
            .collect();
    }
    if action_select_none_restore {
        app.git_state.restore_selected.clear();
    }
    if action_open_restore_confirm && !app.git_state.restore_selected.is_empty() {
        app.git_state.restore_confirm_open = true;
    }
    if let Some(sha) = action_open_delete_confirm {
        let target = app
            .git_history
            .iter()
            .find(|c| c.sha == sha)
            .cloned()
            .unwrap_or_else(|| SnapshotCommit {
                short_sha: sha.chars().take(7).collect(),
                sha,
                timestamp: String::new(),
                message: String::new(),
                item_count: 0,
            });
        app.git_state.delete_target = Some(target);
        app.git_state.delete_confirm_open = true;
    }
}

pub fn render_git_delete_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(target) = app.git_state.delete_target.clone() else {
        return;
    };
    let has_remote = app
        .git_status
        .as_ref()
        .is_some_and(|s| s.remote_url.is_some());
    let body = if has_remote {
        cpui::t!(
            "confirm-delete-snapshot-remote-body",
            id = target.short_sha.as_str(),
            message = target.message.as_str()
        )
    } else {
        cpui::t!(
            "confirm-delete-snapshot-body",
            id = target.short_sha.as_str(),
            message = target.message.as_str()
        )
    };
    let confirmed = ui
        .alert_dialog(
            "git-delete-confirm",
            cpui::t!("confirm-delete-snapshot-title"),
        )
        .description(body)
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("delete"))
        .danger()
        .confirmed();
    if confirmed {
        app.git_state.delete_target = None;
        app.send_git_command(WorkerCommand::GitDeleteSnapshot { sha: target.sha });
    }
}

pub fn render_git_restore_dialog(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let Some(sha) = app.git_state.selected_sha.clone() else {
        return;
    };
    let short_sha = app
        .git_history
        .iter()
        .find(|c| c.sha == sha)
        .map(|c| c.short_sha.clone())
        .unwrap_or_else(|| sha.chars().take(7).collect());
    let confirmed = ui
        .alert_dialog("git-restore-confirm", cpui::t!("confirm-restore-title"))
        .description(cpui::t!("confirm-restore-body", id = short_sha.as_str()))
        .cancel(cpui::t!("cancel"))
        .confirm(cpui::t!("restore-selected"))
        .danger()
        .confirmed();
    if confirmed {
        let selected: Vec<RestoreSelection> = app
            .git_state
            .restore_selected
            .iter()
            .map(|(kind, id)| RestoreSelection {
                kind: *kind,
                id: id.clone(),
            })
            .collect();
        let docs = app.docs.clone();
        app.send_git_command(WorkerCommand::GitRestore {
            docs,
            sha,
            selected,
        });
    }
}

fn render_history_pane(
    app: &McpManagerApp,
    ui: &mut Ui<'_>,
    palette: SemanticPalette,
    busy: bool,
    action_select_sha: &mut Option<String>,
    action_clear_selection: &mut bool,
    action_open_delete_confirm: &mut Option<String>,
) {
    let t = ui.theme();
    ui.column().fill().bg(t.background).children(|ui| {
        ui.row()
            .w_fill()
            .h(36)
            .px(14)
            .gap(8)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                ui.text(cpui::t!("snapshot-history"))
                    .text_size(12)
                    .font_semibold();
                ui.text(app.git_history.len())
                    .text_size(11)
                    .tabular_nums(true)
                    .text_color(palette.text_tertiary);
                ui.spacer();
                if app.git_state.selected_sha.is_some()
                    && ui
                        .button(cpui::t!("git-clear-selection"))
                        .ghost()
                        .small()
                        .clicked()
                {
                    *action_clear_selection = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);

        if app.git_history.is_empty() {
            ui.column().fill().center().p(20).children(|ui| {
                ui.empty(cpui::t!("no-snapshots")).icon(IconName::History);
            });
            return;
        }

        let mut table_theme = t;
        table_theme.radius = 0.0;
        table_theme.muted = palette.row_hover;

        let col_sha = cpui::t!("git-col-sha").to_string();
        let col_time = cpui::t!("git-col-time").to_string();
        let col_msg = cpui::t!("git-col-message").to_string();
        let col_items = cpui::t!("git-col-items").to_string();
        let columns = [
            TableColumn::new(&col_sha).w(74),
            TableColumn::new(&col_time).w(128),
            TableColumn::new(&col_msg).w_fill(),
            TableColumn::new(&col_items).w(54).align(Align::End),
        ];

        let mut selected_row = app
            .git_state
            .selected_sha
            .as_deref()
            .and_then(|sha| app.git_history.iter().position(|c| c.sha == sha));

        ui.column().fill().children(|ui| {
            ui.with_theme(table_theme, |ui| {
                let resp = ui
                    .table(&columns, app.git_history.len())
                    .h_fill()
                    .row_height(34)
                    .selected(&mut selected_row)
                    .show(|row, idx| {
                        let commit = &app.git_history[idx];
                        row.text(&commit.short_sha).mono().text_sm().font_medium();
                        row.text(format_snapshot_time(&commit.timestamp))
                            .text_size(12)
                            .tabular_nums(true)
                            .text_color(t.muted_foreground);
                        row.text(&commit.message).text_sm().truncate();
                        row.text(commit.item_count)
                            .text_sm()
                            .tabular_nums(true)
                            .text_color(t.muted_foreground);
                    });
                if resp.changed()
                    && let Some(idx) = selected_row
                    && let Some(commit) = app.git_history.get(idx)
                {
                    *action_select_sha = Some(commit.sha.clone());
                }
                let context_commit = selected_row
                    .and_then(|idx| app.git_history.get(idx))
                    .cloned();
                if let Some(commit) = context_commit {
                    let table_resp = resp.response();
                    ui.context_menu(&table_resp).children(|ui| {
                        if ui
                            .menu_item(cpui::t!("delete-snapshot"))
                            .icon(IconName::Trash)
                            .danger()
                            .disabled(busy)
                            .clicked()
                        {
                            *action_open_delete_confirm = Some(commit.sha.clone());
                        }
                    });
                }
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_detail_pane(
    app: &mut McpManagerApp,
    ui: &mut Ui<'_>,
    is_dark: bool,
    palette: SemanticPalette,
    busy: bool,
    action_select_all_restore: &mut bool,
    action_select_changed_restore: &mut bool,
    action_select_none_restore: &mut bool,
    action_open_restore_confirm: &mut bool,
    action_open_delete_confirm: &mut Option<String>,
    action_retry_diff: &mut Option<String>,
) {
    let t = ui.theme();
    let Some(selected_sha) = app.git_state.selected_sha.clone() else {
        // Pending changes view.
        let pending = app
            .git_status
            .as_ref()
            .map(|s| s.pending_changes.clone())
            .unwrap_or_default();
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .h(36)
                .px(14)
                .gap(8)
                .items_center()
                .bg(palette.sidebar_bg)
                .children(|ui| {
                    ui.text(cpui::t!("git-pending-title"))
                        .text_size(12)
                        .font_semibold();
                    ui.text(pending.len())
                        .text_size(11)
                        .tabular_nums(true)
                        .text_color(palette.text_tertiary);
                });
            ui.row().w_fill().h(1).bg(t.border);

            if pending.is_empty() {
                ui.column().fill().center().p(20).children(|ui| {
                    ui.empty(cpui::t!("git-clean"))
                        .icon(IconName::Check)
                        .description(cpui::t!("git-pending-empty"));
                    if !app.git_history.is_empty() {
                        ui.text(cpui::t!("git-select-commit-hint"))
                            .text_size(11)
                            .text_color(palette.text_tertiary);
                    }
                });
            } else {
                ui.scroll().fill().children(|ui| {
                    for change in &pending {
                        render_change_row(app, ui, change, is_dark, palette, None);
                        ui.row().w_fill().h(1).bg(t.border);
                    }
                });
            }
        });
        return;
    };

    // Selected commit diff & selective restore view.
    let short_sha = app
        .git_history
        .iter()
        .find(|c| c.sha == selected_sha)
        .map(|c| c.short_sha.clone())
        .unwrap_or_else(|| selected_sha.chars().take(7).collect());
    let matching_changes = app
        .git_diff
        .as_ref()
        .filter(|(sha, _)| sha == &selected_sha)
        .map(|(_, changes)| changes.clone());
    let selected_count = app.git_state.restore_selected.len();

    let mut toggles: Vec<((SnapshotItemKind, String), bool)> = Vec::new();
    ui.column().fill().bg(t.background).children(|ui| {
        ui.row()
            .w_fill()
            .h(36)
            .px(14)
            .gap(8)
            .items_center()
            .bg(palette.sidebar_bg)
            .children(|ui| {
                ui.icon(IconName::GitCompare)
                    .size(13)
                    .text_color(t.muted_foreground);
                ui.text(cpui::t!("git-diff-title", sha = short_sha.as_str()))
                    .text_size(12)
                    .font_semibold()
                    .mono()
                    .truncate();
                ui.spacer();
                if ui
                    .button(cpui::t!("delete-snapshot"))
                    .outline()
                    .small()
                    .icon(IconName::Trash)
                    .disabled(busy)
                    .clicked()
                {
                    *action_open_delete_confirm = Some(selected_sha.clone());
                }
                if ui
                    .button(cpui::t!("restore-selected"))
                    .primary()
                    .small()
                    .icon(IconName::RotateCcw)
                    .disabled(busy || selected_count == 0)
                    .clicked()
                {
                    *action_open_restore_confirm = true;
                }
            });
        ui.row().w_fill().h(1).bg(t.border);
        if matching_changes.is_some() {
            ui.row()
                .w_fill()
                .h(32)
                .px(10)
                .gap(4)
                .items_center()
                .children(|ui| {
                    if ui.button(cpui::t!("select-all")).ghost().small().clicked() {
                        *action_select_all_restore = true;
                    }
                    if ui
                        .button(cpui::t!("select-changed"))
                        .ghost()
                        .small()
                        .clicked()
                    {
                        *action_select_changed_restore = true;
                    }
                    if ui.button(cpui::t!("select-none")).ghost().small().clicked() {
                        *action_select_none_restore = true;
                    }
                });
            ui.row().w_fill().h(1).bg(t.border);
        }

        match matching_changes {
            Some(changes) if changes.is_empty() => {
                ui.column().fill().center().p(20).children(|ui| {
                    ui.empty(cpui::t!("git-diff-empty"))
                        .icon(IconName::GitCompare);
                });
            }
            Some(changes) => {
                ui.scroll().fill().children(|ui| {
                    for change in &changes {
                        let key = (change.kind, change.id.clone());
                        let mut checked = app.git_state.restore_selected.contains(&key);
                        render_change_row(app, ui, change, is_dark, palette, Some(&mut checked));
                        if checked != app.git_state.restore_selected.contains(&key) {
                            toggles.push((key, checked));
                        }
                        ui.row().w_fill().h(1).bg(t.border);
                    }
                });
            }
            None if !busy && app.git_error.is_some() => {
                let err = app.git_error.clone().unwrap_or_default();
                ui.column().fill().center().p(20).gap(12).children(|ui| {
                    ui.alert(err).title(cpui::t!("git-diff-error")).danger();
                    if ui
                        .button(cpui::t!("retry"))
                        .outline()
                        .small()
                        .icon(IconName::Refresh)
                        .clicked()
                    {
                        *action_retry_diff = Some(selected_sha.clone());
                    }
                });
            }
            None => {
                ui.column().fill().center().gap(8).children(|ui| {
                    ui.spinner();
                    ui.text(cpui::t!("loading")).text_sm().muted();
                });
            }
        }
    });

    for (key, checked) in toggles {
        if checked {
            app.git_state.restore_selected.insert(key);
        } else {
            app.git_state.restore_selected.remove(&key);
        }
    }
}

fn render_change_row(
    app: &McpManagerApp,
    ui: &mut Ui<'_>,
    change: &SnapshotChange,
    is_dark: bool,
    palette: SemanticPalette,
    checkbox: Option<&mut bool>,
) {
    let t = ui.theme();
    let (dot_color, status_label) = change_meta(change.change, palette);
    let kind_label = match change.kind {
        SnapshotItemKind::Agent => cpui::t!("kind-agent").to_string(),
        SnapshotItemKind::Template => cpui::t!("kind-template").to_string(),
    };
    let restorable = is_restorable(change);
    let has_checkbox = checkbox.is_some();

    ui.row()
        .w_fill()
        .h(38)
        .px(14)
        .gap(10)
        .items_center()
        .children(|ui| {
            if let Some(checked) = checkbox {
                ui.checkbox(checked, "")
                    .aria_label(&change.display_name)
                    .disabled(!restorable);
            }
            if change.kind == SnapshotItemKind::Agent
                && let Some(bitmap) = app
                    .brand_for_agent(&change.id)
                    .and_then(|brand| app.logos.for_brand(brand, is_dark))
            {
                ui.image(bitmap).size(16, 16);
            } else {
                ui.icon(IconName::FileJson)
                    .size(15)
                    .text_color(t.muted_foreground);
            }

            ui.text(&change.display_name)
                .text_sm()
                .font_medium()
                .truncate();
            ui.text(&kind_label)
                .text_size(11)
                .text_color(palette.text_tertiary);

            ui.spacer();

            if !restorable && has_checkbox {
                ui.text(cpui::t!("git-not-in-snapshot"))
                    .text_size(11)
                    .text_color(palette.text_tertiary);
            } else if let Some(detail) = &change.detail {
                ui.text(detail)
                    .text_size(11)
                    .mono()
                    .text_color(t.muted_foreground)
                    .truncate();
            }

            ui.row()
                .gap(6)
                .items_center()
                .w(84)
                .justify_end()
                .children(|ui| {
                    ui.column().size(6, 6).rounded_full().bg(dot_color);
                    ui.text(&status_label).text_sm();
                });
        });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cpui::accesskit::Role;
    use cpui_test::Harness;
    use mcp_core::git::{GitRepoStatus, SnapshotCommit};

    use super::*;
    use crate::app::NavTarget;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mcp-git-view-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    #[test]
    fn git_backup_shows_calm_unavailable_state_without_broken_controls() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("unavailable");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::GitBackup);
        app.git_status = Some(GitRepoStatus {
            git_available: false,
            initialized: false,
            remote_url: None,
            last_commit: None,
            pending_changes: Vec::new(),
        });

        let mut harness = Harness::new(app);
        harness.resize(1200, 800);
        assert!(harness.find(Role::Label, "Git is not available").is_some());
        assert!(harness.find(Role::Button, "Create snapshot").is_none());
        assert!(harness.find(Role::Button, "Push").is_none());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn git_backup_renders_history_diff_and_restore_selection() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("history");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::GitBackup);
        let commit = SnapshotCommit {
            sha: "1234567890abcdef".into(),
            short_sha: "1234567".into(),
            timestamp: "2026-12-21T06:30:00Z".into(),
            message: "Before MCP upgrade".into(),
            item_count: 2,
        };
        app.git_status = Some(GitRepoStatus {
            git_available: true,
            initialized: true,
            remote_url: Some("https://example.com/backup.git".into()),
            last_commit: Some(commit.clone()),
            pending_changes: vec![SnapshotChange {
                kind: SnapshotItemKind::Agent,
                id: "cursor".into(),
                display_name: "Cursor".into(),
                change: SnapshotChangeKind::Modified,
                detail: Some("1 -> 2 server(s)".into()),
            }],
        });
        app.git_history = vec![commit.clone()];
        app.git_state.selected_sha = Some(commit.sha.clone());
        app.git_diff = Some((
            commit.sha.clone(),
            vec![
                SnapshotChange {
                    kind: SnapshotItemKind::Agent,
                    id: "cursor".into(),
                    display_name: "Cursor".into(),
                    change: SnapshotChangeKind::Modified,
                    detail: Some("1 -> 2 server(s)".into()),
                },
                SnapshotChange {
                    kind: SnapshotItemKind::Template,
                    id: "tpl-new".into(),
                    display_name: "New Template".into(),
                    change: SnapshotChangeKind::Added,
                    detail: Some("new template".into()),
                },
            ],
        ));

        let mut harness = Harness::new(app);
        harness.resize(1200, 800);
        let sha_labels = harness
            .all(Role::Label)
            .into_iter()
            .filter(|el| el.name() == Some("1234567"))
            .count();
        assert_eq!(
            sha_labels, 2,
            "expected short SHA in status bar and history table"
        );
        assert!(harness.find(Role::Label, "Before MCP upgrade").is_some());
        assert!(harness.find(Role::Label, "Cursor").is_some());
        assert!(harness.find(Role::Label, "Not in snapshot").is_some());

        // Select changed only checks restorable Modified/Deleted items, never Added.
        harness.click(Role::Button, "Select changed");
        assert!(
            harness
                .app
                .git_state
                .restore_selected
                .contains(&(SnapshotItemKind::Agent, "cursor".into()))
        );
        assert!(
            !harness
                .app
                .git_state
                .restore_selected
                .contains(&(SnapshotItemKind::Template, "tpl-new".into()))
        );

        // Clicking Restore selected opens confirmation dialog.
        harness.click(Role::Button, "Restore selected");
        harness.frame();
        assert!(
            harness
                .all(Role::Dialog)
                .into_iter()
                .chain(harness.all(Role::Label))
                .any(|el| el.name() == Some("Restore snapshot?")),
            "expected Restore snapshot? alert dialog"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn format_snapshot_time_formats_iso8601_compactly() {
        assert_eq!(
            format_snapshot_time("2026-12-21T06:30:45+00:00"),
            "2026-12-21 06:30"
        );
        assert_eq!(format_snapshot_time("short"), "short");
        let non_ascii = "éééééTéééééé";
        assert_eq!(format_snapshot_time(non_ascii), non_ascii);
    }

    #[test]
    fn git_backup_shows_diff_error_and_retry_instead_of_infinite_spinner() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("diff-error");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::GitBackup);
        let commit = SnapshotCommit {
            sha: "deadbeef12345678".into(),
            short_sha: "deadbef".into(),
            timestamp: "2026-12-21T06:30:00Z".into(),
            message: "Broken snapshot".into(),
            item_count: 1,
        };
        app.git_status = Some(GitRepoStatus {
            git_available: true,
            initialized: true,
            remote_url: None,
            last_commit: Some(commit.clone()),
            pending_changes: Vec::new(),
        });
        app.git_history = vec![commit.clone()];
        app.git_state.selected_sha = Some(commit.sha);
        app.git_diff = None;
        app.git_in_flight = 0;
        app.git_error = Some("snapshot tree missing".into());

        let mut harness = Harness::new(app);
        harness.resize(1200, 800);
        assert!(harness.find(Role::Label, "Loading…").is_none());
        assert!(harness.find(Role::Button, "Retry").is_some());
        let has_err = harness.all(Role::Alert).into_iter().any(|el| {
            el.node
                .value()
                .is_some_and(|v| v.contains("snapshot tree missing"))
        });
        assert!(has_err, "expected diff error message in alert");
        assert_eq!(
            harness.all(Role::Alert).len(),
            1,
            "diff error must not duplicate in top banner and diff pane"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn git_backup_delete_snapshot_opens_confirm_dialog_and_handles_deleted_event() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("delete-snapshot");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::GitBackup);
        let commit = SnapshotCommit {
            sha: "abcdef1234567890".into(),
            short_sha: "abcdef1".into(),
            timestamp: "2026-12-21T08:00:00Z".into(),
            message: "Old snapshot".into(),
            item_count: 1,
        };
        app.git_status = Some(GitRepoStatus {
            git_available: true,
            initialized: true,
            remote_url: Some("https://example.com/backup.git".into()),
            last_commit: Some(commit.clone()),
            pending_changes: Vec::new(),
        });
        app.git_history = vec![commit.clone()];
        app.git_state.selected_sha = Some(commit.sha.clone());
        app.git_diff = Some((commit.sha.clone(), Vec::new()));

        let mut harness = Harness::new(app);
        harness.resize(1200, 800);

        // Clicking Delete snapshot opens danger confirmation dialog mentioning remote history rewrite.
        harness.click(Role::Button, "Delete snapshot");
        harness.frame();
        assert!(
            harness
                .all(Role::Dialog)
                .into_iter()
                .chain(harness.all(Role::Label))
                .any(|el| el.name() == Some("Delete snapshot?")),
            "expected Delete snapshot? alert dialog"
        );
        assert!(
            harness.all(Role::Label).into_iter().any(|el| {
                el.name()
                    .is_some_and(|text| text.contains("abcdef1") && text.contains("remote"))
            }),
            "expected remote warning with short sha in delete confirm body"
        );

        // Handling GitSnapshotDeleted clears selection, diff, and removes the deleted commit.
        harness.app.git_in_flight = 1;
        harness
            .app
            .handle_worker_event(crate::worker::WorkerEvent::GitSnapshotDeleted {
                sha: commit.sha.clone(),
                result: Ok(()),
            });
        assert_eq!(harness.app.git_in_flight, 0);
        assert!(harness.app.git_state.selected_sha.is_none());
        assert!(harness.app.git_diff.is_none());
        assert!(harness.app.git_history.is_empty());

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
