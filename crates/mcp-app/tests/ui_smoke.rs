use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cpui::{Appearance, Key, Shortcut};
use cpui_test::{Harness, Role, Setup};
use mcp_app::views::inspector::InspectorTab;
use mcp_app::{McpManagerApp, NavTarget, ViewMode, i18n, theme};
use mcp_core::adapters::AgentAdapter;
use mcp_core::adapters::template_format::TemplateAdapter;
use mcp_core::app_config::load_app_config;
use mcp_core::domain::{DocKind, McpEntry, ThemeMode, Transport};
use mcp_core::paths;
use mcp_core::template_store;

static I18N_LOCK: Mutex<()> = Mutex::new(());

struct TempDataRoot(PathBuf);

impl TempDataRoot {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mcp-ui-smoke-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        paths::ensure_data_layout_at(&dir).expect("create temp data layout");
        Self(dir)
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempDataRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn seed_smoke_template(data_root: &std::path::Path) -> (String, String) {
    let tpl_name = "Smoke Template";
    let meta = template_store::create_template(data_root, tpl_name).expect("create template");
    let adapter = TemplateAdapter::new(data_root.to_path_buf(), meta.id.clone());

    let stdio_entry = McpEntry {
        name: "local-fs".into(),
        transport: Transport::Stdio,
        command: Some("npx".into()),
        args: Some(vec![
            "-y".into(),
            "@modelcontextprotocol/server-filesystem".into(),
            ".".into(),
        ]),
        url: None,
        headers: None,
        env: Some(BTreeMap::from([("LOG_LEVEL".into(), "info".into())])),
        extras: Default::default(),
    };
    let http_entry = McpEntry {
        name: "remote-api".into(),
        transport: Transport::Http,
        command: None,
        args: None,
        url: Some("https://mcp.example.com/v1".into()),
        headers: Some(BTreeMap::from([(
            "Authorization".into(),
            "Bearer smoke-token".into(),
        )])),
        env: None,
        extras: Default::default(),
    };

    adapter
        .upsert_entry(&stdio_entry)
        .expect("seed stdio entry");
    adapter.upsert_entry(&http_entry).expect("seed http entry");

    (meta.id, tpl_name.to_string())
}

fn click_system_radio_in_section<A: cpui::App>(harness: &mut Harness<A>, bottom: bool) {
    let mut matches: Vec<_> = harness
        .all(Role::RadioButton)
        .into_iter()
        .filter(|el| el.name() == Some("System"))
        .collect();
    matches.sort_by(|a, b| a.center().1.total_cmp(&b.center().1));
    assert_eq!(
        matches.len(),
        2,
        "expected Theme and Language 'System' radio buttons, found {}",
        matches.len()
    );
    let target = if bottom { &matches[1] } else { &matches[0] };
    harness.click_at(target.center());
}

#[test]
fn app_renders_navigates_switches_theme_and_language_without_panics() {
    let _guard = I18N_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    i18n::install_i18n("en-US");

    let root = TempDataRoot::new("journey");
    let (tpl_id, tpl_name) = seed_smoke_template(root.path());
    let target_meta =
        template_store::create_template(root.path(), "Smoke Target").expect("create target");

    let app = McpManagerApp::new(root.path().clone(), false);
    let mut light = theme::light_theme();
    light.motion = 0.0;
    let mut dark = theme::dark_theme();
    dark.motion = 0.0;
    let mut harness = Harness::with(Setup::new().size(1180.0, 760.0).theme(light), app);
    harness.ctx.set_themes(light, dark);
    harness.frame();

    // 1. Initial launch renders sidebar & workspace cleanly at 1180x760 and min-size 860x560.
    assert!(harness.find(Role::Link, "Sync Workbench").is_some());
    assert!(harness.find(Role::Link, "Git Snapshots").is_some());
    assert!(harness.find(Role::Link, "Settings").is_some());
    assert!(harness.find(Role::Link, &tpl_name).is_some());
    assert!(harness.find(Role::Label, "AGENTS").is_some());
    assert!(harness.find(Role::Label, "TEMPLATES").is_some());

    harness.resize(860.0, 560.0);
    assert!(harness.find(Role::Link, "Settings").is_some());
    harness.resize(1180.0, 760.0);

    // 2. Navigate to Settings -> Theme (Light -> Dark -> System) & Language (zh-CN -> en-US -> system).
    harness.click(Role::Link, "Settings");
    assert_eq!(harness.app.nav, Some(NavTarget::Settings));
    assert!(harness.find(Role::Label, "Appearance").is_some());
    assert!(harness.find(Role::Label, "Language").is_some());
    assert!(harness.find(Role::Label, "Agent Config Paths").is_some());

    harness.click(Role::RadioButton, "Light");
    assert_eq!(harness.app.config.theme, ThemeMode::Light);
    assert_eq!(
        load_app_config(root.path()).unwrap().theme,
        ThemeMode::Light
    );
    assert_eq!(harness.ctx.appearance(), Appearance::Light);
    assert!(!harness.ctx.theme().is_dark());

    harness.click(Role::RadioButton, "Dark");
    assert_eq!(harness.app.config.theme, ThemeMode::Dark);
    assert_eq!(load_app_config(root.path()).unwrap().theme, ThemeMode::Dark);
    assert_eq!(harness.ctx.appearance(), Appearance::Dark);
    assert!(harness.ctx.theme().is_dark());

    click_system_radio_in_section(&mut harness, false);
    assert_eq!(harness.app.config.theme, ThemeMode::System);
    assert_eq!(
        load_app_config(root.path()).unwrap().theme,
        ThemeMode::System
    );
    assert_eq!(harness.ctx.appearance(), Appearance::System);

    harness.click(Role::RadioButton, "简体中文");
    assert_eq!(harness.app.config.locale, "zh-CN");
    assert_eq!(load_app_config(root.path()).unwrap().locale, "zh-CN");
    assert_eq!(cpui::i18n::language().as_deref(), Some("zh-CN"));
    assert!(harness.find(Role::Label, "外观").is_some());
    assert!(harness.find(Role::Link, "设置").is_some());

    harness.click(Role::RadioButton, "English");
    assert_eq!(harness.app.config.locale, "en-US");
    assert_eq!(load_app_config(root.path()).unwrap().locale, "en-US");
    assert_eq!(cpui::i18n::language().as_deref(), Some("en-US"));
    assert!(harness.find(Role::Label, "Appearance").is_some());
    assert!(harness.find(Role::Link, "Settings").is_some());

    click_system_radio_in_section(&mut harness, true);
    assert_eq!(harness.app.config.locale, "system");
    assert_eq!(load_app_config(root.path()).unwrap().locale, "system");
    assert_eq!(
        cpui::i18n::language().as_deref(),
        Some(i18n::resolve_language_tag("system"))
    );

    // Return to English for the remaining English-label navigation checks regardless of OS locale.
    harness.click(Role::RadioButton, "English");
    assert_eq!(harness.app.config.locale, "en-US");
    assert!(harness.find(Role::Link, "Sync Workbench").is_some());

    // 3. Navigate to Sync Workbench -> Source/Target selectors and preview table render cleanly.
    harness.click(Role::Link, "Sync Workbench");
    assert_eq!(harness.app.nav, Some(NavTarget::Sync));
    assert!(harness.find(Role::Label, "Source").is_some());
    assert!(harness.find(Role::Label, "Target").is_some());
    assert!(harness.find(Role::Button, "Apply sync").is_some());
    harness.app.sync_state.source_key = format!("template:{tpl_id}");
    harness.app.sync_state.target_key = format!("template:{}", target_meta.id);
    harness.app.sync_state.preview_cache_key = None;
    harness.frame();
    assert!(harness.app.sync_state.preview.is_some());
    assert!(harness.find(Role::CheckBox, "local-fs").is_some());
    assert!(harness.find(Role::CheckBox, "remote-api").is_some());

    // Opening Add server on an uninstalled agent must not show filtered-empty text.
    let missing_agent_id = harness
        .app
        .docs
        .iter()
        .find(|d| d.kind == DocKind::Agent && !d.present)
        .map(|d| d.id.clone())
        .unwrap_or_else(|| {
            let id = "smoke-missing".to_string();
            harness.app.docs.push(mcp_core::domain::DocRef {
                kind: DocKind::Agent,
                id: id.clone(),
                display_name: "Smoke Missing".into(),
                path: root.path().join("missing.json").display().to_string(),
                format_id: "cursor-mcp-json".into(),
                present: false,
                entry_count: None,
                shared_file: false,
            });
            id
        });
    harness.app.select_nav(NavTarget::Document {
        kind: DocKind::Agent,
        id: missing_agent_id,
    });
    harness.frame();
    let add_btn = harness
        .all(Role::Button)
        .into_iter()
        .find(|el| el.name() == Some("Add server"))
        .expect("Add server button on uninstalled agent");
    harness.click_at(add_btn.center());
    assert!(harness.app.inspector_open);
    assert!(harness.app.inspector_creating);
    assert!(
        harness
            .find(Role::Label, "No servers match the current filter.")
            .is_none(),
        "opening Add server on an uninstalled agent must not show filtered-empty message"
    );

    // 4. Navigate to Git Snapshots -> snapshot controls render cleanly.
    harness.click(Role::Link, "Git Snapshots");
    assert_eq!(harness.app.nav, Some(NavTarget::GitBackup));
    assert!(harness.find(Role::Button, "Create snapshot").is_some());
    assert!(harness.find(Role::Label, "Remote URL").is_some());
    assert!(harness.find(Role::Button, "Save remote").is_some());
    assert!(harness.find(Role::Button, "Refresh").is_some());

    // 5. Select seeded Template -> toggle Servers / Source -> select MCP row -> switch all 3 inspector tabs.
    harness.click(Role::Link, &tpl_name);
    assert_eq!(
        harness.app.nav,
        Some(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl_id.clone(),
        })
    );
    assert_eq!(harness.app.view_mode, ViewMode::Form);
    assert!(harness.find(Role::Label, "local-fs").is_some());
    assert!(harness.find(Role::Label, "remote-api").is_some());

