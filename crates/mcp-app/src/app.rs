use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use cpui::{App, AppControl, Key, Shortcut, Sort, Tone, Ui};
use mcp_core::app_config::{load_app_config, save_app_config};
use mcp_core::domain::{
    AppConfig, DocKind, DocRef, McpEntry, ThemeMode, Transport, validate_locale,
};
use mcp_core::git::{GitRepoStatus, SnapshotChange, SnapshotCommit};
use mcp_core::runtime_ops::ProbeResult;
use mcp_core::updater::{CheckTrigger, UpdateCheckOutcome, UpdateState};
use mcp_core::{all_agent_adapters, platform, scan, sync, template_store};

use crate::i18n;
use crate::logos::AgentLogos;
use crate::syntax::{self, HighlightSpan, SourceLang};
use crate::theme;
use crate::views;
use crate::views::dialogs::QuickJumpServerEntry;
use crate::views::git_backup::GitBackupState;
use crate::views::inspector::{
    InspectorDraft, InspectorSyncCache, InspectorTab, PendingInspectorSync, unique_copy_name,
};
use crate::views::settings::SettingsState;
use crate::views::sync::SyncWorkbenchState;
use crate::worker::{WorkerCommand, WorkerEvent, WorkerHandle};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavTarget {
    Document { kind: DocKind, id: String },
    Sync,
    GitBackup,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Form,
    Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeEntryState {
    Testing { batch_id: Option<u64> },
    Finished(Box<ProbeResult>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Neutral,
    Success,
    Warning,
    Danger,
}

impl ToastTone {
    fn to_cpui(self) -> Tone {
        match self {
            ToastTone::Neutral => Tone::Neutral,
            ToastTone::Success => Tone::Success,
            ToastTone::Warning => Tone::Warning,
            ToastTone::Danger => Tone::Danger,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingToast {
    pub message: String,
    pub description: Option<String>,
    pub tone: ToastTone,
}

pub fn doc_key(kind: DocKind, id: &str) -> String {
    let prefix = match kind {
        DocKind::Agent => "agent",
        DocKind::Template => "template",
    };
    format!("{prefix}:{id}")
}

#[derive(Debug)]
pub(crate) struct SourceHighlightCache {
    format_id: String,
    lang: Option<SourceLang>,
    text: String,
    pub spans: Vec<HighlightSpan>,
    pub validation: Result<(), String>,
}

impl Default for SourceHighlightCache {
    fn default() -> Self {
        Self {
            format_id: String::new(),
            lang: None,
            text: String::new(),
            spans: Vec::new(),
            validation: Ok(()),
        }
    }
}

impl SourceHighlightCache {
    pub fn refresh(&mut self, format_id: &str, lang: SourceLang, text: &str) {
        if self.lang == Some(lang) && self.format_id == format_id && self.text == text {
            return;
        }
        self.spans = syntax::highlight_source(lang, text);
        self.validation = syntax::validate_source(format_id, text);
        self.lang = Some(lang);
        self.format_id.clear();
        self.format_id.push_str(format_id);
        self.text.clear();
        self.text.push_str(text);
    }
}

pub struct McpManagerApp {
    pub data_root: PathBuf,
    pub start_worker: bool,
    pub worker: Option<WorkerHandle>,
    pub logos: AgentLogos,
    pub agent_brands: HashMap<String, &'static str>,
    pub config: AppConfig,
    pub docs: Vec<DocRef>,
    pub docs_rev: u64,
    pub scan_error: Option<String>,
    pub scanning: bool,
    pub nav: Option<NavTarget>,
    pub view_mode: ViewMode,
    pub doc_raw: String,
    pub doc_entries: Vec<McpEntry>,
    pub doc_error: Option<String>,
    pub source_buf: String,
    pub source_dirty: bool,
    pub(crate) source_highlights: SourceHighlightCache,
    pub table_sort: Option<Sort>,
    pub table_column_widths: Vec<f32>,
    pub selected_entry_name: Option<String>,
    pub inspector_open: bool,
    pub inspector_creating: bool,
    pub inspector_tab: InspectorTab,
    pub inspector_draft: Option<InspectorDraft>,
    pub inspector_tool_filter: String,
    pub(crate) inspector_sync_targets: HashSet<String>,
    pub(crate) inspector_sync_previews: Option<InspectorSyncCache>,
    pub(crate) inspector_sync_confirm_open: bool,
    pub(crate) inspector_sync_pending: Option<PendingInspectorSync>,
    inspector_width_dirty: bool,
    last_persisted_inspector_width: f32,
    pub form_dirty: bool,
    pub probe_states: HashMap<(String, String), ProbeEntryState>,
    probe_one_pending: HashSet<(String, String)>,
    pub batch_probing_doc: Option<String>,
    next_batch_id: u64,
    active_batch_ids: HashMap<String, u64>,
    pub git_status: Option<GitRepoStatus>,
    pub git_history: Vec<SnapshotCommit>,
    pub git_diff: Option<(String, Vec<SnapshotChange>)>,
    pub git_error: Option<String>,
    pub git_in_flight: usize,
    pub refresh_git_after_scan: bool,
    pub show_missing_agents: bool,
    pub filter_text: String,
    pub pending_toasts: Vec<PendingToast>,
    pub pending_appearance_sync: bool,
    pub pending_locale_sync: bool,
    pub quick_jump_open: bool,
    pub quick_jump_query: String,
    pub quick_jump_selected_idx: usize,
    pub quick_jump_hovered_idx: Option<usize>,
    pub quick_jump_server_index: Vec<QuickJumpServerEntry>,
    pub sync_state: SyncWorkbenchState,
    pub git_state: GitBackupState,
    pub settings_state: SettingsState,
    pub update_state: UpdateState,
    update_manual_requested: bool,
    pub create_template_open: bool,
    pub create_template_name: String,
    pub create_template_error: Option<String>,
    pub rename_template_open: bool,
    pub rename_template_id: Option<String>,
    pub rename_template_name: String,
    pub rename_template_error: Option<String>,
    pub delete_template_open: bool,
    pub delete_template_target: Option<(String, String)>,
    pub delete_mcp_open: bool,
    pub delete_mcp_name: Option<String>,
    pub paste_json_open: bool,
    pub paste_json_raw: String,
    pub paste_json_bare_name: String,
    pub paste_json_error: Option<String>,
    pub platform_supported: bool,
}

impl McpManagerApp {
    pub fn new(data_root: PathBuf, start_worker: bool) -> Self {
        let config = load_app_config(&data_root).unwrap_or_default();
        let logos = AgentLogos::load();
        let agent_brands = all_agent_adapters()
            .into_iter()
            .map(|adapter| (adapter.id().to_string(), adapter.brand_key()))
            .collect();

        let (docs, scan_error) = match scan::scan_all(&data_root) {
            Ok(docs) => (docs, None),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };

        let initial_nav = pick_initial_nav(&config, &docs);
        let show_missing_agents = config.show_missing_agents;
        let last_persisted_inspector_width = config.inspector_width;

        let mut app = Self {
            data_root,
            start_worker,
            worker: None,
            logos,
            agent_brands,
            config,
            docs,
            docs_rev: 0,
            scan_error,
            scanning: false,
            nav: initial_nav,
            view_mode: ViewMode::default(),
            doc_raw: String::new(),
            doc_entries: Vec::new(),
            doc_error: None,
            source_buf: String::new(),
            source_dirty: false,
            source_highlights: SourceHighlightCache::default(),
            table_sort: None,
            table_column_widths: Vec::new(),
            selected_entry_name: None,
            inspector_open: false,
            inspector_creating: false,
            inspector_tab: InspectorTab::default(),
            inspector_draft: None,
            inspector_tool_filter: String::new(),
            inspector_sync_targets: HashSet::new(),
            inspector_sync_previews: None,
            inspector_sync_confirm_open: false,
            inspector_sync_pending: None,
            inspector_width_dirty: false,
            last_persisted_inspector_width,
            form_dirty: false,
            probe_states: HashMap::new(),
            probe_one_pending: HashSet::new(),
            batch_probing_doc: None,
            next_batch_id: 0,
            active_batch_ids: HashMap::new(),
            git_status: None,
            git_history: Vec::new(),
            git_diff: None,
            git_error: None,
            git_in_flight: 0,
            refresh_git_after_scan: false,
            show_missing_agents,
            filter_text: String::new(),
            pending_toasts: Vec::new(),
            pending_appearance_sync: false,
            pending_locale_sync: false,
            quick_jump_open: false,
            quick_jump_query: String::new(),
            quick_jump_selected_idx: 0,
            quick_jump_hovered_idx: None,
            quick_jump_server_index: Vec::new(),
            sync_state: SyncWorkbenchState::default(),
            git_state: GitBackupState::default(),
            settings_state: SettingsState::default(),
            update_state: UpdateState::Idle,
            update_manual_requested: false,
            create_template_open: false,
            create_template_name: String::new(),
            create_template_error: None,
            rename_template_open: false,
            rename_template_id: None,
            rename_template_name: String::new(),
            rename_template_error: None,
            delete_template_open: false,
            delete_template_target: None,
            delete_mcp_open: false,
            delete_mcp_name: None,
            paste_json_open: false,
            paste_json_raw: String::new(),
            paste_json_bare_name: String::new(),
            paste_json_error: None,
            platform_supported: platform::is_supported(),
        };
        app.reload_active_doc_from_disk();
        app
    }

    pub fn bump_docs_rev(&mut self) {
        self.docs_rev = self.docs_rev.wrapping_add(1);
    }

    pub fn refresh_quick_jump_index(&mut self) {
        let mut index = Vec::new();
        for doc in &self.docs {
            if !doc.present {
                continue;
            }
            let Ok(adapter) = sync::resolve_doc(&self.data_root, doc) else {
                continue;
            };
            let Ok(entries) = adapter.list_entries() else {
                continue;
            };
            for entry in entries {
                index.push(QuickJumpServerEntry {
                    doc: doc.clone(),
                    name: entry.name,
                });
            }
        }
        self.quick_jump_server_index = index;
    }

    pub fn active_doc(&self) -> Option<&DocRef> {
        let Some(NavTarget::Document { kind, id }) = &self.nav else {
            return None;
        };
        self.docs
            .iter()
            .find(|doc| doc.kind == *kind && doc.id == *id)
    }

    pub fn brand_for_agent(&self, agent_id: &str) -> Option<&'static str> {
        self.agent_brands.get(agent_id).copied()
    }

    pub fn has_pending_git_changes(&self) -> bool {
        self.git_status
            .as_ref()
            .is_some_and(|status| !status.pending_changes.is_empty())
    }

    pub fn has_available_update(&self) -> bool {
        self.update_state.has_available_update()
    }

    pub fn trigger_update_check(&mut self) {
        self.update_manual_requested = true;
        if matches!(self.update_state, UpdateState::Checking) {
            return;
        }
        self.update_state = UpdateState::Checking;
        if let Some(worker) = &self.worker {
            worker.send(WorkerCommand::CheckForUpdates {
                trigger: CheckTrigger::Manual,
            });
        }
    }

    pub fn set_check_update_on_startup(&mut self, enabled: bool) {
        let mut next_config = self.config.clone();
        next_config.check_update_on_startup = enabled;
        if let Err(err) = save_app_config(&self.data_root, &next_config) {
            self.push_toast(ToastTone::Danger, err.to_string(), None);
        } else {
            self.config = next_config;
            if let Some(worker) = &self.worker {
                worker.send(WorkerCommand::SetCheckUpdateOnStartup(enabled));
            }
        }
    }

    pub fn is_git_busy(&self) -> bool {
        self.git_in_flight > 0
    }

    pub fn send_git_command(&mut self, cmd: WorkerCommand) {
        if let Some(worker) = &self.worker {
            self.git_in_flight += 1;
            worker.send(cmd);
        }
    }

    pub fn begin_probe_one(&mut self, doc_key: String, entry: &McpEntry) {
        let key = (doc_key.clone(), entry.name.clone());
        self.probe_one_pending.insert(key.clone());
        self.probe_states
            .insert(key, ProbeEntryState::Testing { batch_id: None });
        if let Some(worker) = &self.worker {
            worker.send(WorkerCommand::ProbeOne {
                doc_key,
                entry: entry.clone(),
                timeout_ms: self.config.probe_timeout_ms,
            });
        }
    }

    pub fn begin_probe_batch(&mut self, doc_key: String, entries: Vec<McpEntry>) {
        // Clear unfinished batch-owned Testing states from any superseded batch
        // without touching independent ProbeOne (batch_id: None) entries.
        if let Some(prev_doc) = self.batch_probing_doc.take()
            && let Some(prev_id) = self.active_batch_ids.remove(&prev_doc)
        {
            self.probe_states.retain(|(key, _), state| {
                !(key == &prev_doc
                    && matches!(state, ProbeEntryState::Testing { batch_id: Some(id) } if *id == prev_id))
            });
        }

        self.next_batch_id += 1;
        let batch_id = self.next_batch_id;
        self.batch_probing_doc = Some(doc_key.clone());
        self.active_batch_ids.insert(doc_key.clone(), batch_id);

        for entry in &entries {
            let key = (doc_key.clone(), entry.name.clone());
            if !matches!(
                self.probe_states.get(&key),
                Some(ProbeEntryState::Testing { batch_id: None })
            ) {
                self.probe_states.insert(
                    key,
                    ProbeEntryState::Testing {
                        batch_id: Some(batch_id),
                    },
                );
            }
        }

        if let Some(worker) = &self.worker {
            worker.send(WorkerCommand::ProbeAll {
                doc_key,
                entries,
                timeout_ms: self.config.probe_timeout_ms,
            });
        }
    }

    pub fn cancel_probe_batch(&mut self) {
        if let Some(worker) = &self.worker {
            worker.send(WorkerCommand::CancelProbes);
            return;
        }
        if let Some(doc_key) = self.batch_probing_doc.take() {
            let cleared_batch = self.active_batch_ids.remove(&doc_key);
            self.probe_states.retain(|(key, _), state| {
                if key != &doc_key {
                    return true;
                }
                match (state, cleared_batch) {
                    (ProbeEntryState::Testing { batch_id: Some(id) }, Some(target)) => {
                        *id != target
                    }
                    (ProbeEntryState::Testing { batch_id: Some(_) }, None) => false,
                    _ => true,
                }
            });
        }
    }

    pub fn active_supported_transports(&self) -> &'static [Transport] {
        self.active_doc()
            .and_then(|doc| sync::resolve_doc(&self.data_root, doc).ok())
            .map_or(&[Transport::Stdio, Transport::Http, Transport::Sse], |a| {
                a.supported_transports()
            })
    }

    pub fn ensure_inspector_draft_synced(&mut self) {
        if self.inspector_creating || self.form_dirty {
            return;
        }
        let Some(selected) = self.selected_entry_name.as_deref() else {
            return;
        };
        let active_doc_id = self.active_doc().map(|d| d.id.clone());
        let needs_sync = self
            .inspector_draft
            .as_ref()
            .is_none_or(|d| d.is_new || d.original_name.as_deref() != Some(selected));
        if needs_sync
            && let Some(entry) = self.doc_entries.iter().find(|entry| entry.name == selected)
        {
            let mut draft = InspectorDraft::from_entry(entry);
            draft.doc_id = active_doc_id;
            self.inspector_draft = Some(draft);
        }
    }

    pub fn open_entry_in_inspector(&mut self, name: &str) {
        let switched_entry = self.selected_entry_name.as_deref() != Some(name);
        let was_creating = self.inspector_creating;
        crate::views::document::apply_table_selection(
            &mut self.selected_entry_name,
            &mut self.inspector_open,
            &mut self.inspector_creating,
            Some(name.to_string()),
        );
        if was_creating {
            self.inspector_tab = InspectorTab::Diagnostics;
        }
        if switched_entry || was_creating {
            let active_doc_id = self.active_doc().map(|d| d.id.clone());
            self.form_dirty = false;
            self.inspector_tool_filter.clear();
            self.inspector_sync_targets.clear();
            self.inspector_sync_previews = None;
            self.inspector_draft = self
                .doc_entries
                .iter()
                .find(|entry| entry.name == name)
                .map(|entry| {
                    let mut draft = InspectorDraft::from_entry(entry);
                    draft.doc_id = active_doc_id.clone();
                    draft
                });
        }
    }

    pub fn close_inspector(&mut self) {
        crate::views::document::apply_table_selection(
            &mut self.selected_entry_name,
            &mut self.inspector_open,
            &mut self.inspector_creating,
            None,
        );
        self.form_dirty = false;
        self.inspector_draft = None;
        self.inspector_tool_filter.clear();
        self.inspector_sync_targets.clear();
        self.inspector_sync_previews = None;
    }

    pub fn open_add_server_draft(&mut self) {
        let default_transport = self
            .active_supported_transports()
            .first()
            .copied()
            .unwrap_or(Transport::Stdio);
        let active_doc_id = self.active_doc().map(|d| d.id.clone());
        self.view_mode = ViewMode::Form;
        self.selected_entry_name = None;
        self.form_dirty = false;
        self.inspector_open = true;
        self.inspector_creating = true;
        self.inspector_tab = InspectorTab::Configuration;
        let mut draft = InspectorDraft::new_empty(default_transport);
        draft.doc_id = active_doc_id;
        self.inspector_draft = Some(draft);
        self.inspector_tool_filter.clear();
        self.inspector_sync_targets.clear();
        self.inspector_sync_previews = None;
    }

    pub fn duplicate_entry_into_draft(&mut self, entry: &McpEntry) {
        let active_doc_id = self.active_doc().map(|d| d.id.clone());
        let mut draft = InspectorDraft::from_entry(entry);
        draft.doc_id = active_doc_id;
        draft.is_new = true;
        draft.original_name = None;
        draft.name = unique_copy_name(&self.doc_entries, &entry.name);
        draft.validation_error = None;
        self.view_mode = ViewMode::Form;
        self.selected_entry_name = None;
        self.inspector_open = true;
        self.inspector_creating = true;
        self.inspector_tab = InspectorTab::Configuration;
        self.inspector_draft = Some(draft);
        self.form_dirty = true;
        self.inspector_tool_filter.clear();
        self.inspector_sync_targets.clear();
        self.inspector_sync_previews = None;
    }

    pub fn save_inspector_draft(&mut self, test_after: bool) -> Result<McpEntry, String> {
        let Some(doc) = self.active_doc().cloned() else {
            return Err("no active document selected".into());
        };
        let adapter = sync::resolve_doc(&self.data_root, &doc).map_err(|err| err.to_string())?;
        let supported = adapter.supported_transports();
        let (is_creating, entry) = {
            let Some(draft) = self.inspector_draft.as_mut() else {
                return Err("no inspector draft open".into());
            };
            let entry = match draft.build_entry(supported) {
                Ok(entry) => {
                    draft.validation_error = None;
                    entry
                }
                Err(err) => {
                    draft.validation_error = Some(err.clone());
                    return Err(err);
                }
            };
            (draft.is_new, entry)
        };

        if is_creating
            && self
                .doc_entries
                .iter()
                .any(|existing| existing.name == entry.name)
        {
            let err = cpui::t!("field-name-exists", name = entry.name.as_str()).to_string();
            if let Some(draft) = self.inspector_draft.as_mut() {
                draft.validation_error = Some(err.clone());
            }
            return Err(err);
        }

        if let Err(err) = adapter.upsert_entry(&entry) {
            let msg = err.to_string();
            if let Some(draft) = self.inspector_draft.as_mut() {
                draft.validation_error = Some(msg.clone());
            }
            self.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }

        self.source_dirty = false;
        self.form_dirty = false;
        self.inspector_creating = false;
        self.selected_entry_name = Some(entry.name.clone());
        self.inspector_sync_targets.clear();
        self.inspector_sync_previews = None;
        self.reload_active_doc_from_disk();
        self.mark_active_doc_present(self.doc_entries.len());
        let saved_entry = self
            .doc_entries
            .iter()
            .find(|item| item.name == entry.name)
            .cloned()
            .unwrap_or(entry);
        self.inspector_draft = Some(InspectorDraft::from_entry(&saved_entry).for_doc(&doc.id));
        self.push_toast(ToastTone::Success, cpui::t!("mcp-saved").to_string(), None);
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));

        if test_after {
            self.inspector_tab = InspectorTab::Diagnostics;
            self.begin_probe_one(doc_key(doc.kind, &doc.id), &saved_entry);
        }
        Ok(saved_entry)
    }

    pub(crate) fn apply_inspector_sync_now(&mut self, pending: PendingInspectorSync) {
        let outcomes = sync::apply_sync_to_many(
            &self.data_root,
            &pending.source,
            &pending.targets,
            &pending.entry_name,
            pending.confirm_overwrite,
            pending.confirm_create_target,
        );
        let mut ok_count = 0usize;
        let mut skipped_count = 0usize;
        let mut failed_count = 0usize;
        let mut details: Vec<String> = Vec::new();
        for (target, result) in outcomes {
            match result {
                Ok(items) => {
                    for item in items {
                        match item.status.as_str() {
                            "added" | "overwritten" | "unchanged" => ok_count += 1,
                            "skipped" => {
                                skipped_count += 1;
                                if let Some(msg) = item.message.filter(|m| !m.trim().is_empty()) {
                                    details.push(format!("{}: {msg}", target.display_name));
                                }
                            }
                            _ => {
                                failed_count += 1;
                                let msg = item
                                    .message
                                    .filter(|m| !m.trim().is_empty())
                                    .unwrap_or_else(|| item.status.clone());
                                details.push(format!("{}: {msg}", target.display_name));
                            }
                        }
                    }
                }
                Err(err) => {
                    failed_count += 1;
                    details.push(format!("{}: {err}", target.display_name));
                }
            }
        }
        let description = (!details.is_empty()).then(|| details.join("; "));
        self.inspector_sync_targets.clear();
        self.inspector_sync_previews = None;
        if skipped_count == 0 && failed_count == 0 {
            self.push_toast(
                ToastTone::Success,
                cpui::t!("sync-summary-toast", ok = ok_count).to_string(),
                None,
            );
        } else {
            let tone = if failed_count > 0 {
                ToastTone::Danger
            } else {
                ToastTone::Warning
            };
            self.push_toast(
                tone,
                cpui::t!(
                    "sync-summary-toast-partial",
                    ok = ok_count,
                    skipped = skipped_count,
                    failed = failed_count
                )
                .to_string(),
                description,
            );
        }
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
    }

    pub fn record_inspector_width_change(&mut self, width_before: f32, pointer_down: bool) {
        let current = self.config.inspector_width;
        if (current - width_before).abs() > f32::EPSILON {
            self.inspector_width_dirty = true;
        }
        if self.inspector_width_dirty
            && !pointer_down
            && (current - self.last_persisted_inspector_width).abs() > f32::EPSILON
        {
            let mut next_config = self.config.clone();
            next_config.inspector_width = current;
            if let Err(err) = save_app_config(&self.data_root, &next_config) {
                self.config.inspector_width = self.last_persisted_inspector_width;
                self.inspector_width_dirty = false;
                self.push_toast(ToastTone::Danger, err.to_string(), None);
            } else {
                self.config = next_config;
                self.inspector_width_dirty = false;
                self.last_persisted_inspector_width = current;
            }
        }
    }

    fn mark_active_doc_present(&mut self, entry_count: usize) {
        if let Some(NavTarget::Document { kind, id }) = &self.nav
            && let Some(doc) = self
                .docs
                .iter_mut()
                .find(|doc| doc.kind == *kind && doc.id == *id)
        {
            doc.present = true;
            doc.entry_count = Some(entry_count);
        }
    }

    pub fn create_active_config_file(&mut self) -> Result<(), String> {
        let Some(doc) = self.active_doc().cloned() else {
            return Err("no active document selected".into());
        };
        let adapter = sync::resolve_doc(&self.data_root, &doc).map_err(|err| err.to_string())?;
        if let Err(err) = adapter.replace_all_entries(&[]) {
            let msg = err.to_string();
            self.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }
        self.mark_active_doc_present(0);
        self.source_dirty = false;
        self.form_dirty = false;
        self.reload_active_doc_from_disk();
        self.push_toast(
            ToastTone::Success,
            cpui::t!("config-created").to_string(),
            None,
        );
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(())
    }

    pub fn save_active_source(&mut self) -> Result<(), String> {
        let Some(doc) = self.active_doc().cloned() else {
            return Err("no active document selected".into());
        };
        let adapter = sync::resolve_doc(&self.data_root, &doc).map_err(|err| err.to_string())?;
        if let Err(err) = adapter.write_raw(&self.source_buf) {
            let msg = err.to_string();
            self.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }
        self.doc_raw.clone_from(&self.source_buf);
        self.source_dirty = false;
        match adapter.list_entries() {
            Ok(entries) => {
                self.mark_active_doc_present(entries.len());
                self.doc_entries = entries;
                self.doc_error = None;
            }
            Err(err) => {
                self.mark_active_doc_present(0);
                self.doc_entries.clear();
                self.doc_error = Some(err.to_string());
            }
        }
        if !self.form_dirty && !self.inspector_creating {
            self.inspector_draft = None;
            self.inspector_sync_previews = None;
        }
        self.push_toast(
            ToastTone::Success,
            cpui::t!("source-saved").to_string(),
            None,
        );
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(())
    }

    pub fn revert_active_source(&mut self) {
        self.source_buf.clone_from(&self.doc_raw);
        self.source_dirty = false;
    }

    pub fn request_rename_template(&mut self, id: String, display_name: String) {
        self.rename_template_id = Some(id);
        self.rename_template_name = display_name;
        self.rename_template_error = None;
        self.rename_template_open = true;
    }

    pub fn rename_template_now(&mut self, id: &str, name: &str) -> Result<(), String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(cpui::t!("template-name-required").to_string());
        }
        template_store::rename_template(&self.data_root, id, trimmed)
            .map_err(|err| err.to_string())?;
        self.docs = scan::scan_all(&self.data_root).map_err(|err| err.to_string())?;
        self.bump_docs_rev();
        self.push_toast(
            ToastTone::Success,
            cpui::t!("template-renamed").to_string(),
            None,
        );
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(())
    }

    pub fn request_delete_template(&mut self, id: String, display_name: String) {
        self.delete_template_target = Some((id, display_name));
        self.delete_template_open = true;
    }

    pub fn delete_template_now(&mut self, id: &str) -> Result<(), String> {
        if let Err(err) = template_store::delete_template(&self.data_root, id) {
            let msg = err.to_string();
            self.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }
        self.docs = scan::scan_all(&self.data_root).map_err(|err| err.to_string())?;
        self.bump_docs_rev();
        let was_active = matches!(
            &self.nav,
            Some(NavTarget::Document {
                kind: DocKind::Template,
                id: active_id,
            }) if active_id == id
        );
        if was_active {
            self.close_inspector();
            self.source_dirty = false;
            self.nav = pick_initial_nav(&self.config, &self.docs);
            self.reload_active_doc_from_disk();
        }
        self.push_toast(
            ToastTone::Success,
            cpui::t!("template-deleted").to_string(),
            None,
        );
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(())
    }

    pub fn request_delete_mcp(&mut self, entry_name: String) {
        self.delete_mcp_name = Some(entry_name);
        self.delete_mcp_open = true;
    }

    pub fn delete_mcp_entry_now(&mut self, name: &str) -> Result<(), String> {
        let Some(doc) = self.active_doc().cloned() else {
            return Err("no active document selected".into());
        };
        let adapter = sync::resolve_doc(&self.data_root, &doc).map_err(|err| err.to_string())?;
        if let Err(err) = adapter.remove_entry(name) {
            let msg = err.to_string();
            self.push_toast(ToastTone::Danger, msg.clone(), None);
            return Err(msg);
        }
        if self.selected_entry_name.as_deref() == Some(name) {
            self.close_inspector();
        }
        self.source_dirty = false;
        self.reload_active_doc_from_disk();
        self.mark_active_doc_present(self.doc_entries.len());
        self.push_toast(
            ToastTone::Success,
            cpui::t!("mcp-deleted").to_string(),
            None,
        );
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(())
    }

    pub fn import_pasted_entries(&mut self, incoming: Vec<McpEntry>) -> Result<usize, String> {
        let Some(doc) = self.active_doc().cloned() else {
            return Err("no active document selected".into());
        };
        let adapter = sync::resolve_doc(&self.data_root, &doc).map_err(|err| err.to_string())?;
        let supported = adapter.supported_transports();
        for entry in &incoming {
            if entry.name.trim().is_empty() {
                return Err(cpui::t!("field-name-required").to_string());
            }
            if !supported.contains(&entry.transport) {
                return Err(
                    cpui::t!("unsupported-transport", agent = doc.display_name.as_str())
                        .to_string(),
                );
            }
            match entry.transport {
                Transport::Stdio => {
                    if entry
                        .command
                        .as_deref()
                        .is_none_or(|cmd| cmd.trim().is_empty())
                    {
                        return Err(cpui::t!("field-command-required").to_string());
                    }
                }
                Transport::Http | Transport::Sse => {
                    if entry.url.as_deref().is_none_or(|url| url.trim().is_empty()) {
                        return Err(cpui::t!("field-url-required").to_string());
                    }
                }
                Transport::Other => {
                    return Err(cpui::t!("field-unsupported-other").to_string());
                }
            }
        }

        let imported_count = incoming.len();
        for entry in &incoming {
            adapter.upsert_entry(entry).map_err(|err| err.to_string())?;
        }
        self.mark_active_doc_present(self.doc_entries.len());
        self.source_dirty = false;
        self.form_dirty = false;
        self.reload_active_doc_from_disk();
        self.mark_active_doc_present(self.doc_entries.len());
        self.push_toast(
            ToastTone::Success,
            cpui::t!("entries-imported", count = imported_count).to_string(),
            None,
        );
        self.trigger_rescan();
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(imported_count)
    }

    pub fn push_toast(
        &mut self,
        tone: ToastTone,
        message: impl Into<String>,
        description: Option<String>,
    ) {
        self.pending_toasts.push(PendingToast {
            message: message.into(),
            description,
            tone,
        });
    }

    pub fn select_nav(&mut self, target: NavTarget) {
        let changed = self.nav.as_ref() != Some(&target);
        self.nav = Some(target.clone());
        if changed {
            self.filter_text.clear();
            self.close_inspector();
            self.inspector_tab = InspectorTab::Diagnostics;
            self.source_dirty = false;
        }
        match target {
            NavTarget::Document { kind, id } => {
                if !changed {
                    return;
                }
                if let Some(doc) = self
                    .docs
                    .iter()
                    .find(|doc| doc.kind == kind && doc.id == id)
                    .cloned()
                {
                    let mut next_config = self.config.clone();
                    next_config.last_selected = Some(doc);
                    if save_app_config(&self.data_root, &next_config).is_ok() {
                        self.config = next_config;
                    }
                }
                self.reload_active_doc_from_disk();
            }
            NavTarget::GitBackup => {
                self.send_git_command(WorkerCommand::GitRefreshStatus(self.docs.clone()));
                self.send_git_command(WorkerCommand::GitLoadHistory);
            }
            NavTarget::Sync | NavTarget::Settings => {}
        }
    }

    pub fn reload_active_doc_from_disk(&mut self) {
        let Some(doc) = self.active_doc().cloned() else {
            self.doc_raw.clear();
            self.doc_entries.clear();
            self.source_buf.clear();
            self.doc_error = None;
            if !self.form_dirty && !self.inspector_creating {
                self.inspector_draft = None;
                self.inspector_sync_previews = None;
            }
            return;
        };

        if !doc.present {
            self.doc_raw.clear();
            self.doc_entries.clear();
            self.source_buf.clear();
            self.doc_error = None;
            if !self.form_dirty && !self.inspector_creating {
                self.inspector_draft = None;
                self.inspector_sync_previews = None;
            }
            return;
        }

        let adapter = match sync::resolve_doc(&self.data_root, &doc) {
            Ok(adapter) => adapter,
            Err(err) => {
                self.doc_error = Some(err.to_string());
                return;
            }
        };

        match adapter.read_raw() {
            Ok(raw) => {
                self.source_buf.clone_from(&raw);
                self.doc_raw = raw;
            }
            Err(err) => {
                self.doc_error = Some(err.to_string());
                return;
            }
        }

        match adapter.list_entries() {
            Ok(entries) => {
                self.doc_entries = entries;
                self.doc_error = None;
            }
            Err(err) => {
                self.doc_entries.clear();
                self.doc_error = Some(err.to_string());
            }
        }
        if !self.form_dirty && !self.inspector_creating {
            self.inspector_draft = None;
            self.inspector_sync_previews = None;
        }
    }

    pub fn handle_worker_event(&mut self, ev: WorkerEvent) {
        match ev {
            WorkerEvent::Scanned(Ok(new_docs)) => {
                self.scanning = false;
                self.scan_error = None;
                self.docs = new_docs;
                self.bump_docs_rev();

                if self.nav.is_none() {
                    self.nav = pick_initial_nav(&self.config, &self.docs);
                }

                if let Some(NavTarget::Document { kind, id }) = self.nav.clone() {
                    let still_present =
                        self.docs.iter().any(|doc| doc.kind == kind && doc.id == id);
                    if still_present {
                        // Preserve in-progress source and inspector form buffers across background scans.
                        if !self.source_dirty && !self.form_dirty {
                            self.reload_active_doc_from_disk();
                        }
                    } else if !self.source_dirty && !self.form_dirty {
                        self.nav = pick_initial_nav(&self.config, &self.docs);
                        self.reload_active_doc_from_disk();
                    }
                }
                if self.refresh_git_after_scan {
                    self.refresh_git_after_scan = false;
                    let docs = self.docs.clone();
                    self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
                    self.send_git_command(WorkerCommand::GitLoadHistory);
                }
            }
            WorkerEvent::Scanned(Err(msg)) => {
                self.scanning = false;
                self.refresh_git_after_scan = false;
                self.scan_error = Some(msg);
            }
            WorkerEvent::ProbeStarted {
                doc_key,
                entry_name,
            } => {
                let key = (doc_key.clone(), entry_name);
                if matches!(
                    self.probe_states.get(&key),
                    Some(ProbeEntryState::Testing { .. })
                ) {
                    return;
                }
                if self.batch_probing_doc.as_deref() == Some(doc_key.as_str())
                    && let Some(&batch_id) = self.active_batch_ids.get(&doc_key)
                {
                    self.probe_states.insert(
                        key,
                        ProbeEntryState::Testing {
                            batch_id: Some(batch_id),
                        },
                    );
                } else if self.probe_one_pending.contains(&key) {
                    self.probe_states
                        .insert(key, ProbeEntryState::Testing { batch_id: None });
                }
                // Otherwise ignore stale ProbeStarted from a superseded/unknown batch.
            }
            WorkerEvent::ProbeFinished { doc_key, result } => {
                let key = (doc_key, result.entry_name.clone());
                self.probe_one_pending.remove(&key);
                self.probe_states
                    .insert(key, ProbeEntryState::Finished(Box::new(result)));
            }
            WorkerEvent::BatchFinished { doc_key } => {
                if self.batch_probing_doc.as_deref() == Some(doc_key.as_str()) {
                    self.batch_probing_doc = None;
                }
                let cleared_batch = self.active_batch_ids.remove(&doc_key);
                self.probe_states.retain(|(key, _), state| {
                    if key != &doc_key {
                        return true;
                    }
                    match (state, cleared_batch) {
                        (ProbeEntryState::Testing { batch_id: Some(id) }, Some(target)) => {
                            *id != target
                        }
                        (ProbeEntryState::Testing { batch_id: Some(_) }, None) => false,
                        _ => true,
                    }
                });
            }
            WorkerEvent::GitStatusLoaded(Ok(status)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = None;
                if !self.git_state.remote_url_dirty {
                    self.git_state.remote_url_buf = status.remote_url.clone().unwrap_or_default();
                }
                self.git_status = Some(status);
            }
            WorkerEvent::GitStatusLoaded(Err(msg)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = Some(msg);
            }
            WorkerEvent::GitSnapshotCreated(Ok(commit)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = None;
                self.git_state.commit_message.clear();
                self.git_history.retain(|item| item.sha != commit.sha);
                self.git_history.insert(0, commit);
                self.push_toast(
                    ToastTone::Success,
                    cpui::t!("snapshot-created").to_string(),
                    None,
                );
                let docs = self.docs.clone();
                self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
                self.send_git_command(WorkerCommand::GitLoadHistory);
            }
            WorkerEvent::GitSnapshotCreated(Err(msg)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = Some(msg.clone());
                self.push_toast(ToastTone::Danger, msg, None);
            }
            WorkerEvent::GitHistoryLoaded(Ok(history)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = None;
                self.git_history = history;
            }
            WorkerEvent::GitHistoryLoaded(Err(msg)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = Some(msg);
            }
            WorkerEvent::GitDiffLoaded { sha, result } => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                match result {
                    Ok(changes) => {
                        self.git_diff = Some((sha, changes));
                    }
                    Err(msg) => {
                        self.git_error = Some(msg);
                    }
                }
            }
            WorkerEvent::GitRemoteOpFinished { op, result } => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                match result {
                    Ok(msg) => {
                        let (toast_msg, description) = match op {
                            "push" => (cpui::t!("push-done").to_string(), None),
                            "pull" => (cpui::t!("pull-done").to_string(), None),
                            "set_remote" => {
                                self.git_state.remote_url_dirty = false;
                                (
                                    cpui::t!("git-remote-saved").to_string(),
                                    (!msg.is_empty()).then_some(msg),
                                )
                            }
                            _ => (msg, None),
                        };
                        self.push_toast(ToastTone::Success, toast_msg, description);
                        let docs = self.docs.clone();
                        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
                        self.send_git_command(WorkerCommand::GitLoadHistory);
                    }
                    Err(msg) => {
                        self.git_error = Some(msg.clone());
                        self.push_toast(ToastTone::Danger, msg, None);
                    }
                }
            }
            WorkerEvent::GitRestored(Ok(results)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = None;
                self.git_diff = None;
                self.git_state.selected_sha = None;
                self.git_state.restore_selected.clear();
                self.refresh_git_after_scan = true;
                let ok_count = results.iter().filter(|r| r.ok).count();
                let failed: Vec<String> = results
                    .iter()
                    .filter(|r| !r.ok)
                    .map(|r| {
                        let detail = r.message.as_deref().unwrap_or("failed");
                        format!("{}: {detail}", r.display_name)
                    })
                    .collect();
                if failed.is_empty() {
                    self.push_toast(
                        ToastTone::Success,
                        cpui::t!("git-restore-summary", ok = ok_count).to_string(),
                        None,
                    );
                } else {
                    self.push_toast(
                        ToastTone::Warning,
                        cpui::t!(
                            "git-restore-summary-partial",
                            ok = ok_count,
                            failed = failed.len()
                        )
                        .to_string(),
                        Some(failed.join("; ")),
                    );
                }
                self.trigger_rescan();
            }
            WorkerEvent::GitRestored(Err(msg)) => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                self.git_error = Some(msg.clone());
                self.push_toast(ToastTone::Danger, msg, None);
            }
            WorkerEvent::GitSnapshotDeleted { sha, result } => {
                self.git_in_flight = self.git_in_flight.saturating_sub(1);
                match result {
                    Ok(()) => {
                        self.git_error = None;
                        self.git_diff = None;
                        self.git_state.selected_sha = None;
                        self.git_state.restore_selected.clear();
                        self.git_state.delete_target = None;
                        self.git_history.retain(|item| item.sha != sha);
                        self.push_toast(
                            ToastTone::Success,
                            cpui::t!("snapshot-deleted").to_string(),
                            None,
                        );
                        let docs = self.docs.clone();
                        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
                        self.send_git_command(WorkerCommand::GitLoadHistory);
                    }
                    Err(msg) => {
                        self.git_error = Some(msg.clone());
                        self.push_toast(ToastTone::Danger, msg, None);
                    }
                }
            }
            WorkerEvent::UpdateCheckStarted { trigger } => {
                if trigger == CheckTrigger::Manual || matches!(self.update_state, UpdateState::Idle)
                {
                    self.update_state = UpdateState::Checking;
                }
            }
            WorkerEvent::UpdateCheckFinished { trigger, result } => {
                let effective_trigger = if std::mem::take(&mut self.update_manual_requested) {
                    CheckTrigger::Manual
                } else {
                    trigger
                };
                match result {
                    Ok(UpdateCheckOutcome::UpToDate) => {
                        self.update_state = UpdateState::UpToDate {
                            checked_at_ms: unix_now_ms(),
                        };
                    }
                    Ok(UpdateCheckOutcome::Available(release)) => {
                        let version = release.version.clone();
                        self.update_state = UpdateState::Available(release);
                        if effective_trigger == CheckTrigger::Startup {
                            self.push_toast(
                                ToastTone::Neutral,
                                cpui::t!("update-available-toast", version = version.as_str())
                                    .to_string(),
                                Some(cpui::t!("update-available-toast-desc").to_string()),
                            );
                        }
                    }
                    Err(message) => {
                        if effective_trigger == CheckTrigger::Startup {
                            self.update_state = UpdateState::Idle;
                        } else {
                            self.update_state = UpdateState::Failed { message };
                        }
                    }
                }
            }
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> Result<(), String> {
        let mut next_config = self.config.clone();
        next_config.theme = mode;
        save_app_config(&self.data_root, &next_config).map_err(|err| err.to_string())?;
        self.config = next_config;
        self.pending_appearance_sync = true;
        Ok(())
    }

    pub fn set_locale_pref(&mut self, locale: &str) -> Result<(), String> {
        validate_locale(locale)?;
        let mut next_config = self.config.clone();
        next_config.locale = locale.to_string();
        save_app_config(&self.data_root, &next_config).map_err(|err| err.to_string())?;
        self.config = next_config;
        self.pending_locale_sync = true;
        Ok(())
    }

    pub fn set_show_missing_agents(&mut self, show: bool) {
        let mut next_config = self.config.clone();
        next_config.show_missing_agents = show;
        if let Err(err) = save_app_config(&self.data_root, &next_config) {
            self.push_toast(ToastTone::Danger, err.to_string(), None);
        } else {
            self.config = next_config;
            self.show_missing_agents = show;
        }
    }

    pub(crate) fn can_save_active_source(&mut self) -> bool {
        let Some(doc) = self.active_doc() else {
            return false;
        };
        let format_id = doc.format_id.clone();
        let doc_present = doc.present;
        let lang = syntax::lang_for_format(&format_id);
        self.source_highlights
            .refresh(&format_id, lang, &self.source_buf);
        self.source_highlights.validation.is_ok()
            && (self.source_dirty || (!doc_present && !self.source_buf.trim().is_empty()))
    }

    fn any_modal_open(&self, ui: &Ui<'_>) -> bool {
        const MODAL_DIALOG_KEYS: &[&str] = &[
            "quick-jump",
            "sync-workbench-confirm",
            "git-restore-confirm",
            "git-delete-confirm",
            "create-template",
            "rename-template",
            "delete-template",
            "delete-mcp",
            "paste-json",
            "inspector-sync-confirm",
        ];
        self.quick_jump_open
            || self.sync_state.confirm_open
            || self.git_state.restore_confirm_open
            || self.git_state.delete_confirm_open
            || self.create_template_open
            || self.rename_template_open
            || self.delete_template_open
            || self.delete_mcp_open
            || self.paste_json_open
            || self.inspector_sync_confirm_open
            || MODAL_DIALOG_KEYS.iter().any(|key| ui.is_dialog_open(key))
    }

    pub fn trigger_rescan(&mut self) {
        self.scanning = true;
        if let Some(worker) = &self.worker {
            worker.send(WorkerCommand::Rescan);
        } else {
            let res = scan::scan_all(&self.data_root).map_err(|err| err.to_string());
            self.handle_worker_event(WorkerEvent::Scanned(res));
        }
    }

    pub fn create_template_now(&mut self, name: &str) -> Result<DocRef, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(cpui::t!("template-name-required").to_string());
        }
        let meta = template_store::create_template(&self.data_root, trimmed)
            .map_err(|err| err.to_string())?;
        let docs = scan::scan_all(&self.data_root).map_err(|err| err.to_string())?;
        self.docs = docs;
        self.bump_docs_rev();
        let created = self
            .docs
            .iter()
            .find(|doc| doc.kind == DocKind::Template && doc.id == meta.id)
            .cloned()
            .ok_or_else(|| "created template not found after scan".to_string())?;
        self.select_nav(NavTarget::Document {
            kind: DocKind::Template,
            id: created.id.clone(),
        });
        let docs = self.docs.clone();
        self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        Ok(created)
    }

    fn drain_worker_events(&mut self) {
        let events = self
            .worker
            .as_ref()
            .map(WorkerHandle::try_recv_all)
            .unwrap_or_default();
        for ev in events {
            self.handle_worker_event(ev);
        }
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn pick_initial_nav(config: &AppConfig, docs: &[DocRef]) -> Option<NavTarget> {
    if let Some(last) = &config.last_selected
        && docs
            .iter()
            .any(|doc| doc.kind == last.kind && doc.id == last.id)
    {
        return Some(NavTarget::Document {
            kind: last.kind,
            id: last.id.clone(),
        });
    }
    docs.iter()
        .find(|doc| doc.present)
        .or_else(|| docs.first())
        .map(|doc| NavTarget::Document {
            kind: doc.kind,
            id: doc.id.clone(),
        })
}

impl App for McpManagerApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.start_worker && self.worker.is_none() {
            let handle = WorkerHandle::start(
                self.data_root.clone(),
                self.config.scan_interval_ms,
                self.config.check_update_on_startup,
                app.waker(),
            );
            self.worker = Some(handle);
            let docs = self.docs.clone();
            self.send_git_command(WorkerCommand::GitRefreshStatus(docs));
        }

        self.drain_worker_events();

        if app.windows().is_empty() {
            app.quit();
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.pending_appearance_sync {
            ui.set_appearance(theme::to_appearance(self.config.theme));
            self.pending_appearance_sync = false;
        }
        if self.pending_locale_sync {
            i18n::apply_language(ui, &self.config.locale);
            self.pending_locale_sync = false;
        }

        for toast in self.pending_toasts.drain(..) {
            let mut builder = ui.toast(&toast.message).tone(toast.tone.to_cpui());
            if let Some(desc) = toast.description {
                builder = builder.description(desc);
            }
            drop(builder);
        }

        if self.platform_supported && !self.any_modal_open(ui) {
            if ui.shortcut_pressed(Shortcut::command('k')) {
                self.quick_jump_open = true;
            }
            if ui.shortcut_pressed(Shortcut::command('r')) {
                self.trigger_rescan();
            }
            if ui.shortcut_pressed(Shortcut::command('s'))
                && matches!(self.nav, Some(NavTarget::Document { .. }))
            {
                if self.view_mode == ViewMode::Source {
                    if self.can_save_active_source() {
                        let _ = self.save_active_source();
                    }
                } else if self.inspector_open && self.inspector_tab == InspectorTab::Configuration {
                    let _ = self.save_inspector_draft(false);
                }
            }
            if ui.shortcut_pressed(Shortcut::command(Key::Enter))
                && matches!(self.nav, Some(NavTarget::Document { .. }))
                && self.view_mode == ViewMode::Form
                && self.inspector_open
                && self.inspector_tab == InspectorTab::Configuration
            {
                let _ = self.save_inspector_draft(true);
            }
        }

        if std::mem::take(&mut self.quick_jump_open) {
            self.quick_jump_query.clear();
            self.quick_jump_selected_idx = 0;
            self.quick_jump_hovered_idx = None;
            self.refresh_quick_jump_index();
            ui.open_dialog("quick-jump");
        }
        if std::mem::take(&mut self.sync_state.confirm_open) {
            ui.open_dialog("sync-workbench-confirm");
        }
        if std::mem::take(&mut self.git_state.restore_confirm_open) {
            ui.open_dialog("git-restore-confirm");
        }
        if std::mem::take(&mut self.git_state.delete_confirm_open) {
            ui.open_dialog("git-delete-confirm");
        }
        if std::mem::take(&mut self.create_template_open) {
            self.create_template_name.clear();
            self.create_template_error = None;
            ui.open_dialog("create-template");
        }
        if std::mem::take(&mut self.rename_template_open) {
            ui.open_dialog("rename-template");
        }
        if std::mem::take(&mut self.delete_template_open) {
            ui.open_dialog("delete-template");
        }
        if std::mem::take(&mut self.delete_mcp_open) {
            ui.open_dialog("delete-mcp");
        }
        if std::mem::take(&mut self.paste_json_open) {
            self.paste_json_raw.clear();
            self.paste_json_bare_name.clear();
            self.paste_json_error = None;
            ui.open_dialog("paste-json");
        }
        if std::mem::take(&mut self.inspector_sync_confirm_open) {
            ui.open_dialog("inspector-sync-confirm");
        }

        let t = ui.theme();
        if !self.platform_supported {
            views::render_unsupported_gate(ui);
            return;
        }

        ui.row().fill().bg(t.background).children(|ui| {
            views::sidebar::render_sidebar(self, ui);
            // 1px architectural hairline divider between sidebar and main workspace.
            ui.column().w(1).h_fill().bg(t.border);
            ui.column().fill().bg(t.background).children(|ui| {
                views::render_main_content(self, ui);
            });
        });

        views::render_dialogs(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mcp_core::adapters::AgentAdapter;
    use mcp_core::adapters::template_format::TemplateAdapter;
    use mcp_core::app_config::load_app_config;
    use mcp_core::domain::{DocKind, McpEntry, ThemeMode, Transport};
    use mcp_core::scan::scan_all;
    use mcp_core::template_store;

    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mcp-app-test-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        mcp_core::paths::ensure_data_layout_at(&dir).unwrap();
        dir
    }

    #[test]
    fn scan_event_preserves_in_progress_source_and_inspector_edits() {
        let data_root = unique_temp_dir("preserve-edits");
        let tpl = template_store::create_template(&data_root, "Work").unwrap();
        let adapter = TemplateAdapter::new(data_root.clone(), tpl.id.clone());
        adapter
            .upsert_entry(&McpEntry {
                name: "alpha".into(),
                transport: Transport::Stdio,
                command: Some("npx".into()),
                args: Some(vec!["-y".into(), "demo".into()]),
                url: None,
                headers: None,
                env: None,
                extras: Default::default(),
            })
            .unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.nav = Some(NavTarget::Document {
            kind: DocKind::Template,
            id: tpl.id.clone(),
        });
        app.source_buf = "// user unsaved draft".into();
        app.source_dirty = true;
        app.doc_entries = vec![McpEntry {
            name: "edited-local".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://example.test/mcp".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        }];
        app.selected_entry_name = Some("edited-local".into());
        app.form_dirty = true;

        // Modify disk behind the app's back.
        adapter
            .upsert_entry(&McpEntry {
                name: "external".into(),
                transport: Transport::Stdio,
                command: Some("uvx".into()),
                args: None,
                url: None,
                headers: None,
                env: None,
                extras: Default::default(),
            })
            .unwrap();
        let rescanned = scan_all(&data_root).unwrap();

        app.handle_worker_event(WorkerEvent::Scanned(Ok(rescanned)));

        assert_eq!(app.source_buf, "// user unsaved draft");
        assert!(app.source_dirty);
        assert!(app.form_dirty);
        assert_eq!(app.doc_entries.len(), 1);
        assert_eq!(app.doc_entries[0].name, "edited-local");
        assert_eq!(app.selected_entry_name.as_deref(), Some("edited-local"));

        // Fresh doc list metadata is still updated (entry_count reflects disk).
        let updated_tpl = app
            .docs
            .iter()
            .find(|d| d.kind == DocKind::Template && d.id == tpl.id)
            .unwrap();
        assert_eq!(updated_tpl.entry_count, Some(2));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn theme_and_locale_changes_persist_to_app_config() {
        let data_root = unique_temp_dir("persist-prefs");
        let mut app = McpManagerApp::new(data_root.clone(), false);

        app.set_theme_mode(ThemeMode::Dark).unwrap();
        app.set_locale_pref("zh-CN").unwrap();

        assert_eq!(app.config.theme, ThemeMode::Dark);
        assert_eq!(app.config.locale, "zh-CN");
        assert!(app.pending_appearance_sync);
        assert!(app.pending_locale_sync);

        let reloaded = load_app_config(&data_root).unwrap();
        assert_eq!(reloaded.theme, ThemeMode::Dark);
        assert_eq!(reloaded.locale, "zh-CN");

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn batch_finished_clears_only_matching_doc_batch_and_preserves_probe_one() {
        let data_root = unique_temp_dir("batch-finish");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        let mk_entry = |name: &str| McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };

        app.begin_probe_batch("agent:cursor".into(), vec![mk_entry("pending")]);
        app.begin_probe_one("agent:cursor".into(), &mk_entry("single"));
        app.probe_states.insert(
            ("agent:codex".into(), "other".into()),
            ProbeEntryState::Testing { batch_id: Some(99) },
        );

        app.handle_worker_event(WorkerEvent::BatchFinished {
            doc_key: "agent:cursor".into(),
        });

        assert!(app.batch_probing_doc.is_none());
        assert!(
            !app.probe_states
                .contains_key(&("agent:cursor".into(), "pending".into()))
        );
        assert!(matches!(
            app.probe_states
                .get(&("agent:cursor".into(), "single".into())),
            Some(ProbeEntryState::Testing { batch_id: None })
        ));
        assert!(matches!(
            app.probe_states
                .get(&("agent:codex".into(), "other".into())),
            Some(ProbeEntryState::Testing { batch_id: Some(99) })
        ));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn superseding_doc_a_batch_with_doc_b_clears_doc_a_unfinished_entries() {
        let data_root = unique_temp_dir("batch-supersede");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        let mk_entry = |name: &str| McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };

        app.begin_probe_batch("agent:a".into(), vec![mk_entry("a1"), mk_entry("a2")]);
        app.begin_probe_one("agent:a".into(), &mk_entry("a_single"));
        app.begin_probe_batch("agent:b".into(), vec![mk_entry("b1")]);

        assert_eq!(app.batch_probing_doc.as_deref(), Some("agent:b"));
        assert!(
            !app.probe_states
                .contains_key(&("agent:a".into(), "a1".into()))
        );
        assert!(
            !app.probe_states
                .contains_key(&("agent:a".into(), "a2".into()))
        );
        assert!(matches!(
            app.probe_states.get(&("agent:a".into(), "a_single".into())),
            Some(ProbeEntryState::Testing { batch_id: None })
        ));
        assert!(matches!(
            app.probe_states.get(&("agent:b".into(), "b1".into())),
            Some(ProbeEntryState::Testing { batch_id: Some(_) })
        ));

        // Delayed BatchFinished from doc A must not disturb doc B or doc A's ProbeOne.
        app.handle_worker_event(WorkerEvent::BatchFinished {
            doc_key: "agent:a".into(),
        });
        assert_eq!(app.batch_probing_doc.as_deref(), Some("agent:b"));
        assert!(matches!(
            app.probe_states.get(&("agent:b".into(), "b1".into())),
            Some(ProbeEntryState::Testing { batch_id: Some(_) })
        ));
        assert!(matches!(
            app.probe_states.get(&("agent:a".into(), "a_single".into())),
            Some(ProbeEntryState::Testing { batch_id: None })
        ));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn late_probe_started_from_superseded_batch_is_ignored() {
        let data_root = unique_temp_dir("late-probe-started");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        let mk_entry = |name: &str| McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };

        app.begin_probe_batch("agent:a".into(), vec![mk_entry("a1")]);
        app.begin_probe_batch("agent:b".into(), vec![mk_entry("b1")]);

        // Late ProbeStarted from superseded doc A must not be re-tagged as ProbeOne.
        app.handle_worker_event(WorkerEvent::ProbeStarted {
            doc_key: "agent:a".into(),
            entry_name: "a1".into(),
        });
        assert!(
            !app.probe_states
                .contains_key(&("agent:a".into(), "a1".into()))
        );

        app.handle_worker_event(WorkerEvent::BatchFinished {
            doc_key: "agent:a".into(),
        });
        assert!(
            !app.probe_states
                .contains_key(&("agent:a".into(), "a1".into()))
        );
        assert_eq!(app.batch_probing_doc.as_deref(), Some("agent:b"));
        assert!(matches!(
            app.probe_states.get(&("agent:b".into(), "b1".into())),
            Some(ProbeEntryState::Testing { batch_id: Some(_) })
        ));

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn git_in_flight_counter_and_post_scan_restore_refresh_ordering() {
        use mcp_core::git::{GitRepoStatus, SnapshotChange, SnapshotChangeKind, SnapshotItemKind};

        let data_root = unique_temp_dir("git-ordering");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.worker = Some(WorkerHandle::start(
            data_root.clone(),
            60_000,
            false,
            cpui::Waker::new(|| {}),
        ));

        app.select_nav(NavTarget::GitBackup);
        assert_eq!(app.git_in_flight, 2);
        assert!(app.is_git_busy());

        app.handle_worker_event(WorkerEvent::GitHistoryLoaded(Ok(Vec::new())));
        assert_eq!(app.git_in_flight, 1);
        assert!(app.is_git_busy());

        app.handle_worker_event(WorkerEvent::GitStatusLoaded(Ok(GitRepoStatus {
            git_available: true,
            initialized: true,
            remote_url: None,
            last_commit: None,
            pending_changes: Vec::new(),
        })));
        assert_eq!(app.git_in_flight, 0);
        assert!(!app.is_git_busy());

        // Restore clears git_diff and defers GitRefreshStatus until after Scanned updates docs.
        app.git_diff = Some((
            "abc123".into(),
            vec![SnapshotChange {
                kind: SnapshotItemKind::Template,
                id: "t1".into(),
                display_name: "Demo".into(),
                change: SnapshotChangeKind::Added,
                detail: None,
            }],
        ));
        app.git_in_flight = 1;
        app.handle_worker_event(WorkerEvent::GitRestored(Ok(Vec::new())));
        assert_eq!(app.git_in_flight, 0);
        assert!(app.git_diff.is_none());
        assert!(app.refresh_git_after_scan);

        let updated_docs = scan_all(&data_root).unwrap();
        app.handle_worker_event(WorkerEvent::Scanned(Ok(updated_docs)));
        assert!(!app.refresh_git_after_scan);
        assert_eq!(app.git_in_flight, 2);
        assert!(app.is_git_busy());

        drop(app);
        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn import_pasted_entries_preserves_untouched_codex_comments_and_prevalidates() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("paste-codex-preserve");
        let codex_path = data_root.join("config.toml");
        let original = r#"# top comment
model = "gpt-5"

[mcp_servers.existing]
# inline server comment
command = "npx"
args = ["-y", "keep-me"]
startup_timeout_sec = 20
"#;
        std::fs::write(&codex_path, original).unwrap();

        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs.push(DocRef {
            kind: DocKind::Agent,
            id: "codex".into(),
            display_name: "OpenAI Codex".into(),
            path: codex_path.display().to_string(),
            format_id: "codex-config-toml".into(),
            present: true,
            entry_count: Some(1),
            shared_file: true,
        });
        app.nav = Some(NavTarget::Document {
            kind: DocKind::Agent,
            id: "codex".into(),
        });
        // Remove any host codex doc before ours so active_doc resolves to our temp config.
        app.docs
            .retain(|d| d.id != "codex" || d.path == codex_path.display().to_string());
        app.reload_active_doc_from_disk();

        // Pre-validation rejects the entire batch before writing entry #1.
        let valid_new = McpEntry {
            name: "new-http".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://mcp.example.com/mcp".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let invalid_sse = McpEntry {
            name: "bad-sse".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://mcp.example.com/sse".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        assert!(
            app.import_pasted_entries(vec![valid_new.clone(), invalid_sse])
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&codex_path).unwrap(), original);

        // Importing a valid entry upserts only the incoming entry, preserving comments on existing.
        assert_eq!(app.import_pasted_entries(vec![valid_new]).unwrap(), 1);
        let updated = std::fs::read_to_string(&codex_path).unwrap();
        assert!(updated.contains("# top comment"), "{updated}");
        assert!(updated.contains("# inline server comment"), "{updated}");
        assert!(updated.contains("startup_timeout_sec = 20"), "{updated}");
        assert!(updated.contains("new-http"), "{updated}");

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn can_save_active_source_and_modal_shortcut_guards() {
        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("source-save-guards");
        let missing_path = data_root.join("missing.toml");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.docs = vec![DocRef {
            kind: DocKind::Agent,
            id: "codex".into(),
            display_name: "OpenAI Codex".into(),
            path: missing_path.display().to_string(),
            format_id: "codex-config-toml".into(),
            present: false,
            entry_count: None,
            shared_file: true,
        }];
        app.nav = Some(NavTarget::Document {
            kind: DocKind::Agent,
            id: "codex".into(),
        });
        app.view_mode = ViewMode::Source;

        // Missing file with empty/whitespace buffer must not allow saving an empty file.
        app.source_buf = "   \n".into();
        app.source_dirty = false;
        assert!(!app.can_save_active_source());

        // Missing file with valid non-empty buffer is saveable.
        app.source_buf = "[mcp_servers.a]\ncommand = \"npx\"\n".into();
        assert!(app.can_save_active_source());

        // Present clean file is not saveable; invalid dirty buffer is not saveable.
        app.docs[0].present = true;
        app.source_dirty = false;
        assert!(!app.can_save_active_source());
        app.source_dirty = true;
        app.source_buf = "[mcp_servers.\n".into();
        assert!(!app.can_save_active_source());

        // While a modal dialog is open, Ctrl/Cmd+S does not write to disk.
        app.docs[0].present = false;
        app.source_dirty = true;
        app.source_buf = "[mcp_servers.a]\ncommand = \"npx\"\n".into();
        app.quick_jump_open = true;
        let mut harness = cpui_test::Harness::new(app);
        harness.frame();
        harness.shortcut(Shortcut::command('s'));
        assert!(
            !missing_path.exists(),
            "Ctrl/Cmd+S must be ignored while Quick Jump dialog is open"
        );

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn git_commit_and_remote_drafts_clear_only_on_worker_success() {
        use mcp_core::git::SnapshotCommit;

        let data_root = unique_temp_dir("git-drafts");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.git_state.commit_message = "my snapshot".into();
        app.git_state.remote_url_buf = "https://example.com/repo.git".into();
        app.git_state.remote_url_dirty = true;

        app.handle_worker_event(WorkerEvent::GitSnapshotCreated(Err("boom".into())));
        app.handle_worker_event(WorkerEvent::GitRemoteOpFinished {
            op: "set_remote",
            result: Err("bad url".into()),
        });
        assert_eq!(app.git_state.commit_message, "my snapshot");
        assert!(app.git_state.remote_url_dirty);

        app.handle_worker_event(WorkerEvent::GitSnapshotCreated(Ok(SnapshotCommit {
            sha: "abc123456789".into(),
            short_sha: "abc1234".into(),
            timestamp: "2026-12-21T07:00:00Z".into(),
            message: "my snapshot".into(),
            item_count: 0,
        })));
        app.handle_worker_event(WorkerEvent::GitRemoteOpFinished {
            op: "set_remote",
            result: Ok("saved".into()),
        });
        assert!(app.git_state.commit_message.is_empty());
        assert!(!app.git_state.remote_url_dirty);

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn update_startup_available_sets_state_and_pushes_single_toast() {
        use mcp_core::updater::{CheckTrigger, ReleaseInfo, UpdateCheckOutcome, UpdateState};

        let _guard = crate::i18n::I18N_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::install_i18n("en-US");

        let data_root = unique_temp_dir("update-startup-avail");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        assert_eq!(app.update_state, UpdateState::Idle);
        assert!(!app.has_available_update());

        app.handle_worker_event(WorkerEvent::UpdateCheckStarted {
            trigger: CheckTrigger::Startup,
        });
        assert_eq!(app.update_state, UpdateState::Checking);

        let release = ReleaseInfo {
            version: "0.9.0".into(),
            tag_name: "v0.9.0".into(),
            release_url: "https://github.com/1gcat/mcp-manager/releases/tag/v0.9.0".into(),
            published_at: None,
            notes: "### New Features\n- Faster sync".into(),
        };
        app.handle_worker_event(WorkerEvent::UpdateCheckFinished {
            trigger: CheckTrigger::Startup,
            result: Ok(UpdateCheckOutcome::Available(release.clone())),
        });

        assert!(app.has_available_update());
        assert_eq!(app.update_state, UpdateState::Available(release));
        assert_eq!(app.pending_toasts.len(), 1);
        assert_eq!(app.pending_toasts[0].tone, ToastTone::Neutral);
        assert!(app.pending_toasts[0].message.contains("0.9.0"));
        assert!(app.pending_toasts[0].description.is_some());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn update_startup_error_resets_silently_to_idle_without_toast() {
        use mcp_core::updater::{CheckTrigger, UpdateState};

        let data_root = unique_temp_dir("update-startup-err");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        app.handle_worker_event(WorkerEvent::UpdateCheckStarted {
            trigger: CheckTrigger::Startup,
        });
        app.handle_worker_event(WorkerEvent::UpdateCheckFinished {
            trigger: CheckTrigger::Startup,
            result: Err("offline".into()),
        });

        assert_eq!(app.update_state, UpdateState::Idle);
        assert!(app.pending_toasts.is_empty());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn update_manual_error_enters_failed_without_toast_and_manual_check_promotes_inflight_startup()
    {
        use mcp_core::updater::{CheckTrigger, UpdateState};

        let data_root = unique_temp_dir("update-manual-err");
        let mut app = McpManagerApp::new(data_root.clone(), false);

        app.trigger_update_check();
        assert_eq!(app.update_state, UpdateState::Checking);
        app.handle_worker_event(WorkerEvent::UpdateCheckFinished {
            trigger: CheckTrigger::Manual,
            result: Err("HTTP 500".into()),
        });
        assert_eq!(
            app.update_state,
            UpdateState::Failed {
                message: "HTTP 500".into()
            }
        );
        assert!(app.pending_toasts.is_empty());

        // Manual trigger while a startup check is already in flight promotes the result to Manual.
        app.update_state = UpdateState::Idle;
        app.handle_worker_event(WorkerEvent::UpdateCheckStarted {
            trigger: CheckTrigger::Startup,
        });
        assert_eq!(app.update_state, UpdateState::Checking);
        app.trigger_update_check();
        app.handle_worker_event(WorkerEvent::UpdateCheckFinished {
            trigger: CheckTrigger::Startup,
            result: Err("network timeout".into()),
        });
        assert_eq!(
            app.update_state,
            UpdateState::Failed {
                message: "network timeout".into()
            }
        );
        assert!(app.pending_toasts.is_empty());

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn set_check_update_on_startup_persists_to_app_config() {
        let data_root = unique_temp_dir("persist-startup-update");
        let mut app = McpManagerApp::new(data_root.clone(), false);
        assert!(app.config.check_update_on_startup);

        app.set_check_update_on_startup(false);
        assert!(!app.config.check_update_on_startup);
        assert!(!load_app_config(&data_root).unwrap().check_update_on_startup);

        app.set_check_update_on_startup(true);
        assert!(app.config.check_update_on_startup);
        assert!(load_app_config(&data_root).unwrap().check_update_on_startup);

        let _ = std::fs::remove_dir_all(&data_root);
    }

    #[test]
    fn update_manual_started_event_transitions_state_back_to_checking_after_startup_finish() {
        use mcp_core::updater::{CheckTrigger, UpdateCheckOutcome, UpdateState};

        let data_root = unique_temp_dir("manual-started-sync");
        let mut app = McpManagerApp::new(data_root.clone(), false);

        // Simulate draining a completed startup check followed in the same batch by a newly started manual check.
        app.handle_worker_event(WorkerEvent::UpdateCheckFinished {
            trigger: CheckTrigger::Startup,
            result: Ok(UpdateCheckOutcome::UpToDate),
        });
        assert!(matches!(app.update_state, UpdateState::UpToDate { .. }));

        app.handle_worker_event(WorkerEvent::UpdateCheckStarted {
            trigger: CheckTrigger::Manual,
        });
        assert_eq!(app.update_state, UpdateState::Checking);

        let _ = std::fs::remove_dir_all(&data_root);
    }
}
