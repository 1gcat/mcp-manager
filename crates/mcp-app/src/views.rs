pub mod dialogs;
pub mod document;
pub mod git_backup;
pub mod inspector;
pub mod settings;
pub mod sidebar;
pub mod sync;

use cpui::{IconName, Ui};

use crate::app::{McpManagerApp, NavTarget};

pub use dialogs::{render_dialogs, render_quick_jump};

pub fn render_unsupported_gate(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.column().fill().center().bg(t.background).children(|ui| {
        ui.empty(cpui::t!("platform-unsupported-title"))
            .icon(IconName::Monitor)
            .description(cpui::t!("platform-unsupported-body"));
    });
}

pub fn render_main_content(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    match app.nav.clone() {
        Some(NavTarget::Document { .. }) => document::render_document_workspace(app, ui),
        Some(NavTarget::Sync) => sync::render_sync_workbench(app, ui),
        Some(NavTarget::GitBackup) => git_backup::render_git_backup(app, ui),
        Some(NavTarget::Settings) => settings::render_settings(app, ui),
        None => {
            ui.column().fill().center().children(|ui| {
                ui.empty(cpui::t!("empty-select-title"))
                    .icon(IconName::Server)
                    .description(cpui::t!("empty-select-body"));
            });
        }
    }
}
