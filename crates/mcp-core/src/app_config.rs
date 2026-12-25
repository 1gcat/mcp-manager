use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::{AppConfig, LOCALE_DEFAULT, validate_locale};
use crate::error::{AppError, AppResult};
use crate::paths;

pub const MIN_PROBE_TIMEOUT_MS: u64 = 3_000;
pub const MAX_PROBE_TIMEOUT_MS: u64 = 60_000;
pub const MIN_LOG_MAX_FILES: usize = 1;
pub const MAX_LOG_MAX_FILES: usize = 365;

fn app_config_path(data_root: &Path) -> PathBuf {
    data_root.join("app.json")
}

pub fn load_app_config(data_root: &Path) -> AppResult<AppConfig> {
    let path = app_config_path(data_root);
    if !path.is_file() {
        return Ok(AppConfig::default());
    }
    let raw = std::fs::read_to_string(path)?;
    let mut cfg: AppConfig = serde_json::from_str(&raw)?;
    if validate_locale(&cfg.locale).is_err() {
        cfg.locale = LOCALE_DEFAULT.to_string();
    }
    cfg.probe_timeout_ms = cfg
        .probe_timeout_ms
        .clamp(MIN_PROBE_TIMEOUT_MS, MAX_PROBE_TIMEOUT_MS);
    cfg.logging.max_files = cfg
        .logging
        .max_files
        .clamp(MIN_LOG_MAX_FILES, MAX_LOG_MAX_FILES);
    Ok(cfg)
}

pub fn save_app_config(data_root: &Path, cfg: &AppConfig) -> AppResult<()> {
    validate_locale(&cfg.locale).map_err(AppError::Message)?;
    paths::ensure_data_layout_at(data_root)?;
    let json = serde_json::to_string_pretty(cfg)?;
    let mut tmp = tempfile::NamedTempFile::new_in(data_root)?;
    tmp.write_all(json.as_bytes())?;
    tmp.persist(app_config_path(data_root))
        .map_err(|e| AppError::Io(e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ThemeMode;

    #[test]
    fn default_scan_interval_is_ten_seconds() {
        assert_eq!(AppConfig::default().scan_interval_ms, 10_000);
    }

    #[test]
    fn load_missing_app_config_returns_default() {
        let root = tempfile::tempdir().unwrap();
        let cfg = load_app_config(root.path()).unwrap();
        assert_eq!(cfg.scan_interval_ms, 10_000);
        assert_eq!(cfg.probe_timeout_ms, 15_000);
        assert!(cfg.last_selected.is_none());
        assert_eq!(cfg.locale, "system");
        assert_eq!(cfg.theme, ThemeMode::System);
        assert!((cfg.inspector_width - 340.0).abs() < f32::EPSILON);
        assert!(!cfg.show_missing_agents);
        assert!(cfg.check_update_on_startup);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let cfg = AppConfig {
            scan_interval_ms: 5_000,
            probe_timeout_ms: 20_000,
            locale: "zh-CN".into(),
            theme: ThemeMode::Dark,
            inspector_width: 400.0,
            show_missing_agents: true,
            check_update_on_startup: false,
            ..Default::default()
        };
        save_app_config(root.path(), &cfg).unwrap();
        assert!(root.path().join("app.json").is_file());
        let loaded = load_app_config(root.path()).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn load_invalid_locale_falls_back_to_default() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("app.json"),
            r#"{"scan_interval_ms":10000,"locale":"fr"}"#,
        )
        .unwrap();
        let loaded = load_app_config(root.path()).unwrap();
        assert_eq!(loaded.locale, "system");
    }

    #[test]
    fn reject_invalid_locale_on_save() {
        let root = tempfile::tempdir().unwrap();
        let cfg = AppConfig {
            locale: "fr".into(),
            ..Default::default()
        };
        assert!(save_app_config(root.path(), &cfg).is_err());
    }

    #[test]
    fn load_clamps_probe_timeout_into_allowed_range() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("app.json"),
            r#"{"scan_interval_ms":10000,"probe_timeout_ms":0}"#,
        )
        .unwrap();
        assert_eq!(
            load_app_config(root.path()).unwrap().probe_timeout_ms,
            MIN_PROBE_TIMEOUT_MS
        );

        std::fs::write(
            root.path().join("app.json"),
            r#"{"scan_interval_ms":10000,"probe_timeout_ms":999999}"#,
        )
        .unwrap();
        assert_eq!(
            load_app_config(root.path()).unwrap().probe_timeout_ms,
            MAX_PROBE_TIMEOUT_MS
        );
    }

    #[test]
    fn load_clamps_logging_max_files_and_preserves_rotation() {
        use crate::domain::LogRotation;

        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("app.json"),
            r#"{"logging":{"rotation":"hourly","max_files":0,"console":false,"level":"warn"}}"#,
        )
        .unwrap();
        let cfg = load_app_config(root.path()).unwrap();
        assert_eq!(cfg.logging.rotation, LogRotation::Hourly);
        assert_eq!(cfg.logging.max_files, MIN_LOG_MAX_FILES);
        assert!(!cfg.logging.console);
        assert_eq!(cfg.logging.level.as_deref(), Some("warn"));

        std::fs::write(
            root.path().join("app.json"),
            r#"{"logging":{"max_files":9999}}"#,
        )
        .unwrap();
        let cfg2 = load_app_config(root.path()).unwrap();
        assert_eq!(cfg2.logging.max_files, MAX_LOG_MAX_FILES);
        assert_eq!(cfg2.logging.rotation, LogRotation::Daily);
        assert!(cfg2.logging.console);
    }
}