    harness.click(Role::RadioButton, "Source");
    assert_eq!(harness.app.view_mode, ViewMode::Source);
    assert!(harness.find(Role::Button, "Save").is_some());

    harness.click(Role::RadioButton, "Servers");
    assert_eq!(harness.app.view_mode, ViewMode::Form);

    harness.click(Role::Label, "remote-api");
    assert!(harness.app.inspector_open);
    assert_eq!(
        harness.app.selected_entry_name.as_deref(),
        Some("remote-api")
    );
    assert_eq!(harness.app.inspector_tab, InspectorTab::Diagnostics);
    assert!(harness.find(Role::Tab, "Diagnostics").is_some());
    assert!(harness.find(Role::Tab, "Configuration").is_some());
    assert!(harness.find(Role::Tab, "JSON").is_some());

    harness.click(Role::Tab, "Configuration");
    assert_eq!(harness.app.inspector_tab, InspectorTab::Configuration);
    assert!(harness.find(Role::Button, "Save & Test").is_some());
    assert!(harness.find(Role::Label, "Headers").is_some());
    assert!(harness.find(Role::Label, "Environment variables").is_some());

    harness.click(Role::Tab, "JSON");
    assert_eq!(harness.app.inspector_tab, InspectorTab::Json);
    assert!(harness.find(Role::Button, "Copy JSON").is_some());

