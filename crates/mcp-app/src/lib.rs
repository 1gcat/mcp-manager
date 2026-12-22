pub mod app;
pub mod i18n;
pub mod logos;
pub mod syntax;
pub mod theme;
pub mod views;
pub mod worker;

pub use app::{McpManagerApp, NavTarget, PendingToast, ProbeEntryState, ToastTone, ViewMode};

pub fn app_name() -> &'static str {
    "MCP Manager"
}
