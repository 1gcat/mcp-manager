use cpui::{Align, CursorIcon, IconName, Side, Ui};
use mcp_core::domain::{DocKind, DocRef, ThemeMode, normalize_locale};

use crate::app::{McpManagerApp, NavTarget};
use crate::theme::semantic_colors;

const SIDEBAR_WIDTH: f32 = 224.0;

pub fn render_sidebar(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);

    // Override `muted` inside the sidebar item scope so cpui's `Style::item`
    // renders `row_active` instead of matching `sidebar_bg`.
    let mut item_theme = t;
    item_theme.muted = palette.row_active;

    let detected_agents: Vec<DocRef> = app
        .docs
        .iter()
        .filter(|doc| doc.kind == DocKind::Agent && doc.present)
        .cloned()
        .collect();
    let missing_agents: Vec<DocRef> = app
        .docs
        .iter()
        .filter(|doc| doc.kind == DocKind::Agent && !doc.present)
        .cloned()
        .collect();
    let templates: Vec<DocRef> = app
        .docs
        .iter()
        .filter(|doc| doc.kind == DocKind::Template)
        .cloned()
        .collect();

    let mut next_nav = app.nav.clone();
    let mut toggle_missing = false;
    let mut open_quick_jump = false;
    let mut open_create_template = false;
    let mut do_rescan = false;
    let mut next_theme: Option<ThemeMode> = None;
    let mut next_locale: Option<&'static str> = None;

    ui.column()
        .w(SIDEBAR_WIDTH)
        .h_fill()
        .bg(palette.sidebar_bg)
        .children(|ui| {
            // Top quick-jump trigger.
            ui.column().w_fill().p(8).pb(6).children(|ui| {
                let jump_box = ui
                    .row()
                    .w_fill()
                    .h(30)
                    .px(8)
                    .gap(6)
                    .items_center()
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded_md()
                    .hover(|s| s.border(1, t.border_strong));
                let (_, resp) = jump_box.children_with_response(|ui| {
                    ui.icon(IconName::Search)
                        .size(13)
                        .text_color(palette.text_tertiary);
                    ui.text(cpui::t!("jump")).text_sm().muted().truncate();
                    ui.spacer();
                    let hint = if cfg!(target_os = "macos") {
                        "⌘K"
                    } else {
                        "Ctrl K"
                    };
                    ui.kbd(hint);
                });
                if resp.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if resp.clicked() {
                    open_quick_jump = true;
                }
            });

            // Scrollable navigation body.
            ui.scroll().fill().px(8).py(2).children(|ui| {
                ui.with_theme(item_theme, |ui| {
                    // AGENTS group header.
                    ui.row()
                        .w_fill()
                        .px(8)
                        .pt(8)
                        .pb(4)
                        .items_center()
                        .children(|ui| {
                            ui.text(cpui::t!("agents").to_string().to_uppercase())
                                .text_size(11)
                                .font_semibold()
                                .text_color(palette.text_tertiary);
                            ui.spacer();
                            ui.text(detected_agents.len())
                                .text_size(11)
                                .tabular_nums(true)
                                .text_color(palette.text_tertiary);
                        });

                    for doc in &detected_agents {
                        ui.key(&doc.id, |ui| {
                            render_doc_row(app, ui, &mut next_nav, doc, is_dark, false);
                        });
                    }

                    // Collapsible "not installed (N)" fold.
                    if !missing_agents.is_empty() {
                        ui.key("missing-agents", |ui| {
                            let chevron = if app.show_missing_agents {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            };
                            let label =
                                format!("{} ({})", cpui::t!("not-installed"), missing_agents.len());
                            let row = ui
                                .row()
                                .w_fill()
                                .h(26)
                                .px(8)
                                .gap(6)
                                .mt(2)
                                .items_center()
                                .rounded_sm()
                                .hover(|s| s.bg(palette.row_hover));
                            let (_, resp) = row.children_with_response(|ui| {
                                ui.icon(chevron).size(12).text_color(palette.text_tertiary);
                                ui.text(&label)
                                    .text_sm()
                                    .text_color(palette.text_tertiary)
                                    .truncate();
                            });
                            if resp.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if resp.clicked() {
                                toggle_missing = true;
                            }

                            if app.show_missing_agents {
                                for doc in &missing_agents {
                                    ui.key(&doc.id, |ui| {
                                        render_doc_row(app, ui, &mut next_nav, doc, is_dark, true);
                                    });
                                }
                            }
                        });
                    }

                    // TEMPLATES group header + inline '+' button.
                    ui.row()
                        .w_fill()
                        .px(8)
                        .pt(12)
                        .pb(4)
                        .items_center()
                        .gap(6)
                        .children(|ui| {
                            ui.text(cpui::t!("templates").to_string().to_uppercase())
                                .text_size(11)
                                .font_semibold()
                                .text_color(palette.text_tertiary);
                            ui.text(templates.len())
                                .text_size(11)
                                .tabular_nums(true)
                                .text_color(palette.text_tertiary);
                            ui.spacer();
                            let add = ui
                                .button(cpui::t!("new-template"))
                                .ghost()
                                .small()
                                .icon(IconName::Plus)
                                .icon_only()
                                .tooltip(cpui::t!("new-template"))
                                .aria_label(cpui::t!("new-template"));
                            if add.clicked() {
                                open_create_template = true;
                            }
                        });

                    if templates.is_empty() {
                        ui.row().w_fill().px(8).py(4).children(|ui| {
                            ui.text(cpui::t!("template-empty-title"))
                                .text_sm()
                                .text_color(palette.text_tertiary)
                                .truncate();
                        });
                    } else {
                        for doc in &templates {
                            ui.key(&doc.id, |ui| {
                                render_doc_row(app, ui, &mut next_nav, doc, is_dark, false);
                            });
                        }
                    }

                    // Hairline divider before workflow items.
                    ui.row().w_fill().h(1).bg(t.border).my(8);

                    ui.key("workflows", |ui| {
                        let mut current = next_nav.clone();
                        if ui
                            .sidebar_item(
                                &mut current,
                                Some(NavTarget::Sync),
                                cpui::t!("sync-workbench"),
                            )
                            .icon(IconName::ArrowLeftRight)
                            .changed()
                        {
                            next_nav = current;
                        }

                        let has_pending = app.has_pending_git_changes();
                        ui.row().w_fill().items_center().children(|ui| {
                            let mut git_current = next_nav.clone();
                            if ui
                                .sidebar_item(
                                    &mut git_current,
                                    Some(NavTarget::GitBackup),
                                    cpui::t!("git-snapshots"),
                                )
                                .icon(IconName::GitBranch)
                                .changed()
                            {
                                next_nav = git_current;
                            }
                            if has_pending {
                                ui.column()
                                    .size(6, 6)
                                    .rounded_full()
                                    .bg(palette.status_warn)
                                    .absolute()
                                    .right(10)
                                    .top((t.row_height - 6.0).max(0.0) / 2.0);
                            }
                        });

                        let has_update = app.has_available_update();
                        ui.row().w_fill().items_center().children(|ui| {
                            let mut settings_current = next_nav.clone();
                            if ui
                                .sidebar_item(
                                    &mut settings_current,
                                    Some(NavTarget::Settings),
                                    cpui::t!("settings"),
                                )
                                .icon(IconName::Settings)
                                .changed()
                            {
                                next_nav = settings_current;
                            }
                            if has_update {
                                ui.column()
                                    .size(6, 6)
                                    .rounded_full()
                                    .bg(palette.status_ok)
                                    .absolute()
                                    .right(10)
                                    .top((t.row_height - 6.0).max(0.0) / 2.0);
                            }
                        });
                    });
                });
            });

            // Fixed bottom footer with top hairline: Rescan + 3-state Theme + 3-state Language.
            ui.row().w_fill().h(1).bg(t.border);
            ui.row()
                .w_fill()
                .px(8)
                .py(7)
                .gap(4)
                .items_center()
                .children(|ui| {
                    let rescan_label = if app.scanning {
                        cpui::t!("scanning")
                    } else {
                        cpui::t!("rescan")
                    };
                    if ui
                        .button(rescan_label)
                        .ghost()
                        .small()
                        .icon(IconName::Refresh)
                        .icon_only()
                        .disabled(app.scanning)
                        .tooltip(cpui::t!("rescan"))
                        .aria_label(cpui::t!("rescan"))
                        .clicked()
                    {
                        do_rescan = true;
                    }

                    ui.spacer();

                    let (theme_icon, theme_text) = match app.config.theme {
                        ThemeMode::System => (IconName::Monitor, cpui::t!("theme-auto")),
                        ThemeMode::Light => (IconName::Sun, cpui::t!("theme-light")),
                        ThemeMode::Dark => (IconName::Moon, cpui::t!("theme-dark")),
                    };
                    let theme_btn = ui
                        .button(theme_text)
                        .ghost()
                        .small()
                        .icon(theme_icon)
                        .tooltip(cpui::t!("theme-label"))
                        .response();
                    ui.dropdown_menu(&theme_btn)
                        .side(Side::Top)
                        .align(Align::End)
                        .children(|ui| {
                            if ui
                                .menu_item(cpui::t!("theme-auto"))
                                .icon(IconName::Monitor)
                                .checked(app.config.theme == ThemeMode::System)
                                .clicked()
                            {
                                next_theme = Some(ThemeMode::System);
                            }
                            if ui
                                .menu_item(cpui::t!("theme-light"))
                                .icon(IconName::Sun)
                                .checked(app.config.theme == ThemeMode::Light)
                                .clicked()
                            {
                                next_theme = Some(ThemeMode::Light);
                            }
                            if ui
                                .menu_item(cpui::t!("theme-dark"))
                                .icon(IconName::Moon)
                                .checked(app.config.theme == ThemeMode::Dark)
                                .clicked()
                            {
                                next_theme = Some(ThemeMode::Dark);
                            }
                        });

                    let norm_locale = normalize_locale(&app.config.locale);
                    let lang_short = match norm_locale {
                        "zh-CN" => "中文",
                        "en-US" => "EN",
                        _ => "Auto",
                    };
                    let lang_btn = ui
                        .button(lang_short)
                        .ghost()
                        .small()
                        .icon(IconName::Globe)
                        .tooltip(cpui::t!("lang-label"))
                        .response();
                    ui.dropdown_menu(&lang_btn)
                        .side(Side::Top)
                        .align(Align::End)
                        .children(|ui| {
                            if ui
                                .menu_item(cpui::t!("lang-system"))
                                .checked(norm_locale == "system")
                                .clicked()
                            {
                                next_locale = Some("system");
                            }
                            if ui
                                .menu_item(cpui::t!("lang-zh"))
                                .checked(norm_locale == "zh-CN")
                                .clicked()
                            {
                                next_locale = Some("zh-CN");
                            }
                            if ui
                                .menu_item(cpui::t!("lang-en"))
                                .checked(norm_locale == "en-US")
                                .clicked()
                            {
                                next_locale = Some("en-US");
                            }
                        });
                });
        });

    if open_quick_jump {
        app.quick_jump_open = true;
    }
    if open_create_template {
        app.create_template_open = true;
    }
    if toggle_missing {
        app.set_show_missing_agents(!app.show_missing_agents);
    }
    if next_nav != app.nav
        && let Some(target) = next_nav
    {
        app.select_nav(target);
    }
    if do_rescan {
        app.trigger_rescan();
    }
    if let Some(mode) = next_theme
        && let Err(err) = app.set_theme_mode(mode)
    {
        app.push_toast(crate::app::ToastTone::Danger, err, None);
    }
    if let Some(locale) = next_locale
        && let Err(err) = app.set_locale_pref(locale)
    {
        app.push_toast(crate::app::ToastTone::Danger, err, None);
    }
}

