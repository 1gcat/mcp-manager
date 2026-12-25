use std::path::Path;

use cpui::{Align, IconName, TableColumn, Ui};
use mcp_core::app_config::save_app_config;
use mcp_core::domain::{DocKind, DocRef, ThemeMode, normalize_locale};
use mcp_core::platform;
use mcp_core::updater::{RELEASES_URL, UpdateState};

use crate::app::{McpManagerApp, ToastTone};
use crate::theme::{SemanticPalette, semantic_colors};
use crate::views::document::format_badge_label;
use crate::worker::{MIN_SCAN_INTERVAL_MS, WorkerCommand};

pub use mcp_core::app_config::{MAX_PROBE_TIMEOUT_MS, MIN_PROBE_TIMEOUT_MS};

const HEADER_HEIGHT: f32 = 52.0;
const CONTENT_MAX_WIDTH: f32 = 720.0;

#[derive(Debug, Clone, Default)]
pub struct SettingsState {
    pub scan_interval_buf: String,
    pub probe_timeout_buf: String,
    pub initialized: bool,
    pub scan_interval_error: Option<String>,
    pub probe_timeout_error: Option<String>,
}

pub fn ensure_settings_initialized(app: &mut McpManagerApp) {
    if !app.settings_state.initialized {
        app.settings_state.scan_interval_buf = app.config.scan_interval_ms.to_string();
        app.settings_state.probe_timeout_buf = app.config.probe_timeout_ms.to_string();
        app.settings_state.scan_interval_error = None;
        app.settings_state.probe_timeout_error = None;
        app.settings_state.initialized = true;
    }
}

pub fn reset_timing_buffers(app: &mut McpManagerApp) {
    app.settings_state.scan_interval_buf = app.config.scan_interval_ms.to_string();
    app.settings_state.probe_timeout_buf = app.config.probe_timeout_ms.to_string();
    app.settings_state.scan_interval_error = None;
    app.settings_state.probe_timeout_error = None;
}

pub fn validate_timing_inputs(
    scan_raw: &str,
    timeout_raw: &str,
) -> (Result<u64, String>, Result<u64, String>) {
    let scan_res = match scan_raw.trim().parse::<u64>() {
        Ok(0) | Err(_) => Err(cpui::t!("interval-invalid").to_string()),
        Ok(ms) if ms < MIN_SCAN_INTERVAL_MS => {
            Err(cpui::t!("interval-min", ms = MIN_SCAN_INTERVAL_MS).to_string())
        }
        Ok(ms) => Ok(ms),
    };

    let timeout_res = match timeout_raw.trim().parse::<u64>() {
        Ok(0) | Err(_) => Err(cpui::t!("interval-invalid").to_string()),
        Ok(ms) if ms < MIN_PROBE_TIMEOUT_MS => {
            Err(cpui::t!("timeout-min", ms = MIN_PROBE_TIMEOUT_MS).to_string())
        }
        Ok(ms) if ms > MAX_PROBE_TIMEOUT_MS => {
            Err(cpui::t!("timeout-max", ms = MAX_PROBE_TIMEOUT_MS).to_string())
        }
        Ok(ms) => Ok(ms),
    };

    (scan_res, timeout_res)
}

pub fn save_timing_settings(app: &mut McpManagerApp) -> Result<(u64, u64), String> {
    let (scan_res, timeout_res) = validate_timing_inputs(
        &app.settings_state.scan_interval_buf,
        &app.settings_state.probe_timeout_buf,
    );
    app.settings_state.scan_interval_error = scan_res.as_ref().err().cloned();
    app.settings_state.probe_timeout_error = timeout_res.as_ref().err().cloned();

    let scan_ms = scan_res?;
    let timeout_ms = timeout_res?;

    let mut next_config = app.config.clone();
    next_config.scan_interval_ms = scan_ms;
    next_config.probe_timeout_ms = timeout_ms;
    if let Err(err) = save_app_config(&app.data_root, &next_config) {
        let msg = err.to_string();
        app.push_toast(ToastTone::Danger, msg.clone(), None);
        return Err(msg);
    }
    app.config = next_config;

    if let Some(worker) = &app.worker {
        worker.send(WorkerCommand::UpdateScanInterval(scan_ms));
    }
    app.push_toast(
        ToastTone::Success,
        cpui::t!("settings-saved").to_string(),
        None,
    );
    Ok((scan_ms, timeout_ms))
}