    harness.click(Role::Tab, "Diagnostics");
    assert_eq!(harness.app.inspector_tab, InspectorTab::Diagnostics);
    assert!(
        harness
            .all(Role::Button)
            .into_iter()
            .any(|el| el.name() == Some("Test"))
    );
    assert!(
        harness
            .find(
                Role::Label,
                "Run Test to inspect handshake details, tools, resources, and prompts."
            )
            .is_some()
    );

    // 6. Open Ctrl/Cmd+K Quick Jump -> filter -> navigate -> close cleanly.
    harness.shortcut(Shortcut::command('k'));
    harness.frame();
    assert!(!harness.all(Role::Dialog).is_empty());

    harness.type_text("settings");
    assert_eq!(harness.app.quick_jump_query, "settings");
    harness.key(Key::Enter);
    assert_eq!(harness.app.nav, Some(NavTarget::Settings));
    assert!(harness.all(Role::Dialog).is_empty());

    // Re-open Quick Jump and close via Escape without changing nav.
    harness.shortcut(Shortcut::command('k'));
    harness.frame();
    assert!(!harness.all(Role::Dialog).is_empty());
    harness.key(Key::Escape);
    assert!(harness.all(Role::Dialog).is_empty());
    assert_eq!(harness.app.nav, Some(NavTarget::Settings));
}
