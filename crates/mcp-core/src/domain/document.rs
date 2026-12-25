use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DocKind {
    Agent,
    Template,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocRef {
    pub kind: DocKind,
    pub id: String,
    pub display_name: String,
    pub path: String,
    pub format_id: String,
    pub present: bool,
    #[serde(default)]
    pub entry_count: Option<usize>,
    #[serde(default)]
    pub shared_file: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogRotation {
    #[default]
    Daily,
    Hourly,
    Weekly,
    Minutely,
    Never,
}

pub const DEFAULT_LOG_MAX_FILES: usize = 7;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogConfig {
    /// Optional `tracing` filter directive (e.g. `"info"`, `"mcp_core=debug,info"`).
    /// When unset, defaults to debug for app crates in dev builds and `info` in release builds.
    /// Always overridden by the `RUST_LOG` environment variable when set.
    #[serde(default)]
    pub level: Option<String>,
    /// Emit formatted logs to the console (`stderr`) alongside the rotating log file.
    #[serde(default = "default_log_console")]
    pub console: bool,
    /// File rotation cadence for `./data/logs/mcp-manager.<date>.log`.
    #[serde(default)]
    pub rotation: LogRotation,
    /// Maximum number of rotated log files retained on disk (1..=365; default 7).
    #[serde(default = "default_log_max_files")]
    pub max_files: usize,
}

fn default_log_console() -> bool {
    true
}

fn default_log_max_files() -> usize {
    DEFAULT_LOG_MAX_FILES
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: None,
            console: default_log_console(),
            rotation: LogRotation::default(),
            max_files: DEFAULT_LOG_MAX_FILES,
        }
    }
}

pub const LOCALE_DEFAULT: &str = "system";
pub const DEFAULT_SCAN_INTERVAL_MS: u64 = 10_000;
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_INSPECTOR_WIDTH: f32 = 340.0;

const ALLOWED_LOCALES: &[&str] = &["system", "en", "en-US", "zh-CN"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    #[serde(default = "default_scan_interval_ms")]
    pub scan_interval_ms: u64,
    #[serde(default = "default_probe_timeout_ms")]
    pub probe_timeout_ms: u64,
    #[serde(default)]
    pub last_selected: Option<DocRef>,
    #[serde(default = "default_locale")]
    pub locale: String,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_inspector_width")]
    pub inspector_width: f32,
    #[serde(default)]
    pub show_missing_agents: bool,
    #[serde(default = "default_check_update_on_startup")]
    pub check_update_on_startup: bool,
    #[serde(default)]
    pub logging: LogConfig,
}

fn default_check_update_on_startup() -> bool {
    true
}

fn default_scan_interval_ms() -> u64 {
    DEFAULT_SCAN_INTERVAL_MS
}

fn default_probe_timeout_ms() -> u64 {
    DEFAULT_PROBE_TIMEOUT_MS
}

fn default_locale() -> String {
    LOCALE_DEFAULT.to_string()
}

fn default_inspector_width() -> f32 {
    DEFAULT_INSPECTOR_WIDTH
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            scan_interval_ms: DEFAULT_SCAN_INTERVAL_MS,
            probe_timeout_ms: DEFAULT_PROBE_TIMEOUT_MS,
            last_selected: None,
            locale: default_locale(),
            theme: ThemeMode::default(),
            inspector_width: DEFAULT_INSPECTOR_WIDTH,
            show_missing_agents: false,
            check_update_on_startup: true,
            logging: LogConfig::default(),
        }
    }
}

pub fn validate_locale(locale: &str) -> Result<(), String> {
    if ALLOWED_LOCALES.contains(&locale) {
        Ok(())
    } else {
        Err(format!(
            "invalid locale '{locale}'; allowed: system, en, en-US, zh-CN"
        ))
    }
}

pub fn normalize_locale(locale: &str) -> &str {
    if locale == "en" { "en-US" } else { locale }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_deserializes_v1_json_with_defaults() {
        let v1 = r#"{"scan_interval_ms":10000,"last_selected":null,"locale":"en"}"#;
        let cfg: AppConfig = serde_json::from_str(v1).unwrap();
        assert_eq!(cfg.theme, ThemeMode::System);
        assert_eq!(cfg.probe_timeout_ms, 15_000);
        assert!((cfg.inspector_width - 340.0).abs() < f32::EPSILON);
        assert!(!cfg.show_missing_agents);
        assert!(cfg.check_update_on_startup);
        assert_eq!(normalize_locale(&cfg.locale), "en-US");

        let disabled: AppConfig =
            serde_json::from_str(r#"{"check_update_on_startup":false}"#).unwrap();
        assert!(!disabled.check_update_on_startup);
    }

    #[test]
    fn doc_ref_deserializes_v1_json_with_defaults() {
        let v1 = r#"{"kind":"agent","id":"cursor","display_name":"Cursor","path":"/tmp/mcp.json","format_id":"cursor-mcp-json","present":true}"#;
        let doc: DocRef = serde_json::from_str(v1).unwrap();
        assert_eq!(doc.kind, DocKind::Agent);
        assert_eq!(doc.entry_count, None);
        assert!(!doc.shared_file);
    }

    #[test]
    fn validate_and_normalize_locale_handle_supported_tags() {
        for loc in ["system", "en", "en-US", "zh-CN"] {
            assert!(validate_locale(loc).is_ok(), "{loc} should be valid");
        }
        assert!(validate_locale("fr").is_err());
        assert_eq!(normalize_locale("en"), "en-US");
        assert_eq!(normalize_locale("en-US"), "en-US");
        assert_eq!(normalize_locale("zh-CN"), "zh-CN");
        assert_eq!(normalize_locale("system"), "system");
    }
}