fn format_seconds_readout(raw: &str) -> Option<String> {
    let ms = raw.trim().parse::<u64>().ok()?;
    if ms == 0 {
        return None;
    }
    let unit = cpui::t!("seconds");
    if ms.is_multiple_of(1000) {
        Some(format!("{} {unit}", ms / 1000))
    } else {
        Some(format!("{:.1} {unit}", ms as f64 / 1000.0))
    }
}

pub fn render_settings(app: &mut McpManagerApp, ui: &mut Ui<'_>) {
    ensure_settings_initialized(app);

    let t = ui.theme();
    let is_dark = t.is_dark();
    let palette = semantic_colors(is_dark);

    let agents: Vec<DocRef> = app
        .docs
        .iter()
        .filter(|doc| doc.kind == DocKind::Agent)
        .cloned()
        .collect();

    let mut next_theme: Option<ThemeMode> = None;
    let mut next_locale: Option<&'static str> = None;
    let mut next_show_missing: Option<bool> = None;
    let mut next_check_update_on_startup: Option<bool> = None;
    let mut action_save_timing = false;
    let mut action_reset_timing = false;
    let mut action_check_updates = false;
    let mut action_open_url: Option<String> = None;
    let mut action_reveal_data = false;
    let mut action_reveal_agent: Option<String> = None;

    let (scan_valid, timeout_valid) = validate_timing_inputs(
        &app.settings_state.scan_interval_buf,
        &app.settings_state.probe_timeout_buf,
    );
    let timing_dirty = app.settings_state.scan_interval_buf.trim()
        != app.config.scan_interval_ms.to_string()
        || app.settings_state.probe_timeout_buf.trim() != app.config.probe_timeout_ms.to_string();
    let timing_ok = scan_valid.is_ok() && timeout_valid.is_ok();
    app.settings_state.scan_interval_error = scan_valid.err();
    app.settings_state.probe_timeout_error = timeout_valid.err();

    ui.column().fill().bg(t.background).children(|ui| {
        // 52px header with 1px bottom hairline.
        ui.row()
            .w_fill()
            .h(HEADER_HEIGHT)
            .px(16)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.icon(IconName::Settings)
                    .size(16)
                    .text_color(t.muted_foreground);
                ui.column().fill().gap(1).children(|ui| {
                    ui.text(cpui::t!("settings-title"))
                        .text_size(14)
                        .font_semibold()
                        .truncate();
                    ui.text(cpui::t!("settings-subtitle"))
                        .text_size(11)
                        .text_color(palette.text_tertiary)
                        .truncate();
                });
            });
        ui.row().w_fill().h(1).bg(t.border);

        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().pb(24).children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(CONTENT_MAX_WIDTH)
                    .px(24)
                    .py(20)
                    .gap(20)
                    .children(|ui| {
                        // Section 1: Appearance.
                        ui.column().w_fill().gap(10).children(|ui| {
                            ui.text(cpui::t!("section-appearance"))
                                .text_size(13)
                                .font_semibold();
                            let mut mode = app.config.theme;
                            ui.segmented(&mut mode)
                                .small()
                                .aria_label(cpui::t!("section-appearance"))
                                .children(|group| {
                                    group.item(ThemeMode::System, cpui::t!("theme-system"));
                                    group.item(ThemeMode::Light, cpui::t!("theme-light"));
                                    group.item(ThemeMode::Dark, cpui::t!("theme-dark"));
                                });
                            if mode != app.config.theme {
                                next_theme = Some(mode);
                            }
                        });

                        ui.row().w_fill().h(1).bg(t.border);

                        // Section 2: Language.
                        ui.column().w_fill().gap(10).children(|ui| {
                            ui.text(cpui::t!("section-language"))
                                .text_size(13)
                                .font_semibold();
                            let current_lang = match normalize_locale(&app.config.locale) {
                                "zh-CN" => "zh-CN",
                                "en-US" => "en-US",
                                _ => "system",
                            };
                            let mut lang = current_lang;
                            ui.segmented(&mut lang)
                                .small()
                                .aria_label(cpui::t!("section-language"))
                                .children(|group| {
                                    group.item("system", cpui::t!("lang-system"));
                                    group.item("zh-CN", cpui::t!("lang-zh"));
                                    group.item("en-US", cpui::t!("lang-en"));
                                });
                            if lang != current_lang {
                                next_locale = Some(lang);
                            }
                            ui.text(cpui::t!("lang-hint"))
                                .text_size(11)
                                .text_color(palette.text_tertiary);
                        });

                        ui.row().w_fill().h(1).bg(t.border);

                        // Section 3: Scanning & Probing.
                        ui.column().w_fill().gap(12).children(|ui| {
                            ui.text(cpui::t!("section-scanning"))
                                .text_size(13)
                                .font_semibold();

                            // Scan interval row.
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.row().w_fill().gap(12).items_center().children(|ui| {
                                    ui.column().fill().gap(1).children(|ui| {
                                        ui.text(cpui::t!("scan-interval")).text_sm().font_medium();
                                        ui.text(cpui::t!("scan-interval-hint"))
                                            .text_size(11)
                                            .text_color(palette.text_tertiary);
                                    });
                                    ui.row().gap(6).items_center().children(|ui| {
                                        ui.text_input(&mut app.settings_state.scan_interval_buf)
                                            .small()
                                            .mono()
                                            .w(110);
                                        ui.text(cpui::t!("milliseconds"))
                                            .text_sm()
                                            .text_color(t.muted_foreground);
                                        if let Some(sec) = format_seconds_readout(
                                            &app.settings_state.scan_interval_buf,
                                        ) {
                                            ui.text(sec)
                                                .text_size(11)
                                                .tabular_nums(true)
                                                .text_color(palette.text_tertiary);
                                        }
                                    });
                                });
                                if let Some(err) = &app.settings_state.scan_interval_error {
                                    ui.text(err).text_size(11).text_color(t.danger);
                                }
                            });

                            // Probe timeout row.
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.row().w_fill().gap(12).items_center().children(|ui| {
                                    ui.column().fill().gap(1).children(|ui| {
                                        ui.text(cpui::t!("probe-timeout")).text_sm().font_medium();
                                        ui.text(cpui::t!("probe-timeout-hint"))
                                            .text_size(11)
                                            .text_color(palette.text_tertiary);
                                    });
                                    ui.row().gap(6).items_center().children(|ui| {
                                        ui.text_input(&mut app.settings_state.probe_timeout_buf)
                                            .small()
                                            .mono()
                                            .w(110);
                                        ui.text(cpui::t!("milliseconds"))
                                            .text_sm()
                                            .text_color(t.muted_foreground);
                                        if let Some(sec) = format_seconds_readout(
                                            &app.settings_state.probe_timeout_buf,
                                        ) {
                                            ui.text(sec)
                                                .text_size(11)
                                                .tabular_nums(true)
                                                .text_color(palette.text_tertiary);
                                        }
                                    });
                                });
                                if let Some(err) = &app.settings_state.probe_timeout_error {
                                    ui.text(err).text_size(11).text_color(t.danger);
                                }
                            });

                            let mut show_missing = app.show_missing_agents;
                            if ui
                                .checkbox(&mut show_missing, cpui::t!("show-missing-agents"))
                                .changed()
                            {
                                next_show_missing = Some(show_missing);
                            }

                            ui.row().gap(8).items_center().children(|ui| {
                                if ui
                                    .button(cpui::t!("save"))
                                    .primary()
                                    .small()
                                    .icon(IconName::Save)
                                    .disabled(!timing_ok || !timing_dirty)
                                    .clicked()
                                {
                                    action_save_timing = true;
                                }
                                if timing_dirty
                                    && ui
                                        .button(cpui::t!("scanning-reset"))
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    action_reset_timing = true;
                                }
                            });
                        });

                        ui.row().w_fill().h(1).bg(t.border);

                        // Section 4: Software Updates.
                        render_updates_section(
                            app,
                            ui,
                            palette,
                            &mut next_check_update_on_startup,
                            &mut action_check_updates,
                            &mut action_open_url,
                        );

                        ui.row().w_fill().h(1).bg(t.border);

                        // Section 5: Portable Data Directory.
                        ui.column().w_fill().gap(10).children(|ui| {
                            ui.text(cpui::t!("section-data-dir"))
                                .text_size(13)
                                .font_semibold();
                            let data_path = app.data_root.display().to_string();
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                ui.row()
                                    .fill()
                                    .h(32)
                                    .px(10)
                                    .items_center()
                                    .bg(palette.sidebar_bg)
                                    .border(1, t.border)
                                    .rounded_sm()
                                    .children(|ui| {
                                        ui.text(&data_path)
                                            .text_sm()
                                            .mono()
                                            .text_color(t.muted_foreground)
                                            .truncate();
                                    });
                                if ui
                                    .button(cpui::t!("reveal-folder"))
                                    .outline()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .clicked()
                                {
                                    action_reveal_data = true;
                                }
                            });
                        });
                    });

                ui.row().w_fill().px(24).children(|ui| {
                    ui.row().w_fill().h(1).bg(t.border);
                });

                // Section 6: Agent Config Paths (13) — full pane width so long paths stay readable.
                ui.column().w_fill().px(24).pt(20).gap(10).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.text(cpui::t!("section-agent-paths"))
                            .text_size(13)
                            .font_semibold();
                        ui.text(agents.len())
                            .text_size(11)
                            .tabular_nums(true)
                            .text_color(palette.text_tertiary);
                    });
                    render_agent_paths_table(
                        app,
                        ui,
                        &agents,
                        is_dark,
                        palette,
                        &mut action_reveal_agent,
                    );
                });
            });
        });
    });

    if let Some(mode) = next_theme
        && let Err(err) = app.set_theme_mode(mode)
    {
        app.push_toast(ToastTone::Danger, err, None);
    }
    if let Some(locale) = next_locale
        && let Err(err) = app.set_locale_pref(locale)
    {
        app.push_toast(ToastTone::Danger, err, None);
    }
    if let Some(show) = next_show_missing {
        app.set_show_missing_agents(show);
    }
    if let Some(enabled) = next_check_update_on_startup {
        app.set_check_update_on_startup(enabled);
    }
    if action_save_timing {
        let _ = save_timing_settings(app);
    }
    if action_reset_timing {
        reset_timing_buffers(app);
    }
    if action_check_updates {
        app.trigger_update_check();
    }
    if let Some(url) = action_open_url
        && let Err(err) = platform::open_url(&url)
    {
        app.push_toast(ToastTone::Danger, err.to_string(), None);
    }
    if action_reveal_data && let Err(err) = platform::reveal_in_file_manager(&app.data_root) {
        app.push_toast(ToastTone::Danger, err.to_string(), None);
    }
    if let Some(path) = action_reveal_agent
        && let Err(err) = platform::reveal_in_file_manager(Path::new(&path))
    {
        app.push_toast(ToastTone::Danger, err.to_string(), None);
    }
}

