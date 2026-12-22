use cpui::Ui;
use cpui::i18n::Translations;
use mcp_core::domain::normalize_locale;

const EN_US_FTL: &str = include_str!("../assets/locales/en-US/app.ftl");
const ZH_CN_FTL: &str = include_str!("../assets/locales/zh-CN/app.ftl");

pub fn translations() -> Translations {
    Translations::new()
        .add("en-US", EN_US_FTL)
        .add("zh-CN", ZH_CN_FTL)
}

pub fn resolve_language_tag(locale_pref: &str) -> &'static str {
    match normalize_locale(locale_pref) {
        "zh-CN" => "zh-CN",
        "en-US" => "en-US",
        "system"
            if cpui::preferred_languages()
                .first()
                .is_some_and(|tag| tag.to_ascii_lowercase().starts_with("zh")) =>
        {
            "zh-CN"
        }
        _ => "en-US",
    }
}

pub fn install_i18n(locale_pref: &str) {
    translations().install();
    cpui::i18n::set_language(resolve_language_tag(locale_pref));
}

pub fn apply_language(ui: &mut Ui<'_>, locale_pref: &str) {
    ui.set_language(resolve_language_tag(locale_pref));
}

#[cfg(test)]
pub(crate) static I18N_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fluent_translations_have_zero_missing_or_broken_messages() {
        assert_eq!(translations().check(), Vec::<String>::new());
    }

    #[test]
    fn resolve_language_tag_handles_explicit_legacy_and_system() {
        assert_eq!(resolve_language_tag("zh-CN"), "zh-CN");
        assert_eq!(resolve_language_tag("en"), "en-US");
        assert_eq!(resolve_language_tag("en-US"), "en-US");
        let sys = resolve_language_tag("system");
        assert!(sys == "zh-CN" || sys == "en-US", "unexpected tag: {sys}");
    }

    #[test]
    fn install_and_switch_language_renders_english_and_chinese_messages() {
        let _guard = I18N_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        install_i18n("en-US");
        assert_eq!(cpui::i18n::language().as_deref(), Some("en-US"));
        assert_eq!(cpui::t!("sync-workbench").to_string(), "Sync Workbench");
        assert_eq!(cpui::t!("entries-count", count = 1).to_string(), "1 server");
        assert_eq!(
            cpui::t!("entries-count", count = 3).to_string(),
            "3 servers"
        );

        assert!(cpui::i18n::set_language(resolve_language_tag("zh-CN")));
        assert_eq!(cpui::i18n::language().as_deref(), Some("zh-CN"));
        assert_eq!(cpui::t!("sync-workbench").to_string(), "同步工作台");
        assert_eq!(cpui::t!("entries-count", count = 3).to_string(), "3 个服务");
    }
}