fn render_doc_row(
    app: &McpManagerApp,
    ui: &mut Ui<'_>,
    next_nav: &mut Option<NavTarget>,
    doc: &DocRef,
    is_dark: bool,
    dimmed: bool,
) {
    let target = NavTarget::Document {
        kind: doc.kind,
        id: doc.id.clone(),
    };
    let count_text = match doc.entry_count {
        Some(n) => n.to_string(),
        None => cpui::t!("em-dash").to_string(),
    };

    let render = |ui: &mut Ui<'_>| {
        let mut current = next_nav.clone();
        let item = ui.sidebar_item(&mut current, Some(target), &doc.display_name);
        let item = if doc.kind == DocKind::Agent
            && let Some(bitmap) = app
                .brand_for_agent(&doc.id)
                .and_then(|brand| app.logos.for_brand(brand, is_dark))
        {
            item.icon(bitmap)
        } else if doc.kind == DocKind::Agent {
            item.icon(IconName::Server)
        } else {
            item.icon(IconName::FileJson)
        };
        if item.badge(&count_text).changed() {
            *next_nav = current;
        }
    };

    if dimmed {
        ui.column().w_fill().opacity(0.62).children(render);
    } else {
        render(ui);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cpui_test::{Harness, Role};
    use mcp_core::git::{GitRepoStatus, SnapshotChange, SnapshotChangeKind, SnapshotItemKind};

    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mcp-sidebar-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    #[test]
    fn sidebar_switches_to_workflow_pages_without_worker() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("workflows");
        let app = McpManagerApp::new(data_root.clone(), false);
        let mut harness = Harness::new(app);

        harness.click(Role::Link, "Sync Workbench");
        assert_eq!(harness.app.nav, Some(NavTarget::Sync));

        harness.click(Role::Link, "Git Snapshots");
        assert_eq!(harness.app.nav, Some(NavTarget::GitBackup));

        harness.click(Role::Link, "Settings");
        assert_eq!(harness.app.nav, Some(NavTarget::Settings));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn sidebar_tracks_pending_git_changes_flag() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("git-dot");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        assert!(!app.has_pending_git_changes());
        app.git_status = Some(GitRepoStatus {
            git_available: true,
            initialized: true,
            remote_url: None,
            last_commit: None,
            pending_changes: vec![SnapshotChange {
                kind: SnapshotItemKind::Template,
                id: "t1".into(),
                display_name: "Demo".into(),
                change: SnapshotChangeKind::Added,
                detail: None,
            }],
        });
        assert!(app.has_pending_git_changes());

        // Renders cleanly with amber dot present.
        let _harness = Harness::new(app);
        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn sidebar_renders_with_available_update_indicator() {
        use mcp_core::updater::{ReleaseInfo, UpdateState};

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("update-dot");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        assert!(!app.has_available_update());
        app.update_state = UpdateState::Available(ReleaseInfo {
            version: "9.9.0".into(),
            tag_name: "v9.9.0".into(),
            release_url: "https://github.com/1gcat/mcp-manager/releases/tag/v9.9.0".into(),
            published_at: None,
            notes: String::new(),
        });
        assert!(app.has_available_update());

        let mut harness = Harness::new(app);
        harness.frame();
        assert!(harness.find(Role::Link, "Settings").is_some());
        let _ = std::fs::remove_dir_all(&data_root);
    }
}