fn render_updates_section(
    app: &McpManagerApp,
    ui: &mut Ui<'_>,
    palette: SemanticPalette,
    next_check_update_on_startup: &mut Option<bool>,
    action_check_updates: &mut bool,
    action_open_url: &mut Option<String>,
) {
    let t = ui.theme();
    let current_version = env!("CARGO_PKG_VERSION");

    ui.column().w_fill().gap(10).children(|ui| {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(cpui::t!("section-updates"))
                .text_size(13)
                .font_semibold();
            ui.spacer();
            ui.text(format!("v{current_version}"))
                .text_size(11)
                .mono()
                .tabular_nums(true)
                .text_color(palette.text_tertiary);
        });

        let mut check_on_startup = app.config.check_update_on_startup;
        if ui
            .checkbox(&mut check_on_startup, cpui::t!("update-check-on-startup"))
            .changed()
        {
            *next_check_update_on_startup = Some(check_on_startup);
        }

        match &app.update_state {
            UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate { .. } => {
                let is_checking = matches!(app.update_state, UpdateState::Checking);
                let hint = match app.update_state {
                    UpdateState::Checking => cpui::t!("update-checking").to_string(),
                    UpdateState::UpToDate { .. } => {
                        cpui::t!("update-up-to-date", version = current_version).to_string()
                    }
                    _ => cpui::t!("update-idle-hint").to_string(),
                };
                ui.row().w_fill().gap(12).items_center().children(|ui| {
                    ui.column().fill().gap(2).children(|ui| {
                        ui.text(cpui::t!("update-row-title"))
                            .text_sm()
                            .font_medium();
                        ui.text(&hint)
                            .text_size(11)
                            .text_color(palette.text_tertiary);
                    });
                    ui.row().gap(8).items_center().children(|ui| {
                        if is_checking {
                            ui.spinner();
                        }
                        if ui
                            .button(cpui::t!("update-check"))
                            .outline()
                            .small()
                            .icon(IconName::Refresh)
                            .disabled(is_checking)
                            .clicked()
                        {
                            *action_check_updates = true;
                        }
                    });
                });
            }
            UpdateState::Available(release) => {
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.row().w_fill().gap(12).items_start().children(|ui| {
                        ui.column().fill().gap(4).children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                ui.text(cpui::t!("update-available-title"))
                                    .text_sm()
                                    .font_medium();
                                ui.badge(format!("v{}", release.version)).success();
                            });
                            ui.text(cpui::t!("update-portable-hint"))
                                .text_size(11)
                                .text_color(palette.text_tertiary);
                        });
                        if ui
                            .button(cpui::t!("update-open-download"))
                            .primary()
                            .small()
                            .icon(IconName::ExternalLink)
                            .clicked()
                        {
                            *action_open_url = Some(release.release_url.clone());
                        }
                    });

                    if !release.notes.is_empty() {
                        ui.column()
                            .w_fill()
                            .bg(palette.sidebar_bg)
                            .border(1, t.border)
                            .rounded_sm()
                            .p(10)
                            .children(|ui| {
                                ui.scroll().max_h(160).w_fill().children(|ui| {
                                    ui.text(&release.notes)
                                        .w_fill()
                                        .selectable()
                                        .text_size(12)
                                        .text_color(t.muted_foreground);
                                });
                            });
                    }

                    ui.row().gap(8).items_center().children(|ui| {
                        if ui
                            .button(cpui::t!("update-recheck"))
                            .ghost()
                            .small()
                            .icon(IconName::Refresh)
                            .clicked()
                        {
                            *action_check_updates = true;
                        }
                    });
                });
            }
            UpdateState::Failed { message } => {
                ui.row().w_fill().gap(12).items_start().children(|ui| {
                    ui.column().fill().gap(4).children(|ui| {
                        ui.text(cpui::t!("update-check-failed-title"))
                            .text_sm()
                            .font_medium();
                        ui.text(message)
                            .w_fill()
                            .selectable()
                            .text_size(11)
                            .text_color(t.danger);
                        ui.row().pt(2).children(|ui| {
                            if ui
                                .button(cpui::t!("update-open-releases"))
                                .link()
                                .small()
                                .icon(IconName::ExternalLink)
                                .clicked()
                            {
                                *action_open_url = Some(RELEASES_URL.to_string());
                            }
                        });
                    });
                    if ui
                        .button(cpui::t!("retry"))
                        .outline()
                        .small()
                        .icon(IconName::Refresh)
                        .clicked()
                    {
                        *action_check_updates = true;
                    }
                });
            }
        }
    });
}

