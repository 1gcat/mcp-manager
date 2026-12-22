pub mod document;
pub mod mcp_entry;

pub use document::{
    AppConfig, DEFAULT_LOG_MAX_FILES, DocKind, DocRef, LOCALE_DEFAULT, LogConfig, LogRotation,
    ThemeMode, normalize_locale, validate_locale,
};
pub use mcp_entry::{McpEntry, Transport};
