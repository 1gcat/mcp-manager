#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use cpui::Options;
use mcp_app::{McpManagerApp, i18n, logos, theme};
use mcp_core::app_config::load_app_config;
use mcp_core::{logging, paths};

fn main() -> Result<(), cpui::Error> {
    if let Err(err) = paths::ensure_data_layout() {
        eprintln!("failed to ensure data layout: {err}");
    }

    let data_root = paths::data_dir().unwrap_or_else(|_| std::path::PathBuf::from("data"));
    let cfg = load_app_config(&data_root).unwrap_or_default();

    let _log_guard =
        match logging::init_with_config(&data_root, &cfg.logging, cfg!(debug_assertions)) {
            Ok(guard) => Some(guard),
            Err(err) => {
                eprintln!("failed to initialize logging: {err}");
                None
            }
        };

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data_root = %data_root.display(),
        rotation = ?cfg.logging.rotation,
        max_files = cfg.logging.max_files,
        console = cfg.logging.console,
        "starting MCP Manager"
    );

    i18n::install_i18n(&cfg.locale);

    let mut options = Options::new("MCP Manager")
        .app_id("io.mcpmanager.app")
        .size(1180.0, 760.0)
        .min_size(860.0, 560.0)
        .centered()
        .themes(theme::light_theme(), theme::dark_theme())
        .appearance(theme::to_appearance(cfg.theme));
    if let Some(icon) = logos::app_icon() {
        options = options.icon(icon);
    }

    let res = cpui::run(options, McpManagerApp::new(data_root, true));
    if let Err(err) = &res {
        tracing::error!(error = %err, "cpui runtime exited with error");
    } else {
        tracing::info!("MCP Manager exited cleanly");
    }
    res
}