fn render_agent_paths_table(
    app: &McpManagerApp,
    ui: &mut Ui<'_>,
    agents: &[DocRef],
    is_dark: bool,
    palette: SemanticPalette,
    action_reveal_agent: &mut Option<String>,
) {
    let t = ui.theme();
    let mut table_theme = t;
    table_theme.radius = 0.0;
    table_theme.muted = palette.row_hover;

    let col_agent = cpui::t!("settings-col-agent").to_string();
    let col_status = cpui::t!("settings-col-status").to_string();
    let col_format = cpui::t!("settings-col-format").to_string();
    let col_path = cpui::t!("settings-col-path").to_string();
    let col_action = cpui::t!("settings-col-action").to_string();
    let columns = [
        TableColumn::new(&col_agent).w(224),
        TableColumn::new(&col_status).w(86),
        TableColumn::new(&col_format).w(60),
        TableColumn::new(&col_path).w_fill(),
        TableColumn::new(&col_action).w(76).align(Align::Center),
    ];

    let row_height = 36.0;
    let table_height = row_height * (agents.len() as f32 + 1.0) + 4.0;
    let dash = cpui::t!("em-dash").to_string();
    let present_label = cpui::t!("present").to_string();
    let missing_label = cpui::t!("missing").to_string();
    let reveal_label = cpui::t!("reveal").to_string();

    ui.with_theme(table_theme, |ui| {
        ui.table(&columns, agents.len())
            .h(table_height)
            .row_height(row_height)
            .show(|row, idx| {
                let doc = &agents[idx];
                row.cell(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if let Some(bitmap) = app
                            .brand_for_agent(&doc.id)
                            .and_then(|brand| app.logos.for_brand(brand, is_dark))
                        {
                            ui.image(bitmap).size(16, 16);
                        } else {
                            ui.icon(IconName::Server)
                                .size(14)
                                .text_color(t.muted_foreground);
                        }
                        ui.text(&doc.display_name)
                            .text_sm()
                            .font_medium()
                            .truncate();
                    });
                });
                row.cell(|ui| {
                    let (dot_color, text) = if doc.present {
                        (palette.status_ok, present_label.as_str())
                    } else {
                        (palette.status_idle, missing_label.as_str())
                    };
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.column().size(6, 6).rounded_full().bg(dot_color);
                        ui.text(text).text_size(12).text_color(if doc.present {
                            t.foreground
                        } else {
                            palette.text_tertiary
                        });
                    });
                });
                row.text(format_badge_label(&doc.format_id))
                    .mono()
                    .text_size(11)
                    .text_color(palette.text_tertiary);
                row.text(&doc.path)
                    .mono()
                    .text_size(11)
                    .text_color(t.muted_foreground)
                    .truncate();
                row.cell(|ui| {
                    if doc.present {
                        if ui.button(&reveal_label).ghost().small().clicked() {
                            *action_reveal_agent = Some(doc.path.clone());
                        }
                    } else {
                        ui.text(&dash).text_sm().text_color(palette.text_tertiary);
                    }
                });
                row.tooltip(&doc.path);
            });
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cpui::accesskit::Role;
    use cpui_test::Harness;
    use mcp_core::app_config::load_app_config;

    use super::*;
    use crate::app::NavTarget;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mcp-settings-view-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    #[test]
    fn timing_validation_enforces_scan_min_and_probe_timeout_range() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let (s, t) = validate_timing_inputs("2000", "3000");
        assert_eq!(s.unwrap(), 2_000);
        assert_eq!(t.unwrap(), 3_000);

        let (s, t) = validate_timing_inputs("10000", "60000");
        assert_eq!(s.unwrap(), 10_000);
        assert_eq!(t.unwrap(), 60_000);

        let (s, t) = validate_timing_inputs("1999", "2999");
        assert!(s.unwrap_err().contains("2000"));
        assert!(t.unwrap_err().contains("3000"));

        let (s, t) = validate_timing_inputs("abc", "60001");
        assert!(s.is_err());
        assert!(t.unwrap_err().contains("60000"));

        let (s, t) = validate_timing_inputs("0", "0");
        assert!(s.is_err());
        assert!(t.is_err());
    }

    #[test]
    fn settings_switches_theme_and_language_and_persists_timing_and_paths() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("switches");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::Settings);

        let mut harness = Harness::new(app);
        harness.frame();

        // 3-state Appearance switch -> Dark -> persists.
        harness.click(Role::RadioButton, "Dark");
        assert_eq!(harness.app.config.theme, ThemeMode::Dark);
        assert_eq!(load_app_config(&data_root).unwrap().theme, ThemeMode::Dark);

        // 3-state Language switch -> 简体中文 -> persists and renders Chinese!
        harness.click(Role::RadioButton, "简体中文");
        assert_eq!(harness.app.config.locale, "zh-CN");
        assert_eq!(load_app_config(&data_root).unwrap().locale, "zh-CN");
        harness.frame();
        assert!(harness.find(Role::Label, "外观").is_some());

        // Switch back to English for assertions below.
        harness.click(Role::RadioButton, "English");
        assert_eq!(harness.app.config.locale, "en-US");
        harness.frame();
        assert!(harness.find(Role::Label, "Appearance").is_some());

        // Save valid scan interval and probe timeout.
        harness.app.settings_state.scan_interval_buf = "5000".into();
        harness.app.settings_state.probe_timeout_buf = "20000".into();
        let (scan_ms, timeout_ms) = save_timing_settings(&mut harness.app).unwrap();
        assert_eq!((scan_ms, timeout_ms), (5_000, 20_000));
        let persisted = load_app_config(&data_root).unwrap();
        assert_eq!(persisted.scan_interval_ms, 5_000);
        assert_eq!(persisted.probe_timeout_ms, 20_000);

        // All 13 built-in agents are shown in Agent Config Paths table.
        let agent_count = harness
            .app
            .docs
            .iter()
            .filter(|d| d.kind == DocKind::Agent)
            .count();
        assert_eq!(agent_count, 13);
        assert!(harness.find(Role::Label, "Cursor").is_some());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn agent_paths_table_gives_full_agent_name_room_and_aligns_action_column() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("paths-layout");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::Settings);
        // Ensure a deterministic mix of present and missing agents, including the longest name.
        for doc in &mut app.docs {
            if doc.kind == DocKind::Agent {
                doc.present = doc.id == "deepseek-desktop" || doc.id == "antigravity";
            }
        }

        let mut harness = Harness::new(app);
        harness.resize(1180.0, 960.0);
        harness.frame();

        // Check Agent column has >= 210px before Status column starts so
        // "DeepSeek Harness (Desktop)" + icon never truncates.
        let agent_header = harness
            .find(Role::Label, "Agent")
            .expect("Agent column header");
        let status_header = harness
            .find(Role::Label, "Status")
            .expect("Status column header");
        let agent_col_span = status_header.rect().x - agent_header.rect().x;
        assert!(
            agent_col_span >= 220.0,
            "Agent column span ({agent_col_span}) is too narrow for 'DeepSeek Harness (Desktop)'"
        );

        // Action column header, Reveal button, and em-dash placeholder must align on the same center axis.
        let action_header = harness
            .find(Role::Label, "Action")
            .expect("Action column header");
        let reveal_btn = harness
            .all(Role::Button)
            .into_iter()
            .find(|el| el.name() == Some("Reveal"))
            .expect("Reveal action button");
        let dash_label = harness
            .all(Role::Label)
            .into_iter()
            .find(|el| el.name() == Some("—"))
            .expect("em-dash placeholder");

        let header_cx = action_header.center().0;
        let reveal_cx = reveal_btn.center().0;
        let dash_cx = dash_label.center().0;

        assert!(
            (header_cx - reveal_cx).abs() <= 2.5,
            "Action header cx ({header_cx}) misaligned with Reveal button cx ({reveal_cx})"
        );
        assert!(
            (header_cx - dash_cx).abs() <= 2.5,
            "Action header cx ({header_cx}) misaligned with em-dash cx ({dash_cx})"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn settings_renders_all_update_states_and_toggles_startup_check() {
        use mcp_core::updater::{ReleaseInfo, UpdateState};

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("updates-ui");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::Settings);

        let mut harness = Harness::new(app);
        harness.resize(1180.0, 960.0);
        harness.frame();

        // 1. Idle state: header, current version, startup checkbox, Check for updates button.
        let current_ver = format!("v{}", env!("CARGO_PKG_VERSION"));
        assert!(harness.find(Role::Label, "Software Updates").is_some());
        assert!(harness.find(Role::Label, &current_ver).is_some());
        assert!(
            harness
                .find(Role::CheckBox, "Check for updates on startup")
                .is_some()
        );
        assert!(harness.find(Role::Button, "Check for updates").is_some());

        // Toggling the startup check checkbox persists immediately.
        harness.click(Role::CheckBox, "Check for updates on startup");
        assert!(!harness.app.config.check_update_on_startup);
        assert!(!load_app_config(&data_root).unwrap().check_update_on_startup);

        // Clicking Check for updates transitions to Checking.
        harness.click(Role::Button, "Check for updates");
        assert_eq!(harness.app.update_state, UpdateState::Checking);
        harness.frame();
        assert!(harness.find(Role::Label, "Checking for updates…").is_some());
        assert!(
            harness
                .find(Role::Button, "Check for updates")
                .expect("Check for updates button during Checking")
                .node
                .is_disabled(),
            "Check for updates button must be disabled while Checking"
        );

        // 2. UpToDate state.
        harness.app.update_state = UpdateState::UpToDate { checked_at_ms: 1 };
        harness.frame();
        let up_to_date_label = format!("Up to date ({current_ver})");
        assert!(harness.find(Role::Label, &up_to_date_label).is_some());

        // 3. Available state: shows new version, portable hint, notes, Open download, Check again.
        harness.app.update_state = UpdateState::Available(ReleaseInfo {
            version: "9.9.0".into(),
            tag_name: "v9.9.0".into(),
            release_url: "https://github.com/1gcat/mcp-manager/releases/tag/v9.9.0".into(),
            published_at: Some("2026-12-25T10:00:00Z".into()),
            notes: "### New Features\n- Shiny update checker".into(),
        });
        harness.frame();
        assert!(harness.find(Role::Label, "Update available").is_some());
        assert!(
            harness.find(Role::Label, "v9.9.0").is_some(),
            "expected v9.9.0 version badge to be rendered"
        );
        assert!(
            harness.all(Role::Label).into_iter().any(|el| el
                .name()
                .is_some_and(|n| n.contains("Shiny update checker"))),
            "expected release notes to be rendered"
        );
        assert!(harness.find(Role::Button, "Open download").is_some());
        assert!(harness.find(Role::Button, "Check again").is_some());

        // 4. Failed state: shows failure title, error text, Open GitHub Releases, Retry button.
        harness.app.update_state = UpdateState::Failed {
            message: "HTTP 503".into(),
        };
        harness.frame();
        assert!(
            harness
                .find(Role::Label, "Couldn't check for updates")
                .is_some()
        );
        assert!(harness.find(Role::Label, "HTTP 503").is_some());
        assert!(harness.find(Role::Button, "Open GitHub Releases").is_some());
        assert!(harness.find(Role::Button, "Retry").is_some());

        harness.click(Role::Button, "Retry");
        assert_eq!(harness.app.update_state, UpdateState::Checking);

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
