use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Value};

use crate::adapters::AgentAdapter;
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const FORMAT_ID: &str = "dsh-cordis-patch-yaml";
const MCP_CLIENT_PACKAGE: &str = "deepseek-ai/dsh-mcp-client";
const MCP_MANAGER_SERVER_PACKAGE: &str = "deepseek-ai/dsh-mcp-manager/server";
const MCP_MANAGER_PACKAGE: &str = "deepseek-ai/dsh-mcp-manager";
const JS_ENV_EXTRA: &str = "jsEnv";
const KNOWN_CONFIG_KEYS: &[&str] = &[
    "serverName",
    "transport",
    "command",
    "args",
    "url",
    "headers",
    "env",
];
const ALLOWED_TRANSPORTS: &[Transport] = &[Transport::Stdio, Transport::Http];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeepseekProfile {
    Global,
    Web,
    Desktop,
}

impl DeepseekProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Web => "web",
            Self::Desktop => "desktop",
        }
    }

    pub const fn agent_id(self) -> &'static str {
        match self {
            Self::Global => "deepseek-global",
            Self::Web => "deepseek-web",
            Self::Desktop => "deepseek-desktop",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Global => "DeepSeek Harness (Global)",
            Self::Web => "DeepSeek Harness (Web)",
            Self::Desktop => "DeepSeek Harness (Desktop)",
        }
    }

    const fn default_row_kind(self) -> RowKind {
        match self {
            Self::Global => RowKind::Client,
            Self::Web | Self::Desktop => RowKind::ManagerServer,
        }
    }
}

pub struct DeepseekAdapter {
    profile: DeepseekProfile,
    path_override: Option<PathBuf>,
}

impl DeepseekAdapter {
    pub fn global() -> Self {
        Self {
            profile: DeepseekProfile::Global,
            path_override: None,
        }
    }

    pub fn web() -> Self {
        Self {
            profile: DeepseekProfile::Web,
            path_override: None,
        }
    }

    pub fn desktop() -> Self {
        Self {
            profile: DeepseekProfile::Desktop,
            path_override: None,
        }
    }

    /// Backward-compatible alias for the web profile.
    pub fn new() -> Self {
        Self::web()
    }

    pub fn with_profile_path(profile: DeepseekProfile, path: PathBuf) -> Self {
        Self {
            profile,
            path_override: Some(path),
        }
    }

    /// Test helper: web profile with an explicit patch path.
    #[cfg(test)]
    pub fn with_path(path: PathBuf) -> Self {
        Self::with_profile_path(DeepseekProfile::Web, path)
    }

    fn resolved_path(&self) -> AppResult<PathBuf> {
        if let Some(path) = &self.path_override {
            return Ok(path.clone());
        }
        let dsh_home = std::env::var_os("DSH_HOME");
        let home = dirs::home_dir();
        resolve_deepseek_path(self.profile, dsh_home.as_deref(), home.as_deref())
    }

    fn read_or_empty(&self) -> AppResult<String> {
        let path = self.resolved_path()?;
        crate::adapters::read_or_skeleton(self.id(), &path, self.read_raw(), String::new)
    }
}

fn resolve_deepseek_path(
    profile: DeepseekProfile,
    dsh_home: Option<&OsStr>,
    home: Option<&Path>,
) -> AppResult<PathBuf> {
    let base = if let Some(dir) = crate::adapters::non_empty_env_dir(dsh_home) {
        PathBuf::from(dir)
    } else {
        let home =
            home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
        home.join(".dsh")
    };
    match profile {
        DeepseekProfile::Global => Ok(base.join("cordis.patch.yml")),
        DeepseekProfile::Web | DeepseekProfile::Desktop => Ok(base
            .join("profiles")
            .join(profile.as_str())
            .join("cordis.patch.yml")),
    }
}

impl Default for DeepseekAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAdapter for DeepseekAdapter {
    fn id(&self) -> &'static str {
        self.profile.agent_id()
    }

    fn display_name(&self) -> &'static str {
        self.profile.display_name()
    }

    fn format_id(&self) -> &'static str {
        FORMAT_ID
    }

    fn brand_key(&self) -> &'static str {
        "deepseek"
    }

    fn is_shared_config(&self) -> bool {
        true
    }

    fn supported_transports(&self) -> &'static [Transport] {
        ALLOWED_TRANSPORTS
    }

    fn config_path(&self) -> AppResult<PathBuf> {
        self.resolved_path()
    }

    fn detect(&self) -> AppResult<bool> {
        Ok(self.resolved_path()?.is_file())
    }

    fn read_raw(&self) -> AppResult<String> {
        let path = self.resolved_path()?;
        crate::adapters::read_config_text(self.id(), &path)
    }

    fn write_raw(&self, raw: &str) -> AppResult<()> {
        let path = self.resolved_path()?;
        let result = (|| {
            let _: Value = serde_yaml_ng::from_str(raw)?;
            crate::adapters::atomic_write_bytes(&path, raw.as_bytes())
        })();
        if let Err(err) = &result {
            tracing::error!(
                agent = self.id(),
                path = %path.display(),
                error = %err,
                "config write failed"
            );
        }
        result
    }

    fn list_entries(&self) -> AppResult<Vec<McpEntry>> {
        list_from_raw(&self.read_raw()?)
    }

    fn upsert_entry(&self, entry: &McpEntry) -> AppResult<()> {
        ensure_mappable(entry)?;
        let original = self.read_or_empty()?;
        let mut root = parse_patch_sequence(&original)?;
        let scans = scan_mcp_blocks(&original);
        let plan = upsert_with_plan(&mut root, &scans, entry, self.profile.default_row_kind())?;
        let serialized = serde_yaml_ng::to_string(&Value::Sequence(root))?;
        let updated = apply_js_plan(&serialized, &plan)?;
        self.write_raw(&updated)
    }

    fn remove_entry(&self, name: &str) -> AppResult<()> {
        let original = self.read_raw()?;
        let mut root = parse_patch_sequence(&original)?;
        let scans = scan_mcp_blocks(&original);
        let plan = remove_with_plan(&mut root, &scans, name)?;
        let serialized = serde_yaml_ng::to_string(&Value::Sequence(root))?;
        let updated = apply_js_plan(&serialized, &plan)?;
        self.write_raw(&updated)
    }

    fn replace_all_entries(&self, entries: &[McpEntry]) -> AppResult<()> {
        for entry in entries {
            ensure_mappable(entry)?;
        }
        let original = self.read_or_empty()?;
        let mut root = parse_patch_sequence(&original)?;
        let scans = scan_mcp_blocks(&original);
        let plan =
            replace_all_with_plan(&mut root, &scans, entries, self.profile.default_row_kind())?;
        let serialized = serde_yaml_ng::to_string(&Value::Sequence(root))?;
        let updated = apply_js_plan(&serialized, &plan)?;
        self.write_raw(&updated)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Client,
    ManagerServer,
}

impl RowKind {
    const fn package_name(self) -> &'static str {
        match self {
            Self::Client => "@deepseek-ai/dsh-mcp-client",
            Self::ManagerServer => "@deepseek-ai/dsh-mcp-manager/server",
        }
    }

    fn default_id(self, server_name: &str) -> String {
        match self {
            Self::Client => format!("mcp-{server_name}"),
            Self::ManagerServer => format!("mcp-server-{server_name}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ScannedKind {
    Row,
    ManagerServer,
}

fn bare_package(name: &str) -> &str {
    let trimmed = name.trim();
    trimmed.strip_prefix('@').unwrap_or(trimmed)
}

fn classify_row_package(name: &str) -> Option<RowKind> {
    match bare_package(name) {
        MCP_CLIENT_PACKAGE => Some(RowKind::Client),
        MCP_MANAGER_SERVER_PACKAGE => Some(RowKind::ManagerServer),
        _ => None,
    }
}

fn is_mcp_manager_package(name: &str) -> bool {
    bare_package(name) == MCP_MANAGER_PACKAGE
}

fn is_default_manager_id(id: &str) -> bool {
    matches!(id, "mcp-manager" | "mcp")
}

fn ensure_mappable(entry: &McpEntry) -> AppResult<()> {
    if entry.name.is_empty() {
        return Err(AppError::Message(
            "unsafe mapping: serverName must not be empty".into(),
        ));
    }
    match entry.transport {
        Transport::Stdio => {
            if entry
                .command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty())
            {
                return Err(AppError::Message(
                    "unsafe mapping: stdio entry requires command".into(),
                ));
            }
        }
        Transport::Http => {
            if entry.url.as_deref().is_none_or(|url| url.trim().is_empty()) {
                return Err(AppError::Message(
                    "unsafe mapping: http entry requires url".into(),
                ));
            }
        }
        Transport::Sse => {
            return Err(AppError::Message(
                "unsafe mapping: sse transport is not supported by DeepSeek Harness".into(),
            ));
        }
        Transport::Other => {
            return Err(AppError::Message(
                "unsafe mapping: transport cannot be represented in cordis.patch.yml".into(),
            ));
        }
    }
    if let Some(js_env) = entry.extras.get(JS_ENV_EXTRA) {
        let Some(obj) = js_env.as_object() else {
            return Err(AppError::Message(
                "unsafe mapping: jsEnv must be an object of strings".into(),
            ));
        };
        for (key, value) in obj {
            let Some(text) = value.as_str() else {
                return Err(AppError::Message(format!(
                    "unsafe mapping: jsEnv.{key} must be a string"
                )));
            };
            if text.contains('\n') || text.contains('\r') {
                return Err(AppError::Message(format!(
                    "unsafe mapping: jsEnv.{key} multi-line !!js cannot be preserved safely"
                )));
            }
        }
    }
    Ok(())
}

fn parse_patch_sequence(raw: &str) -> AppResult<Vec<Value>> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    match serde_yaml_ng::from_str::<Value>(raw)? {
        Value::Null => Ok(Vec::new()),
        Value::Sequence(seq) => Ok(seq),
        _ => Err(AppError::Message(
            "unsafe mapping: cordis.patch.yml root must be a YAML sequence".into(),
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockLoc {
    InsertRow {
        doc_idx: usize,
        item_idx: usize,
        kind: RowKind,
    },
    TopLevelRow {
        doc_idx: usize,
        kind: RowKind,
    },
    InsertManagerServer {
        doc_idx: usize,
        item_idx: usize,
        server_name: String,
    },
    TopLevelManagerServer {
        doc_idx: usize,
        server_name: String,
    },
}

impl BlockLoc {
    fn scanned_kind(&self) -> ScannedKind {
        match self {
            Self::InsertRow { .. } | Self::TopLevelRow { .. } => ScannedKind::Row,
            Self::InsertManagerServer { .. } | Self::TopLevelManagerServer { .. } => {
                ScannedKind::ManagerServer
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RootBlock {
    loc: BlockLoc,
    row_id: Option<String>,
    server_name: Option<String>,
    /// Index into `scans` matched to this block, if any.
    scan_idx: Option<usize>,
    /// Whether this block is the effective definition (not superseded by a later
    /// override targeting the same `id`).
    effective: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TopLevelRowSwitch {
    doc_idx: usize,
    row_id: String,
}

struct RootAnalysis {
    blocks: Vec<RootBlock>,
    row_switches: Vec<TopLevelRowSwitch>,
}

fn analyze_root(root: &[Value], scans: &[ScannedBlock]) -> RootAnalysis {
    let mut blocks: Vec<RootBlock> = Vec::new();
    let mut row_switches: Vec<TopLevelRowSwitch> = Vec::new();
    let mut inserted_row_kinds: BTreeMap<String, RowKind> = BTreeMap::new();
    let mut inserted_manager_ids: BTreeSet<String> = BTreeSet::new();
    let mut last_row_by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut last_manager_by_id: BTreeMap<String, Vec<usize>> = BTreeMap::new();

    let row_scan_indices: Vec<usize> = scans
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == ScannedKind::Row)
        .map(|(i, _)| i)
        .collect();
    let mgr_scan_indices: Vec<usize> = scans
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == ScannedKind::ManagerServer && s.server_name.is_some())
        .map(|(i, _)| i)
        .collect();
    let mut row_scan_at = 0usize;
    let mut mgr_scan_at = 0usize;

    for (doc_idx, item) in root.iter().enumerate() {
        let Some(map) = item.as_mapping() else {
            continue;
        };
        if let Some(seq) = map.get("insert").and_then(Value::as_sequence) {
            for (item_idx, plugin) in seq.iter().enumerate() {
                let Some(pmap) = plugin.as_mapping() else {
                    continue;
                };
                let pkg = pmap.get("name").and_then(Value::as_str);
                let row_id = non_empty_str(pmap, "id");
                if let Some(kind) = pkg.and_then(classify_row_package) {
                    if let Some(id) = &row_id {
                        inserted_row_kinds.insert(id.clone(), kind);
                    }
                    let has_config = pmap.get("config").and_then(Value::as_mapping).is_some();
                    if has_config {
                        let server_name = row_server_name_from_map(pmap).map(ToOwned::to_owned);
                        let scan_idx = match_next_scan(
                            scans,
                            &row_scan_indices,
                            &mut row_scan_at,
                            server_name.as_deref(),
                        );
                        let idx = blocks.len();
                        if let Some(id) = &row_id
                            && let Some(prev) = last_row_by_id.insert(id.clone(), idx)
                        {
                            blocks[prev].effective = false;
                        }
                        blocks.push(RootBlock {
                            loc: BlockLoc::InsertRow {
                                doc_idx,
                                item_idx,
                                kind,
                            },
                            row_id,
                            server_name,
                            scan_idx,
                            effective: true,
                        });
                    }
                } else if pkg.is_some_and(is_mcp_manager_package) {
                    if let Some(id) = &row_id {
                        inserted_manager_ids.insert(id.clone());
                    }
                    if let Some(servers) = manager_servers_map(pmap) {
                        let mut group = Vec::new();
                        for (k, _) in servers {
                            let Some(server_name) = k.as_str() else {
                                continue;
                            };
                            let scan_idx = match_next_scan(
                                scans,
                                &mgr_scan_indices,
                                &mut mgr_scan_at,
                                Some(server_name),
                            );
                            let idx = blocks.len();
                            group.push(idx);
                            blocks.push(RootBlock {
                                loc: BlockLoc::InsertManagerServer {
                                    doc_idx,
                                    item_idx,
                                    server_name: server_name.to_string(),
                                },
                                row_id: row_id.clone(),
                                server_name: Some(server_name.to_string()),
                                scan_idx,
                                effective: true,
                            });
                        }
                        if let Some(id) = &row_id
                            && let Some(prev_group) = last_manager_by_id.insert(id.clone(), group)
                        {
                            for prev in prev_group {
                                blocks[prev].effective = false;
                            }
                        }
                    }
                }
            }
            continue;
        }

        // Top-level patch item (no `insert`).
        let pkg = map.get("name").and_then(Value::as_str);
        let row_id = non_empty_str(map, "id");

        let matched_row_kind = pkg.and_then(classify_row_package).or_else(|| {
            if pkg.is_some() {
                return None;
            }
            if let Some(kind) = row_id
                .as_deref()
                .and_then(|id| inserted_row_kinds.get(id).copied())
            {
                return Some(kind);
            }
            if let Some(id) = row_id.as_deref()
                && row_server_name_from_map(map).is_some()
            {
                return Some(if id.starts_with("mcp-server-") {
                    RowKind::ManagerServer
                } else {
                    RowKind::Client
                });
            }
            None
        });

        if let Some(kind) = matched_row_kind {
            if map.get("config").and_then(Value::as_mapping).is_some() {
                let server_name = row_server_name_from_map(map).map(ToOwned::to_owned);
                let scan_idx = match_next_scan(
                    scans,
                    &row_scan_indices,
                    &mut row_scan_at,
                    server_name.as_deref(),
                );
                let idx = blocks.len();
                if let Some(id) = &row_id
                    && let Some(prev) = last_row_by_id.insert(id.clone(), idx)
                {
                    blocks[prev].effective = false;
                }
                blocks.push(RootBlock {
                    loc: BlockLoc::TopLevelRow { doc_idx, kind },
                    row_id,
                    server_name,
                    scan_idx,
                    effective: true,
                });
            } else if let Some(id) = row_id {
                row_switches.push(TopLevelRowSwitch {
                    doc_idx,
                    row_id: id,
                });
            }
            continue;
        }

        let is_manager_override = pkg.is_some_and(is_mcp_manager_package)
            || (pkg.is_none()
                && row_id.as_deref().is_some_and(|id| {
                    is_default_manager_id(id) || inserted_manager_ids.contains(id)
                }));

        if is_manager_override && let Some(servers) = manager_servers_map(map) {
            let mut group = Vec::new();
            for (k, _) in servers {
                let Some(server_name) = k.as_str() else {
                    continue;
                };
                let scan_idx = match_next_scan(
                    scans,
                    &mgr_scan_indices,
                    &mut mgr_scan_at,
                    Some(server_name),
                );
                let idx = blocks.len();
                group.push(idx);
                blocks.push(RootBlock {
                    loc: BlockLoc::TopLevelManagerServer {
                        doc_idx,
                        server_name: server_name.to_string(),
                    },
                    row_id: row_id.clone(),
                    server_name: Some(server_name.to_string()),
                    scan_idx,
                    effective: true,
                });
            }
            if let Some(id) = &row_id
                && let Some(prev_group) = last_manager_by_id.insert(id.clone(), group)
            {
                for prev in prev_group {
                    blocks[prev].effective = false;
                }
            }
        }
    }

    RootAnalysis {
        blocks,
        row_switches,
    }
}

fn match_next_scan(
    scans: &[ScannedBlock],
    indices: &[usize],
    cursor: &mut usize,
    server_name: Option<&str>,
) -> Option<usize> {
    let idx = *indices.get(*cursor)?;
    *cursor += 1;
    let scan = &scans[idx];
    match (server_name, scan.server_name.as_deref()) {
        (Some(expected), Some(actual)) if expected != actual => None,
        _ => Some(idx),
    }
}

fn non_empty_str(map: &Mapping, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn row_server_name_from_map(map: &Mapping) -> Option<&str> {
    map.get("config")?
        .as_mapping()?
        .get("serverName")?
        .as_str()
        .filter(|s| !s.is_empty())
}

fn manager_servers_map(map: &Mapping) -> Option<&Mapping> {
    map.get("config")?
        .as_mapping()?
        .get("servers")?
        .as_mapping()
}

fn list_from_raw(raw: &str) -> AppResult<Vec<McpEntry>> {
    let root = parse_patch_sequence(raw)?;
    let scans = scan_mcp_blocks(raw);
    let analysis = analyze_root(&root, &scans);
    let mut entries = Vec::new();
    for block in &analysis.blocks {
        if !block.effective {
            continue;
        }
        let scan = block.scan_idx.map(|i| &scans[i]);
        let entry = match &block.loc {
            BlockLoc::InsertRow {
                doc_idx,
                item_idx,
                kind,
            } => root[*doc_idx]
                .as_mapping()
                .and_then(|m| m.get("insert"))
                .and_then(Value::as_sequence)
                .and_then(|seq| seq.get(*item_idx))
                .and_then(|plugin| row_value_to_entry(plugin, *kind, scan)),
            BlockLoc::TopLevelRow { doc_idx, kind } => {
                row_value_to_entry(&root[*doc_idx], *kind, scan)
            }
            BlockLoc::InsertManagerServer {
                doc_idx,
                item_idx,
                server_name,
            } => root[*doc_idx]
                .as_mapping()
                .and_then(|m| m.get("insert"))
                .and_then(Value::as_sequence)
                .and_then(|seq| seq.get(*item_idx))
                .and_then(Value::as_mapping)
                .and_then(manager_servers_map)
                .and_then(|servers| servers.get(server_name.as_str()))
                .and_then(Value::as_mapping)
                .and_then(|cfg| config_mapping_to_entry(server_name, cfg, true, scan)),
            BlockLoc::TopLevelManagerServer {
                doc_idx,
                server_name,
            } => root[*doc_idx]
                .as_mapping()
                .and_then(manager_servers_map)
                .and_then(|servers| servers.get(server_name.as_str()))
                .and_then(Value::as_mapping)
                .and_then(|cfg| config_mapping_to_entry(server_name, cfg, true, scan)),
        };
        if let Some(entry) = entry {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// A plugin that cannot be mapped (non-string env/args, unpreservable `!!js`)
/// is skipped. That must not fail the rest of the document.
fn row_value_to_entry(
    plugin: &Value,
    kind: RowKind,
    scan: Option<&ScannedBlock>,
) -> Option<McpEntry> {
    let map = plugin.as_mapping()?;
    let config = map.get("config").and_then(Value::as_mapping)?;
    let server_name = config.get("serverName").and_then(Value::as_str)?;
    if server_name.is_empty() {
        return None;
    }
    config_mapping_to_entry(server_name, config, kind == RowKind::ManagerServer, scan)
}

fn config_mapping_to_entry(
    server_name: &str,
    config: &Mapping,
    normalize_manager_defaults: bool,
    scan: Option<&ScannedBlock>,
) -> Option<McpEntry> {
    if scan.is_some_and(|item| item.unpreservable) {
        return None;
    }
    let mut command = optional_string(config, "command")?;
    let mut url = optional_string(config, "url")?;
    let mut args = match config.get("args") {
        None | Some(Value::Null) => None,
        Some(value) => Some(string_sequence(value)?),
    };
    let headers = read_headers(config)?;
    let (env, js_env) = read_env(config, scan)?;
    let transport = infer_transport(
        config,
        command.as_deref().filter(|s| !s.is_empty()),
        url.as_deref().filter(|s| !s.is_empty()),
    );

    if normalize_manager_defaults {
        match transport {
            Transport::Http => {
                if command.as_deref() == Some("") {
                    command = None;
                }
                if args.as_ref().is_some_and(Vec::is_empty) {
                    args = None;
                }
            }
            Transport::Stdio => {
                if url.as_deref() == Some("") {
                    url = None;
                }
            }
            Transport::Sse | Transport::Other => {}
        }
    }

    let mut extras = serde_json::Map::new();
    for (key, value) in config {
        let Some(key) = key.as_str() else {
            continue;
        };
        if KNOWN_CONFIG_KEYS.contains(&key) {
            continue;
        }
        if normalize_manager_defaults && key == "cwd" && value.as_str() == Some("") {
            continue;
        }
        extras.insert(key.to_string(), serde_json::to_value(value).ok()?);
    }
    if !js_env.is_empty() {
        extras.insert(JS_ENV_EXTRA.into(), serde_json::Value::Object(js_env));
    }

    Some(McpEntry {
        name: server_name.to_string(),
        transport,
        command,
        args,
        url,
        headers: if headers.is_empty() {
            None
        } else {
            Some(headers)
        },
        env: if env.is_empty() { None } else { Some(env) },
        extras,
    })
}

fn optional_string(config: &Mapping, key: &str) -> Option<Option<String>> {
    match config.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_str().map(|text| Some(text.to_string())),
    }
}

fn string_sequence(value: &Value) -> Option<Vec<String>> {
    let seq = value.as_sequence()?;
    let mut out = Vec::with_capacity(seq.len());
    for item in seq {
        out.push(item.as_str()?.to_string());
    }
    Some(out)
}

fn read_headers(config: &Mapping) -> Option<BTreeMap<String, String>> {
    let mut headers = BTreeMap::new();
    let Some(headers_value) = config.get("headers") else {
        return Some(headers);
    };
    if headers_value.is_null() {
        return Some(headers);
    }
    let headers_map = headers_value.as_mapping()?;
    for (key, value) in headers_map {
        let key = key.as_str()?;
        let text = value.as_str()?;
        headers.insert(key.to_string(), text.to_string());
    }
    Some(headers)
}

fn read_env(
    config: &Mapping,
    scan: Option<&ScannedBlock>,
) -> Option<(
    BTreeMap<String, String>,
    serde_json::Map<String, serde_json::Value>,
)> {
    let mut env = BTreeMap::new();
    let mut js_env = serde_json::Map::new();
    let Some(env_value) = config.get("env") else {
        return Some((env, js_env));
    };
    if env_value.is_null() {
        return Some((env, js_env));
    }
    let env_map = env_value.as_mapping()?;
    for (key, value) in env_map {
        let key = key.as_str()?;
        if let Some(raw_src) = scan.and_then(|item| item.inline_raw.get(key)) {
            js_env.insert(
                key.to_string(),
                serde_json::Value::String(logical_js_source(raw_src)),
            );
            continue;
        }
        let text = value.as_str()?;
        env.insert(key.to_string(), text.to_string());
    }
    Some((env, js_env))
}

fn infer_transport(config: &Mapping, command: Option<&str>, url: Option<&str>) -> Transport {
    if let Some(value) = config.get("transport") {
        let Some(kind) = value.as_str() else {
            return Transport::Other;
        };
        return match kind.to_ascii_lowercase().as_str() {
            "stdio" => Transport::Stdio,
            "sse" => Transport::Sse,
            "http" | "streamable-http" => Transport::Http,
            _ => Transport::Other,
        };
    }
    if command.is_some() {
        Transport::Stdio
    } else if url.is_some() {
        Transport::Http
    } else {
        Transport::Other
    }
}

fn json_to_yaml(value: &serde_json::Value) -> AppResult<Value> {
    Ok(serde_yaml_ng::to_value(value)?)
}

fn check_anonymous_unpreservable(scans: &[ScannedBlock]) -> AppResult<()> {
    if scans
        .iter()
        .any(|s| s.unpreservable && s.server_name.is_none())
    {
        return Err(AppError::Message(
            "unsafe mapping: !!js plugin without a valid serverName cannot be preserved safely"
                .into(),
        ));
    }
    Ok(())
}

fn upsert_with_plan(
    root: &mut Vec<Value>,
    scans: &[ScannedBlock],
    entry: &McpEntry,
    default_kind: RowKind,
) -> AppResult<Vec<PlanItem>> {
    check_anonymous_unpreservable(scans)?;
    let analysis = analyze_root(root, scans);

    // Find effective target block matching `entry.name`.
    let target_idx = analysis
        .blocks
        .iter()
        .position(|b| b.effective && b.server_name.as_deref() == Some(entry.name.as_str()));

    if let Some(idx) = target_idx
        && let Some(scan_idx) = analysis.blocks[idx].scan_idx
        && scans[scan_idx].unpreservable
    {
        return Err(AppError::Message(format!(
            "unsafe mapping: !!js on `{}` cannot be preserved safely",
            entry.name
        )));
    }
    // Also refuse if any unpreservable scanned block holds the same name and wasn't superseded.
    if target_idx.is_none()
        && scans
            .iter()
            .any(|s| s.unpreservable && s.server_name.as_deref() == Some(entry.name.as_str()))
    {
        return Err(AppError::Message(format!(
            "unsafe mapping: !!js on `{}` cannot be preserved safely",
            entry.name
        )));
    }

    let mut plan = Vec::new();
    let mut next_occ: BTreeMap<(ScannedKind, String), usize> = BTreeMap::new();

    for (block_idx, block) in analysis.blocks.iter().enumerate() {
        let Some(name) = block.server_name.clone() else {
            continue;
        };
        let kind = block.loc.scanned_kind();
        let occ_key = (kind, name.clone());
        let occurrence = next_occ.get(&occ_key).copied().unwrap_or(0);
        next_occ.insert(occ_key, occurrence + 1);

        if Some(block_idx) == target_idx {
            let tags = entry_js_texts(entry)?;
            if !tags.is_empty() {
                plan.push(PlanItem {
                    kind,
                    server_name: name,
                    occurrence,
                    action: PlanAction::Retag(tags),
                });
            }
            continue;
        }
        if let Some(scan_idx) = block.scan_idx {
            push_scan_preservation(&mut plan, kind, name, occurrence, &scans[scan_idx]);
        }
    }

    if let Some(idx) = target_idx {
        apply_entry_at_loc(root, &analysis.blocks[idx].loc, entry)?;
    } else {
        let plugin = new_row_plugin(default_kind, entry)?;
        first_insert_mut(root)?.push(Value::Mapping(plugin));
        let occ_key = (ScannedKind::Row, entry.name.clone());
        let occurrence = next_occ.get(&occ_key).copied().unwrap_or(0);
        let tags = entry_js_texts(entry)?;
        if !tags.is_empty() {
            plan.push(PlanItem {
                kind: ScannedKind::Row,
                server_name: entry.name.clone(),
                occurrence,
                action: PlanAction::Retag(tags),
            });
        }
    }

    Ok(plan)
}

fn remove_with_plan(
    root: &mut Vec<Value>,
    scans: &[ScannedBlock],
    name: &str,
) -> AppResult<Vec<PlanItem>> {
    check_anonymous_unpreservable(scans)?;
    let analysis = analyze_root(root, scans);

    let mut removed_row_ids: BTreeSet<String> = BTreeSet::new();
    let mut removed_blocks: BTreeSet<usize> = BTreeSet::new();
    for (idx, block) in analysis.blocks.iter().enumerate() {
        if block.server_name.as_deref() == Some(name) {
            removed_blocks.insert(idx);
            if matches!(
                block.loc,
                BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. }
            ) && let Some(id) = &block.row_id
            {
                removed_row_ids.insert(id.clone());
            }
        }
    }
    // Any row block sharing a removed row_id (e.g. an earlier insert superseded by an override)
    // must also be removed so the stale insert does not resurrect the server.
    for (idx, block) in analysis.blocks.iter().enumerate() {
        if matches!(
            block.loc,
            BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. }
        ) && block
            .row_id
            .as_deref()
            .is_some_and(|id| removed_row_ids.contains(id))
        {
            removed_blocks.insert(idx);
        }
    }

    let mut plan = Vec::new();
    let mut next_occ: BTreeMap<(ScannedKind, String), usize> = BTreeMap::new();
    for (idx, block) in analysis.blocks.iter().enumerate() {
        if removed_blocks.contains(&idx) {
            continue;
        }
        let Some(server_name) = block.server_name.clone() else {
            continue;
        };
        let kind = block.loc.scanned_kind();
        let occ_key = (kind, server_name.clone());
        let occurrence = next_occ.get(&occ_key).copied().unwrap_or(0);
        next_occ.insert(occ_key, occurrence + 1);
        if let Some(scan_idx) = block.scan_idx {
            push_scan_preservation(&mut plan, kind, server_name, occurrence, &scans[scan_idx]);
        }
    }

    apply_removals(root, &analysis, &removed_blocks, &removed_row_ids);
    Ok(plan)
}

fn replace_all_with_plan(
    root: &mut Vec<Value>,
    scans: &[ScannedBlock],
    entries: &[McpEntry],
    default_kind: RowKind,
) -> AppResult<Vec<PlanItem>> {
    check_anonymous_unpreservable(scans)?;
    let analysis = analyze_root(root, scans);

    let mut unpreservable_names: BTreeSet<String> = BTreeSet::new();
    let mut unpreservable_row_ids: BTreeSet<String> = BTreeSet::new();
    for block in &analysis.blocks {
        if block.scan_idx.is_some_and(|i| scans[i].unpreservable) {
            if let Some(name) = &block.server_name {
                unpreservable_names.insert(name.clone());
            }
            if matches!(
                block.loc,
                BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. }
            ) && let Some(id) = &block.row_id
            {
                unpreservable_row_ids.insert(id.clone());
            }
        }
    }
    for entry in entries {
        if unpreservable_names.contains(&entry.name) {
            return Err(AppError::Message(format!(
                "unsafe mapping: !!js on `{}` cannot be preserved safely",
                entry.name
            )));
        }
    }

    let incoming: BTreeMap<&str, &McpEntry> =
        entries.iter().map(|e| (e.name.as_str(), e)).collect();
    let mut handled: BTreeSet<String> = BTreeSet::new();
    let mut updated_blocks: BTreeMap<usize, &McpEntry> = BTreeMap::new();
    let mut keep_row_ids: BTreeSet<String> = unpreservable_row_ids;
    let mut removed_blocks: BTreeSet<usize> = BTreeSet::new();
    let mut removed_row_ids: BTreeSet<String> = BTreeSet::new();

    // First pass: decide which effective blocks are kept/updated vs removed.
    for (idx, block) in analysis.blocks.iter().enumerate() {
        let is_unpreservable = block.scan_idx.is_some_and(|i| scans[i].unpreservable);
        if is_unpreservable {
            continue;
        }
        if !block.effective {
            continue;
        }
        if let Some(name) = block.server_name.as_deref()
            && let Some(entry) = incoming.get(name)
            && !handled.contains(name)
        {
            handled.insert(name.to_string());
            updated_blocks.insert(idx, *entry);
            if matches!(
                block.loc,
                BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. }
            ) && let Some(id) = &block.row_id
            {
                keep_row_ids.insert(id.clone());
            }
        } else {
            removed_blocks.insert(idx);
            if matches!(
                block.loc,
                BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. }
            ) && let Some(id) = &block.row_id
                && !keep_row_ids.contains(id)
            {
                removed_row_ids.insert(id.clone());
            }
        }
    }
    // Also mark superseded blocks belonging to removed rows or superseded manager overrides
    // so removed servers cannot resurface from an earlier patch item.
    for (idx, block) in analysis.blocks.iter().enumerate() {
        if block.scan_idx.is_some_and(|i| scans[i].unpreservable) || block.effective {
            continue;
        }
        match &block.loc {
            BlockLoc::InsertRow { .. } | BlockLoc::TopLevelRow { .. } => {
                if block
                    .row_id
                    .as_deref()
                    .is_some_and(|id| removed_row_ids.contains(id))
                {
                    removed_blocks.insert(idx);
                }
            }
            BlockLoc::InsertManagerServer { .. } | BlockLoc::TopLevelManagerServer { .. } => {
                removed_blocks.insert(idx);
            }
        }
    }

    // Apply in-place updates BEFORE structural removals so doc_idx/item_idx stay valid.
    for (&idx, entry) in &updated_blocks {
        apply_entry_at_loc(root, &analysis.blocks[idx].loc, entry)?;
    }

    let mut plan = Vec::new();
    let mut next_occ: BTreeMap<(ScannedKind, String), usize> = BTreeMap::new();
    for (idx, block) in analysis.blocks.iter().enumerate() {
        if removed_blocks.contains(&idx) {
            continue;
        }
        let Some(server_name) = block.server_name.clone() else {
            continue;
        };
        let kind = block.loc.scanned_kind();
        let occ_key = (kind, server_name.clone());
        let occurrence = next_occ.get(&occ_key).copied().unwrap_or(0);
        next_occ.insert(occ_key, occurrence + 1);
        if let Some(entry) = updated_blocks.get(&idx) {
            let tags = entry_js_texts(entry)?;
            if !tags.is_empty() {
                plan.push(PlanItem {
                    kind,
                    server_name,
                    occurrence,
                    action: PlanAction::Retag(tags),
                });
            }
        } else if let Some(scan_idx) = block.scan_idx {
            push_scan_preservation(&mut plan, kind, server_name, occurrence, &scans[scan_idx]);
        }
    }

    apply_removals(root, &analysis, &removed_blocks, &removed_row_ids);

    // Append brand-new entries in caller order using the profile's default format.
    for entry in entries {
        if handled.contains(&entry.name) {
            continue;
        }
        let plugin = new_row_plugin(default_kind, entry)?;
        first_insert_mut(root)?.push(Value::Mapping(plugin));
        let occ_key = (ScannedKind::Row, entry.name.clone());
        let occurrence = next_occ.get(&occ_key).copied().unwrap_or(0);
        next_occ.insert(occ_key, occurrence + 1);
        let tags = entry_js_texts(entry)?;
        if !tags.is_empty() {
            plan.push(PlanItem {
                kind: ScannedKind::Row,
                server_name: entry.name.clone(),
                occurrence,
                action: PlanAction::Retag(tags),
            });
        }
    }

    Ok(plan)
}

fn push_scan_preservation(
    plan: &mut Vec<PlanItem>,
    kind: ScannedKind,
    server_name: String,
    occurrence: usize,
    scan: &ScannedBlock,
) {
    if scan.unpreservable {
        plan.push(PlanItem {
            kind,
            server_name,
            occurrence,
            action: PlanAction::Preserve(scan.raw.clone()),
        });
    } else if !scan.inline_raw.is_empty() {
        let tags = scan
            .inline_raw
            .iter()
            .map(|(k, v)| (k.clone(), JsText::Exact(v.clone())))
            .collect();
        plan.push(PlanItem {
            kind,
            server_name,
            occurrence,
            action: PlanAction::Retag(tags),
        });
    }
}

fn apply_entry_at_loc(root: &mut [Value], loc: &BlockLoc, entry: &McpEntry) -> AppResult<()> {
    match loc {
        BlockLoc::InsertRow {
            doc_idx,
            item_idx,
            kind,
        } => {
            let plugin = root
                .get_mut(*doc_idx)
                .and_then(Value::as_mapping_mut)
                .and_then(|map| map.get_mut("insert"))
                .and_then(Value::as_sequence_mut)
                .and_then(|seq| seq.get_mut(*item_idx))
                .and_then(Value::as_mapping_mut)
                .ok_or_else(|| {
                    AppError::Message("unsafe mapping: mcp plugin is not a mapping".into())
                })?;
            apply_row_entry(plugin, *kind, entry, true)
        }
        BlockLoc::TopLevelRow { doc_idx, kind } => {
            let plugin = root
                .get_mut(*doc_idx)
                .and_then(Value::as_mapping_mut)
                .ok_or_else(|| {
                    AppError::Message("unsafe mapping: mcp plugin is not a mapping".into())
                })?;
            apply_row_entry(plugin, *kind, entry, false)
        }
        BlockLoc::InsertManagerServer {
            doc_idx,
            item_idx,
            server_name,
        } => {
            let server_map = root
                .get_mut(*doc_idx)
                .and_then(Value::as_mapping_mut)
                .and_then(|map| map.get_mut("insert"))
                .and_then(Value::as_sequence_mut)
                .and_then(|seq| seq.get_mut(*item_idx))
                .and_then(Value::as_mapping_mut)
                .and_then(|map| map.get_mut("config"))
                .and_then(Value::as_mapping_mut)
                .and_then(|cfg| cfg.get_mut("servers"))
                .and_then(Value::as_mapping_mut)
                .and_then(|servers| servers.get_mut(server_name.as_str()))
                .and_then(Value::as_mapping_mut)
                .ok_or_else(|| {
                    AppError::Message(
                        "unsafe mapping: mcp-manager server entry is not a mapping".into(),
                    )
                })?;
            apply_server_config_fields(server_map, entry, false, false)
        }
        BlockLoc::TopLevelManagerServer {
            doc_idx,
            server_name,
        } => {
            let server_map = root
                .get_mut(*doc_idx)
                .and_then(Value::as_mapping_mut)
                .and_then(|map| map.get_mut("config"))
                .and_then(Value::as_mapping_mut)
                .and_then(|cfg| cfg.get_mut("servers"))
                .and_then(Value::as_mapping_mut)
                .and_then(|servers| servers.get_mut(server_name.as_str()))
                .and_then(Value::as_mapping_mut)
                .ok_or_else(|| {
                    AppError::Message(
                        "unsafe mapping: mcp-manager server entry is not a mapping".into(),
                    )
                })?;
            apply_server_config_fields(server_map, entry, false, false)
        }
    }
}

fn apply_removals(
    root: &mut Vec<Value>,
    analysis: &RootAnalysis,
    removed_blocks: &BTreeSet<usize>,
    removed_row_ids: &BTreeSet<String>,
) {
    let mut remove_insert_items: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut remove_top_docs: BTreeSet<usize> = BTreeSet::new();
    let mut remove_insert_mgr_keys: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
    let mut remove_top_mgr_keys: BTreeMap<usize, Vec<String>> = BTreeMap::new();

    for &idx in removed_blocks {
        match &analysis.blocks[idx].loc {
            BlockLoc::InsertRow {
                doc_idx, item_idx, ..
            } => {
                remove_insert_items
                    .entry(*doc_idx)
                    .or_default()
                    .insert(*item_idx);
            }
            BlockLoc::TopLevelRow { doc_idx, .. } => {
                remove_top_docs.insert(*doc_idx);
            }
            BlockLoc::InsertManagerServer {
                doc_idx,
                item_idx,
                server_name,
            } => {
                remove_insert_mgr_keys
                    .entry((*doc_idx, *item_idx))
                    .or_default()
                    .push(server_name.clone());
            }
            BlockLoc::TopLevelManagerServer {
                doc_idx,
                server_name,
            } => {
                remove_top_mgr_keys
                    .entry(*doc_idx)
                    .or_default()
                    .push(server_name.clone());
            }
        }
    }
    for sw in &analysis.row_switches {
        if removed_row_ids.contains(&sw.row_id) {
            remove_top_docs.insert(sw.doc_idx);
        }
    }

    for ((doc_idx, item_idx), keys) in remove_insert_mgr_keys {
        if let Some(servers) = root
            .get_mut(doc_idx)
            .and_then(Value::as_mapping_mut)
            .and_then(|m| m.get_mut("insert"))
            .and_then(Value::as_sequence_mut)
            .and_then(|seq| seq.get_mut(item_idx))
            .and_then(Value::as_mapping_mut)
            .and_then(|m| m.get_mut("config"))
            .and_then(Value::as_mapping_mut)
            .and_then(|c| c.get_mut("servers"))
            .and_then(Value::as_mapping_mut)
        {
            for key in keys {
                servers.shift_remove(key.as_str());
            }
        }
    }

    for (doc_idx, keys) in remove_top_mgr_keys {
        if let Some(map) = root.get_mut(doc_idx).and_then(Value::as_mapping_mut) {
            let mut drop_empty_override = false;
            if let Some(cfg) = map.get_mut("config").and_then(Value::as_mapping_mut)
                && let Some(servers) = cfg.get_mut("servers").and_then(Value::as_mapping_mut)
            {
                for key in keys {
                    servers.shift_remove(key.as_str());
                }
                if servers.is_empty() && cfg.len() == 1 {
                    let only_standard_keys = map.keys().all(|k| {
                        k.as_str()
                            .is_some_and(|s| matches!(s, "id" | "name" | "config"))
                    });
                    if only_standard_keys {
                        drop_empty_override = true;
                    }
                }
            }
            if drop_empty_override {
                remove_top_docs.insert(doc_idx);
            }
        }
    }

    for (doc_idx, indices) in remove_insert_items {
        if let Some(seq) = root
            .get_mut(doc_idx)
            .and_then(Value::as_mapping_mut)
            .and_then(|m| m.get_mut("insert"))
            .and_then(Value::as_sequence_mut)
        {
            let mut idx = 0usize;
            seq.retain(|_| {
                let keep = !indices.contains(&idx);
                idx += 1;
                keep
            });
        }
    }

    if !remove_top_docs.is_empty() {
        let mut idx = 0usize;
        root.retain(|_| {
            let keep = !remove_top_docs.contains(&idx);
            idx += 1;
            keep
        });
    }
}

fn first_insert_mut(root: &mut Vec<Value>) -> AppResult<&mut Vec<Value>> {
    if let Some(idx) = root.iter().position(|item| {
        item.as_mapping()
            .and_then(|map| map.get("insert"))
            .and_then(Value::as_sequence)
            .is_some()
    }) {
        return insert_seq_mut(&mut root[idx]);
    }
    let mut map = Mapping::new();
    map.insert(Value::String("insert".into()), Value::Sequence(Vec::new()));
    root.push(Value::Mapping(map));
    let last = root.len() - 1;
    insert_seq_mut(&mut root[last])
}

fn insert_seq_mut(item: &mut Value) -> AppResult<&mut Vec<Value>> {
    item.as_mapping_mut()
        .and_then(|map| map.get_mut("insert"))
        .and_then(Value::as_sequence_mut)
        .ok_or_else(|| AppError::Message("unsafe mapping: insert must be a sequence".into()))
}

fn new_row_plugin(kind: RowKind, entry: &McpEntry) -> AppResult<Mapping> {
    let mut plugin = Mapping::new();
    apply_row_entry(&mut plugin, kind, entry, true)?;
    Ok(plugin)
}

fn apply_row_entry(
    plugin: &mut Mapping,
    kind: RowKind,
    entry: &McpEntry,
    ensure_id_and_name: bool,
) -> AppResult<()> {
    if ensure_id_and_name {
        if plugin
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            plugin.insert(
                Value::String("id".into()),
                Value::String(kind.default_id(&entry.name)),
            );
        }
        plugin.insert(
            Value::String("name".into()),
            Value::String(kind.package_name().into()),
        );
    }

    if kind == RowKind::ManagerServer
        && entry
            .extras
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
    {
        plugin.insert(Value::String("disabled".into()), Value::Bool(true));
    }

    if plugin.get("config").is_none() {
        plugin.insert(
            Value::String("config".into()),
            Value::Mapping(Mapping::new()),
        );
    }
    let config = plugin
        .get_mut("config")
        .and_then(Value::as_mapping_mut)
        .ok_or_else(|| {
            AppError::Message("unsafe mapping: mcp client config must be a mapping".into())
        })?;

    apply_server_config_fields(config, entry, true, kind == RowKind::ManagerServer)
}

fn apply_server_config_fields(
    config: &mut Mapping,
    entry: &McpEntry,
    include_server_name: bool,
    forbid_enabled_field: bool,
) -> AppResult<()> {
    if include_server_name {
        insert_string(config, "serverName", &entry.name);
    }
    insert_string(config, "transport", transport_token(&entry.transport));
    set_optional_string(config, "command", entry.command.as_deref());
    set_optional_string(config, "url", entry.url.as_deref());
    set_args(config, entry.args.as_deref());
    set_headers(config, entry.headers.as_ref());
    set_env(config, entry)?;
    write_extras(config, entry, forbid_enabled_field)?;
    Ok(())
}

fn transport_token(transport: &Transport) -> &'static str {
    match transport {
        Transport::Stdio => "stdio",
        Transport::Http => "streamable-http",
        Transport::Sse | Transport::Other => {
            unreachable!("unsupported transport is rejected before write")
        }
    }
}

fn insert_string(map: &mut Mapping, key: &str, value: &str) {
    map.insert(Value::String(key.into()), Value::String(value.into()));
}

fn set_optional_string(map: &mut Mapping, key: &str, value: Option<&str>) {
    match value {
        Some(value) => insert_string(map, key, value),
        None => {
            map.shift_remove(key);
        }
    }
}

fn set_args(map: &mut Mapping, args: Option<&[String]>) {
    match args {
        Some(args) => {
            let seq = args.iter().cloned().map(Value::String).collect();
            map.insert(Value::String("args".into()), Value::Sequence(seq));
        }
        None => {
            map.shift_remove("args");
        }
    }
}

fn set_headers(map: &mut Mapping, headers: Option<&BTreeMap<String, String>>) {
    let mut header_map = Mapping::new();
    if let Some(headers) = headers {
        for (key, value) in headers {
            insert_string(&mut header_map, key, value);
        }
    }
    if header_map.is_empty() {
        map.shift_remove("headers");
    } else {
        map.insert(Value::String("headers".into()), Value::Mapping(header_map));
    }
}

fn set_env(map: &mut Mapping, entry: &McpEntry) -> AppResult<()> {
    let mut env_map = Mapping::new();
    if let Some(env) = &entry.env {
        for (key, value) in env {
            insert_string(&mut env_map, key, value);
        }
    }
    if let Some(js_env) = entry
        .extras
        .get(JS_ENV_EXTRA)
        .and_then(serde_json::Value::as_object)
    {
        for (key, value) in js_env {
            let Some(text) = value.as_str() else {
                return Err(AppError::Message(format!(
                    "unsafe mapping: jsEnv.{key} must be a string"
                )));
            };
            insert_string(&mut env_map, key, text);
        }
    }
    if env_map.is_empty() {
        map.shift_remove("env");
    } else {
        map.insert(Value::String("env".into()), Value::Mapping(env_map));
    }
    Ok(())
}

fn write_extras(
    config: &mut Mapping,
    entry: &McpEntry,
    forbid_enabled_field: bool,
) -> AppResult<()> {
    let stale: Vec<String> = config
        .keys()
        .filter_map(Value::as_str)
        .filter(|key| {
            !KNOWN_CONFIG_KEYS.contains(key)
                && *key != JS_ENV_EXTRA
                && (!entry.extras.contains_key(*key) || (forbid_enabled_field && *key == "enabled"))
        })
        .map(ToOwned::to_owned)
        .collect();
    for key in stale {
        config.shift_remove(key);
    }
    for (key, value) in &entry.extras {
        if key == JS_ENV_EXTRA
            || KNOWN_CONFIG_KEYS.contains(&key.as_str())
            || (forbid_enabled_field && key == "enabled")
        {
            continue;
        }
        config.insert(Value::String(key.clone()), json_to_yaml(value)?);
    }
    Ok(())
}

/// One MCP row or `mcp-manager` server block's `!!js` scan result.
/// `serde_yaml_ng` drops `!!js`, so tags are recovered from the source lines
/// scoped to this block only.
struct ScannedBlock {
    kind: ScannedKind,
    server_name: Option<String>,
    raw: String,
    span: Range<usize>,
    unpreservable: bool,
    /// Single-line `key: !!js <scalar>` remainder, scoped to this block's env.
    inline_raw: BTreeMap<String, String>,
    env_lines: BTreeMap<String, Range<usize>>,
}

struct OpenServer {
    name: String,
    start: usize,
    env_key_indent: Option<usize>,
    env_child_indent: Option<usize>,
    unpreservable: bool,
    inline_raw: BTreeMap<String, String>,
    env_lines: BTreeMap<String, Range<usize>>,
}

impl OpenServer {
    fn new(name: String, start: usize, value: &str) -> Self {
        Self {
            name,
            start,
            env_key_indent: None,
            env_child_indent: None,
            unpreservable: value_has_js_tag(value),
            inline_raw: BTreeMap::new(),
            env_lines: BTreeMap::new(),
        }
    }

    fn observe(
        &mut self,
        key: Option<&str>,
        value: &str,
        nested: bool,
        key_indent: usize,
        line_range: Range<usize>,
    ) {
        if self.env_key_indent.is_some_and(|ind| key_indent <= ind) {
            self.env_key_indent = None;
            self.env_child_indent = None;
        }
        if let Some(env_indent) = self.env_key_indent
            && key_indent > env_indent
        {
            if let Some(k) = key {
                self.observe_env_key(k, value, key_indent, line_range);
            } else if value_has_js_tag(value) {
                self.unpreservable = true;
            }
            return;
        }
        if key == Some("env") {
            if mapping_value_unpreservable(value) {
                self.unpreservable = true;
            }
            if nested {
                self.env_key_indent = Some(key_indent);
                self.env_child_indent = None;
            }
            return;
        }
        if value_has_js_tag(value) {
            self.unpreservable = true;
        }
    }

    fn observe_env_key(
        &mut self,
        key: &str,
        value: &str,
        key_indent: usize,
        line_range: Range<usize>,
    ) {
        if let Some(child) = self.env_child_indent {
            if key_indent != child {
                if value_has_js_tag(value) {
                    self.unpreservable = true;
                }
                return;
            }
        } else {
            self.env_child_indent = Some(key_indent);
        }
        self.env_lines.insert(key.to_string(), line_range);
        match classify_js(value) {
            Some(JsClass::Inline(raw)) => {
                self.inline_raw.insert(key.to_string(), raw);
            }
            Some(JsClass::Unpreservable) => self.unpreservable = true,
            None => {
                if value_has_js_tag(value) {
                    self.unpreservable = true;
                }
            }
        }
    }

    fn finish(self, end: usize, raw: &str) -> ScannedBlock {
        let span = self.start..end;
        ScannedBlock {
            kind: ScannedKind::ManagerServer,
            server_name: Some(self.name),
            raw: raw[span.clone()].to_string(),
            span,
            unpreservable: self.unpreservable,
            inline_raw: self.inline_raw,
            env_lines: self.env_lines,
        }
    }
}

struct OpenItem {
    dash_indent: usize,
    start: usize,
    is_insert_child: bool,
    content_indent: Option<usize>,
    insert_key_indent: Option<usize>,
    item_id: Option<String>,
    item_name: Option<String>,
    has_config: bool,
    in_config: bool,
    config_indent: Option<usize>,
    config_child_indent: Option<usize>,
    server_name: Option<String>,
    env_key_indent: Option<usize>,
    env_child_indent: Option<usize>,
    servers_key_indent: Option<usize>,
    servers_child_indent: Option<usize>,
    servers_unpreservable: bool,
    active_server: Option<OpenServer>,
    manager_servers: Vec<ScannedBlock>,
    unpreservable: bool,
    inline_raw: BTreeMap<String, String>,
    env_lines: BTreeMap<String, Range<usize>>,
}

struct ParsedLine {
    anchor: usize,
    key_indent: usize,
    seq: bool,
    key: Option<String>,
    value: String,
    nested: bool,
    line_range: Range<usize>,
}

enum JsClass {
    Inline(String),
    Unpreservable,
}

enum JsText {
    /// Scalar text copied from the original `!!js` line.
    Exact(String),
    /// Expression taken from `extras.jsEnv` for the plugin being written.
    Logical(String),
}

enum PlanAction {
    /// Multi-line, flow, or non-env `!!js` cannot be reserialized safely; keep the
    /// original block verbatim.
    Preserve(String),
    Retag(BTreeMap<String, JsText>),
}

struct PlanItem {
    kind: ScannedKind,
    server_name: String,
    occurrence: usize,
    action: PlanAction,
}

fn scan_mcp_blocks(raw: &str) -> Vec<ScannedBlock> {
    let mut blocks = Vec::new();
    let mut stack: Vec<OpenItem> = Vec::new();
    let mut known_row_ids: BTreeSet<String> = BTreeSet::new();
    let mut known_manager_ids: BTreeSet<String> = BTreeSet::new();
    let mut offset = 0usize;
    for piece in raw.split_inclusive('\n') {
        let line_start = offset;
        offset += piece.len();
        let content = piece.trim_end_matches(['\n', '\r']);
        let Some(parsed) = parse_yaml_line(content, line_start) else {
            continue;
        };
        while stack
            .last()
            .is_some_and(|item| item.dash_indent >= parsed.anchor)
        {
            let item = stack.pop().expect("open yaml item");
            finish_item(
                item,
                line_start,
                raw,
                &mut known_row_ids,
                &mut known_manager_ids,
                &mut blocks,
            );
        }
        let push_item = if parsed.seq {
            if stack.is_empty() {
                Some(false)
            } else if stack.len() == 1
                && stack[0]
                    .insert_key_indent
                    .is_some_and(|ind| parsed.anchor >= ind)
            {
                Some(true)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(is_insert_child) = push_item {
            stack.push(OpenItem::new(parsed.anchor, line_start, is_insert_child));
        }
        if let Some(item) = stack.last_mut() {
            item.observe(&parsed, line_start, raw);
        }
    }
    while let Some(item) = stack.pop() {
        finish_item(
            item,
            raw.len(),
            raw,
            &mut known_row_ids,
            &mut known_manager_ids,
            &mut blocks,
        );
    }
    blocks
}

impl OpenItem {
    fn new(dash_indent: usize, start: usize, is_insert_child: bool) -> Self {
        Self {
            dash_indent,
            start,
            is_insert_child,
            content_indent: None,
            insert_key_indent: None,
            item_id: None,
            item_name: None,
            has_config: false,
            in_config: false,
            config_indent: None,
            config_child_indent: None,
            server_name: None,
            env_key_indent: None,
            env_child_indent: None,
            servers_key_indent: None,
            servers_child_indent: None,
            servers_unpreservable: false,
            active_server: None,
            manager_servers: Vec::new(),
            unpreservable: false,
            inline_raw: BTreeMap::new(),
            env_lines: BTreeMap::new(),
        }
    }

    fn flush_active_server(&mut self, end: usize, raw: &str) {
        if let Some(srv) = self.active_server.take() {
            self.manager_servers.push(srv.finish(end, raw));
        }
    }

    fn observe(&mut self, parsed: &ParsedLine, line_start: usize, raw: &str) {
        let key_indent = parsed.key_indent;
        let key = parsed.key.as_deref();
        let value = parsed.value.as_str();
        let nested = parsed.nested;

        if self
            .insert_key_indent
            .is_some_and(|ind| !parsed.seq && key_indent <= ind)
        {
            self.insert_key_indent = None;
        }

        if self.servers_key_indent.is_some_and(|ind| key_indent <= ind) {
            self.flush_active_server(line_start, raw);
            self.servers_key_indent = None;
            self.servers_child_indent = None;
        }
        if let Some(servers_indent) = self.servers_key_indent
            && key_indent > servers_indent
        {
            if let Some(child_indent) = self.servers_child_indent {
                if key_indent == child_indent
                    && let Some(server_name) = key
                {
                    self.flush_active_server(line_start, raw);
                    self.active_server =
                        Some(OpenServer::new(server_name.to_string(), line_start, value));
                    return;
                }
            } else if let Some(server_name) = key {
                self.servers_child_indent = Some(key_indent);
                self.active_server =
                    Some(OpenServer::new(server_name.to_string(), line_start, value));
                return;
            }
            if let Some(srv) = &mut self.active_server {
                srv.observe(key, value, nested, key_indent, parsed.line_range.clone());
            } else if value_has_js_tag(value) {
                self.servers_unpreservable = true;
            }
            return;
        }

        if self.env_key_indent.is_some_and(|ind| key_indent <= ind) {
            self.env_key_indent = None;
            self.env_child_indent = None;
        }
        if let Some(env_indent) = self.env_key_indent
            && key_indent > env_indent
        {
            if let Some(k) = key {
                self.observe_env_key(k, value, key_indent, parsed.line_range.clone());
            } else if value_has_js_tag(value) {
                self.unpreservable = true;
            }
            return;
        }

        if self.content_indent.is_none() && key.is_some() {
            self.content_indent = Some(key_indent);
        }
        if self.config_indent.is_some_and(|ind| key_indent <= ind) && key != Some("config") {
            self.in_config = false;
            self.config_child_indent = None;
            self.env_key_indent = None;
            self.env_child_indent = None;
            self.servers_key_indent = None;
            self.servers_child_indent = None;
        }

        if self.content_indent == Some(key_indent) {
            match key {
                Some("insert") if nested && !self.is_insert_child => {
                    self.insert_key_indent = Some(key_indent);
                }
                Some("id") => {
                    let id = unquote_yaml_scalar(value);
                    if !id.is_empty() {
                        self.item_id = Some(id);
                    }
                }
                Some("name") => {
                    let name = unquote_yaml_scalar(value);
                    if !name.is_empty() {
                        self.item_name = Some(name);
                    }
                }
                Some("config") => {
                    self.has_config = true;
                    if nested {
                        self.in_config = true;
                        self.config_indent = Some(key_indent);
                        self.config_child_indent = None;
                    } else if value_has_js_tag(value) {
                        self.unpreservable = true;
                    }
                }
                _ => {
                    if value_has_js_tag(value) {
                        self.unpreservable = true;
                    }
                }
            }
            return;
        }

        if self.in_config {
            if self.config_child_indent.is_none() && key.is_some() {
                self.config_child_indent = Some(key_indent);
            }
            let at_config_child = self.config_child_indent == Some(key_indent);
            if at_config_child && key == Some("serverName") {
                if value_has_js_tag(value) {
                    self.unpreservable = true;
                } else {
                    let name = unquote_yaml_scalar(value);
                    if !name.is_empty() {
                        self.server_name = Some(name);
                    }
                }
                return;
            }
            if at_config_child && key == Some("env") {
                if mapping_value_unpreservable(value) {
                    self.unpreservable = true;
                }
                if nested {
                    self.env_key_indent = Some(key_indent);
                    self.env_child_indent = None;
                }
                return;
            }
            if at_config_child && key == Some("servers") {
                if mapping_value_unpreservable(value) {
                    self.servers_unpreservable = true;
                }
                if nested {
                    self.servers_key_indent = Some(key_indent);
                    self.servers_child_indent = None;
                }
                return;
            }
            if value_has_js_tag(value) {
                self.unpreservable = true;
            }
        }
    }

    fn observe_env_key(
        &mut self,
        key: &str,
        value: &str,
        key_indent: usize,
        line_range: Range<usize>,
    ) {
        if let Some(child) = self.env_child_indent {
            if key_indent != child {
                if value_has_js_tag(value) {
                    self.unpreservable = true;
                }
                return;
            }
        } else {
            self.env_child_indent = Some(key_indent);
        }
        self.env_lines.insert(key.to_string(), line_range);
        match classify_js(value) {
            Some(JsClass::Inline(raw)) => {
                self.inline_raw.insert(key.to_string(), raw);
            }
            Some(JsClass::Unpreservable) => self.unpreservable = true,
            None => {
                if value_has_js_tag(value) {
                    self.unpreservable = true;
                }
            }
        }
    }
}

fn finish_item(
    mut item: OpenItem,
    end: usize,
    raw: &str,
    known_row_ids: &mut BTreeSet<String>,
    known_manager_ids: &mut BTreeSet<String>,
    blocks: &mut Vec<ScannedBlock>,
) {
    if end < item.start {
        return;
    }
    item.flush_active_server(end, raw);

    let pkg = item.item_name.as_deref();
    let row_id = item.item_id.as_deref();

    let is_row = pkg.and_then(classify_row_package).is_some()
        || (!item.is_insert_child
            && pkg.is_none()
            && (row_id.is_some_and(|id| known_row_ids.contains(id))
                || (row_id.is_some() && item.server_name.is_some())));

    if is_row {
        if item.is_insert_child
            && let Some(id) = item.item_id.clone()
        {
            known_row_ids.insert(id);
        }
        if item.has_config {
            let span = item.start..end;
            blocks.push(ScannedBlock {
                kind: ScannedKind::Row,
                server_name: item.server_name,
                raw: raw[span.clone()].to_string(),
                span,
                unpreservable: item.unpreservable,
                inline_raw: item.inline_raw,
                env_lines: item.env_lines,
            });
        } else if item.unpreservable {
            let span = item.start..end;
            blocks.push(ScannedBlock {
                kind: ScannedKind::Row,
                server_name: None,
                raw: raw[span.clone()].to_string(),
                span,
                unpreservable: true,
                inline_raw: BTreeMap::new(),
                env_lines: BTreeMap::new(),
            });
        }
        return;
    }

    let is_manager = pkg.is_some_and(is_mcp_manager_package)
        || (!item.is_insert_child
            && pkg.is_none()
            && row_id
                .is_some_and(|id| is_default_manager_id(id) || known_manager_ids.contains(id)));

    if is_manager {
        if item.is_insert_child
            && let Some(id) = item.item_id.clone()
        {
            known_manager_ids.insert(id);
        }
        if item.servers_unpreservable {
            let span = item.start..end;
            blocks.push(ScannedBlock {
                kind: ScannedKind::ManagerServer,
                server_name: None,
                raw: raw[span.clone()].to_string(),
                span,
                unpreservable: true,
                inline_raw: BTreeMap::new(),
                env_lines: BTreeMap::new(),
            });
        } else {
            blocks.extend(item.manager_servers);
        }
    }
}

fn parse_yaml_line(content: &str, line_start: usize) -> Option<ParsedLine> {
    let trimmed = content.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
        return None;
    }
    let indent = content.len() - trimmed.len();
    let (seq, body) = if let Some(rest) = trimmed.strip_prefix("- ") {
        (true, rest.trim_start())
    } else if trimmed == "-" {
        (true, "")
    } else {
        (false, trimmed)
    };
    let key_indent = if body.is_empty() {
        indent
    } else {
        content.len() - body.len()
    };
    let line_range = line_start..line_start + content.len();
    let Some((raw_key, rest)) = split_mapping_key(body) else {
        return Some(ParsedLine {
            anchor: if seq { indent } else { key_indent },
            key_indent,
            seq,
            key: None,
            value: yaml_scalar_text(body.trim()).to_string(),
            nested: false,
            line_range,
        });
    };
    let value = yaml_scalar_text(rest.trim()).to_string();
    Some(ParsedLine {
        anchor: if seq { indent } else { key_indent },
        key_indent,
        seq,
        key: Some(unquote_yaml_scalar(raw_key.trim())),
        value: value.clone(),
        nested: value.is_empty(),
        line_range,
    })
}

fn split_mapping_key(body: &str) -> Option<(&str, &str)> {
    if body.starts_with(['"', '\'']) {
        let quote = body.as_bytes()[0];
        let bytes = body.as_bytes();
        let mut index = 1;
        while index < bytes.len() {
            if bytes[index] == quote {
                let key = &body[..=index];
                let after = body[index + 1..].trim_start().strip_prefix(':')?;
                return Some((key, after));
            }
            if quote == b'"' && bytes[index] == b'\\' {
                index += 2;
                continue;
            }
            index += 1;
        }
        return None;
    }
    let (key, rest) = body.split_once(':')?;
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return None;
    }
    Some((key, rest))
}

fn yaml_scalar_text(value: &str) -> &str {
    let value = value.trim();
    if value.starts_with(['"', '\'']) {
        return value;
    }
    match value.find(" #") {
        Some(index) => value[..index].trim(),
        None => value,
    }
}

fn classify_js(value: &str) -> Option<JsClass> {
    let rest = split_js_tag(yaml_scalar_text(value))?;
    if rest.is_empty() || rest.starts_with(['|', '>', '{', '[']) {
        return Some(JsClass::Unpreservable);
    }
    Some(JsClass::Inline(rest.to_string()))
}

fn split_js_tag(value: &str) -> Option<&str> {
    let rest = value.strip_prefix("!!js")?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        return Some(rest.trim());
    }
    None
}

fn value_has_js_tag(value: &str) -> bool {
    let value = yaml_scalar_text(value);
    if value.is_empty() || value.starts_with(['\'', '"']) {
        return false;
    }
    if split_js_tag(value).is_some() {
        return true;
    }
    (value.starts_with('{') || value.starts_with('[')) && contains_js_tag(value)
}

fn contains_js_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = b"!!js";
    let mut index = 0;
    while index + needle.len() <= bytes.len() {
        if &bytes[index..index + needle.len()] == needle {
            let after = index + needle.len();
            if after == bytes.len()
                || bytes[after].is_ascii_whitespace()
                || matches!(bytes[after], b'{' | b'[' | b',' | b'}' | b']')
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn mapping_value_unpreservable(value: &str) -> bool {
    let value = yaml_scalar_text(value);
    if value.is_empty() {
        return false;
    }
    if (value.starts_with('{') || value.starts_with('[')) && contains_js_tag(value) {
        return true;
    }
    matches!(classify_js(value), Some(JsClass::Unpreservable))
}

fn logical_js_source(raw_after_tag: &str) -> String {
    let text = raw_after_tag.trim();
    if (text.starts_with('\'') && text.ends_with('\''))
        || (text.starts_with('"') && text.ends_with('"'))
    {
        return unquote_yaml_scalar(text);
    }
    text.to_string()
}

fn entry_js_texts(entry: &McpEntry) -> AppResult<BTreeMap<String, JsText>> {
    let mut tags = BTreeMap::new();
    let Some(js_env) = entry.extras.get(JS_ENV_EXTRA) else {
        return Ok(tags);
    };
    let Some(obj) = js_env.as_object() else {
        return Err(AppError::Message(
            "unsafe mapping: jsEnv must be an object of strings".into(),
        ));
    };
    for (key, value) in obj {
        let Some(text) = value.as_str() else {
            return Err(AppError::Message(format!(
                "unsafe mapping: jsEnv.{key} must be a string"
            )));
        };
        tags.insert(key.clone(), JsText::Logical(text.to_string()));
    }
    Ok(tags)
}

fn apply_js_plan(serialized: &str, plan: &[PlanItem]) -> AppResult<String> {
    if plan.is_empty() {
        return Ok(serialized.to_string());
    }
    let output = scan_mcp_blocks(serialized);
    let mut seen: BTreeMap<(ScannedKind, String), usize> = BTreeMap::new();
    let mut matched = Vec::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for block in &output {
        let Some(name) = block.server_name.clone() else {
            continue;
        };
        let key = (block.kind, name.clone());
        let occurrence = seen.get(&key).copied().unwrap_or(0);
        seen.insert(key, occurrence + 1);
        let Some(item) = plan.iter().find(|item| {
            item.kind == block.kind && item.server_name == name && item.occurrence == occurrence
        }) else {
            continue;
        };
        matched.push((block.kind, name.clone(), occurrence));
        match &item.action {
            PlanAction::Preserve(raw) => {
                let new_base =
                    leading_spaces(serialized[block.span.start..].lines().next().unwrap_or(""));
                edits.push((
                    block.span.start,
                    block.span.end,
                    reindent_block(raw, new_base),
                ));
            }
            PlanAction::Retag(tags) => {
                for (key, text) in tags {
                    let Some(range) = block.env_lines.get(key) else {
                        return Err(AppError::Message(format!(
                            "unsafe mapping: could not preserve !!js env `{key}` on `{name}`"
                        )));
                    };
                    let line = &serialized[range.clone()];
                    let indent = " ".repeat(leading_spaces(line));
                    edits.push((
                        range.start,
                        range.end,
                        format!("{indent}{key}: !!js {}", render_js(text)),
                    ));
                }
            }
        }
    }
    for item in plan {
        let needed = match &item.action {
            PlanAction::Preserve(_) => true,
            PlanAction::Retag(tags) => !tags.is_empty(),
        };
        if needed
            && !matched.iter().any(|(kind, name, occ)| {
                *kind == item.kind && name == &item.server_name && *occ == item.occurrence
            })
        {
            return Err(AppError::Message(format!(
                "unsafe mapping: could not preserve !!js env on `{}`",
                item.server_name
            )));
        }
    }
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut updated = serialized.to_string();
    for (start, end, text) in edits {
        updated.replace_range(start..end, &text);
    }
    Ok(updated)
}

fn render_js(text: &JsText) -> String {
    match text {
        JsText::Exact(raw) => raw.clone(),
        JsText::Logical(source) => format_js_scalar(source),
    }
}

fn format_js_scalar(source: &str) -> String {
    if is_plain_safe(source) {
        source.to_string()
    } else {
        let escaped = source.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

fn is_plain_safe(source: &str) -> bool {
    if source.is_empty()
        || source
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    const FORBIDDEN: &[char] = &[
        ':', '#', '{', '}', '[', ']', ',', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
    ];
    if source.chars().any(|ch| FORBIDDEN.contains(&ch)) {
        return false;
    }
    let lower = source.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "yes" | "no" | "true" | "false" | "null" | "~" | "on" | "off"
    ) && source.parse::<f64>().is_err()
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|ch| *ch == ' ').count()
}

fn reindent_block(block: &str, new_base: usize) -> String {
    let trimmed = block.trim_end_matches(['\n', '\r']);
    let old_base = trimmed.lines().next().map(leading_spaces).unwrap_or(0);
    let mut out = String::new();
    for line in trimmed.lines() {
        if line.trim().is_empty() {
            out.push('\n');
            continue;
        }
        let rel = leading_spaces(line).saturating_sub(old_base);
        out.push_str(&" ".repeat(new_base + rel));
        out.push_str(line.trim_start());
        out.push('\n');
    }
    out
}

fn unquote_yaml_scalar(value: &str) -> String {
    let bytes = value.as_bytes();
    if value.len() >= 2 && bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'' {
        return value[1..value.len() - 1].replace("''", "'");
    }
    if value.len() >= 2 && bytes[0] == b'"' && bytes[value.len() - 1] == b'"' {
        return value[1..value.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Map, Value};

    use super::*;
    use crate::domain::Transport;

    const FIXTURE: &str = include_str!("../../tests/fixtures/dsh_cordis.patch.yml");

    fn fixture_adapter() -> (tempfile::TempDir, PathBuf, DeepseekAdapter) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        std::fs::write(&path, FIXTURE).unwrap();
        let adapter = DeepseekAdapter::with_path(path.clone());
        (dir, path, adapter)
    }

    fn stdio_entry(name: &str, command: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Stdio,
            command: Some(command.into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        }
    }

    fn plain_http_entry_with_headers(name: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://plain.example.com/mcp".into()),
            headers: Some(BTreeMap::from([("X-Api-Key".into(), "k1".into())])),
            env: None,
            extras: Map::new(),
        }
    }

    fn js_env_source(entry: &McpEntry) -> Option<&str> {
        entry
            .extras
            .get("jsEnv")
            .and_then(Value::as_object)
            .and_then(|obj| obj.get("GITHUB_TOKEN"))
            .and_then(Value::as_str)
    }

    #[test]
    fn deepseek_honors_dsh_home_and_falls_back_to_home() {
        let custom = resolve_deepseek_path(
            DeepseekProfile::Desktop,
            Some(OsStr::new("/custom/dsh")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(
            custom,
            PathBuf::from("/custom/dsh")
                .join("profiles")
                .join("desktop")
                .join("cordis.patch.yml")
        );

        let fallback = resolve_deepseek_path(
            DeepseekProfile::Web,
            Some(OsStr::new("  ")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(
            fallback,
            PathBuf::from("/home/u")
                .join(".dsh")
                .join("profiles")
                .join("web")
                .join("cordis.patch.yml")
        );
    }

    #[test]
    fn deepseek_roundtrips_plain_headers_and_preserves_js_headers_verbatim() {
        let yaml = r#"- insert:
  - id: mcp-js-hdr
    name: '@deepseek-ai/dsh-mcp-client'
    config:
      serverName: js-hdr
      transport: streamable-http
      url: https://example.com/mcp
      headers:
        Authorization: !!js '`Bearer ${process.env.TOKEN}`'
"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        std::fs::write(&path, yaml).unwrap();
        let adapter = DeepseekAdapter::with_profile_path(DeepseekProfile::Web, path.clone());
        adapter
            .upsert_entry(&plain_http_entry_with_headers("plain"))
            .unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("Authorization: !!js '`Bearer ${process.env.TOKEN}`'"),
            "got:\n{after}"
        );
        let listed = adapter.list_entries().unwrap();
        let plain = listed.iter().find(|e| e.name == "plain").unwrap();
        assert_eq!(plain.headers.as_ref().unwrap()["X-Api-Key"], "k1");
        assert!(!plain.extras.contains_key("headers"));
        assert!(listed.iter().all(|e| e.name != "js-hdr"));

        let err = adapter
            .upsert_entry(&plain_http_entry_with_headers("js-hdr"))
            .unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
    }

    #[test]
    fn deepseek_replace_all_keeps_non_mcp_and_unpreservable_blocks() {
        let yaml = r#"- insert:
    - id: theme-plugin
      name: '@deepseek-ai/dsh-theme'
      config:
        theme: dark
    - id: mcp-js-hdr
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: js-hdr
        transport: streamable-http
        url: https://example.com/mcp
        headers:
          Authorization: !!js '`Bearer ${process.env.TOKEN}`'
    - id: mcp-old
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: old
        transport: stdio
        command: npx
- merge:
    keep: true
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        adapter
            .replace_all_entries(&[plain_http_entry_with_headers("fresh")])
            .unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("theme-plugin"), "{after}");
        assert!(after.contains("keep: true"), "{after}");
        assert!(
            after.contains("Authorization: !!js '`Bearer ${process.env.TOKEN}`'"),
            "{after}"
        );
        assert!(!after.contains("serverName: old"), "{after}");
        assert!(after.contains("serverName: fresh"), "{after}");
        let listed = adapter.list_entries().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "fresh");
        assert_eq!(listed[0].headers.as_ref().unwrap()["X-Api-Key"], "k1");

        // Refusing to overwrite an unpreservable !!js entry on replace_all
        let before = std::fs::read(&path).unwrap();
        let err = adapter
            .replace_all_entries(&[plain_http_entry_with_headers("js-hdr")])
            .unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deepseek_rejects_anonymous_unpreservable_js_plugin() {
        let missing_name = r#"- insert:
    - id: mcp-anon
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        transport: streamable-http
        url: https://example.com/mcp
        headers:
          Authorization: !!js '`Bearer ${process.env.TOKEN}`'
"#;
        let empty_name = r#"- insert:
    - id: mcp-empty
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: ""
        transport: streamable-http
        url: https://example.com/mcp
        headers:
          Authorization: !!js '`Bearer ${process.env.TOKEN}`'
"#;
        for yaml in [missing_name, empty_name] {
            let (_dir, path, adapter) = adapter_from(yaml);
            let before = std::fs::read(&path).unwrap();

            let err = adapter
                .replace_all_entries(&[plain_http_entry_with_headers("fresh")])
                .unwrap_err();
            assert!(err.to_string().contains("unsafe mapping:"), "{err}");
            assert_eq!(std::fs::read(&path).unwrap(), before);

            let err = adapter
                .upsert_entry(&plain_http_entry_with_headers("fresh"))
                .unwrap_err();
            assert!(err.to_string().contains("unsafe mapping:"), "{err}");
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }

    #[cfg(windows)]
    #[test]
    fn deepseek_upsert_and_replace_all_refuse_unreadable_file() {
        let (_dir, path, adapter) = fixture_adapter();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let err = adapter
            .upsert_entry(&stdio_entry("fresh", "uvx"))
            .expect_err("unreadable patch must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[stdio_entry("fresh", "uvx")])
            .expect_err("unreadable patch must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FIXTURE);
    }

    #[test]
    fn deepseek_format_id_and_profile_path() {
        let web = DeepseekAdapter::web();
        assert_eq!(web.id(), "deepseek-web");
        assert_eq!(web.display_name(), "DeepSeek Harness (Web)");
        assert_eq!(web.format_id(), "dsh-cordis-patch-yaml");
        let path = web.config_path().unwrap();
        let parts: Vec<_> = path
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let tail = &parts[parts.len() - 4..];
        assert_eq!(
            tail,
            [
                ".dsh".to_string(),
                "profiles".to_string(),
                "web".to_string(),
                "cordis.patch.yml".to_string(),
            ]
        );

        let desktop = DeepseekAdapter::desktop();
        assert_eq!(desktop.id(), "deepseek-desktop");
        let dpath = desktop.config_path().unwrap();
        let dparts: Vec<_> = dpath
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &dparts[dparts.len() - 4..],
            [
                ".dsh".to_string(),
                "profiles".to_string(),
                "desktop".to_string(),
                "cordis.patch.yml".to_string(),
            ]
        );
    }

    #[test]
    fn deepseek_detect_false_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = DeepseekAdapter::with_path(dir.path().join("cordis.patch.yml"));
        assert!(!adapter.detect().unwrap());
    }

    #[test]
    fn deepseek_list_reads_server_name_and_scalars() {
        let (_dir, _path, adapter) = fixture_adapter();
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1, "non-MCP insert items are not entries");
        let entry = &list[0];
        assert_eq!(entry.name, "github");
        assert_eq!(entry.transport, Transport::Stdio);
        assert_eq!(entry.command.as_deref(), Some("npx"));
        assert_eq!(
            entry.args.as_deref(),
            Some(
                [
                    "-y".to_string(),
                    "@modelcontextprotocol/server-github".to_string()
                ]
                .as_slice()
            )
        );
        let env = entry.env.as_ref().expect("plain env");
        assert_eq!(env.get("PLAIN").map(String::as_str), Some("hello"));
        assert!(env.get("GITHUB_TOKEN").is_none());
        assert_eq!(
            entry
                .extras
                .get("toolCallTimeoutMs")
                .and_then(Value::as_u64),
            Some(60_000)
        );
    }

    #[test]
    fn deepseek_js_env_is_string_extra_not_executed() {
        let (_dir, _path, adapter) = fixture_adapter();
        let entry = adapter
            .list_entries()
            .unwrap()
            .into_iter()
            .find(|e| e.name == "github")
            .unwrap();
        assert_eq!(js_env_source(&entry), Some("process.exit(1)"));
    }

    #[test]
    fn deepseek_list_accepts_equivalent_plugin_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        std::fs::write(
            &path,
            r#"
- insert:
    - id: mcp-fetch
      name: deepseek-ai/dsh-mcp-client
      config:
        serverName: fetch
        transport: stdio
        command: uvx
"#,
        )
        .unwrap();
        let adapter = DeepseekAdapter::with_path(path);
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "fetch");
        assert_eq!(list[0].command.as_deref(), Some("uvx"));
    }

    #[test]
    fn deepseek_upsert_preserves_non_mcp_insert_and_valid_yaml() {
        let (_dir, path, adapter) = fixture_adapter();
        let mut entry = adapter
            .list_entries()
            .unwrap()
            .into_iter()
            .find(|e| e.name == "github")
            .unwrap();
        entry.command = Some("uvx".into());
        let mut env = entry.env.unwrap_or_default();
        env.insert("PLAIN".into(), "world".into());
        entry.env = Some(env);
        adapter.upsert_entry(&entry).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw).expect("upsert keeps legal YAML");
        assert!(
            raw.contains("!!js process.exit(1)"),
            "js env tag must survive scalar sync, got:\n{raw}"
        );
        assert!(raw.contains("id: mcp-github"));
        assert!(raw.contains("theme-plugin") || raw.contains("dsh-theme"));
        assert!(raw.contains("keep:"));

        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        let insert = root[0]["insert"].as_sequence().unwrap();
        let theme = insert
            .iter()
            .find(|item| item["id"].as_str() == Some("theme-plugin"))
            .unwrap();
        assert_eq!(theme["config"]["theme"].as_str(), Some("dark"));
        assert_eq!(root[1]["merge"]["keep"].as_bool(), Some(true));

        let listed = adapter.list_entries().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].command.as_deref(), Some("uvx"));
        assert_eq!(
            listed[0]
                .env
                .as_ref()
                .and_then(|m| m.get("PLAIN"))
                .map(String::as_str),
            Some("world")
        );
        assert_eq!(js_env_source(&listed[0]), Some("process.exit(1)"));
        assert!(
            listed[0]
                .env
                .as_ref()
                .unwrap()
                .get("GITHUB_TOKEN")
                .is_none()
        );
        assert_eq!(
            listed[0]
                .extras
                .get("toolCallTimeoutMs")
                .and_then(Value::as_u64),
            Some(60_000)
        );
    }

    #[test]
    fn deepseek_remove_drops_mcp_and_keeps_other_insert() {
        let (_dir, path, adapter) = fixture_adapter();
        adapter.remove_entry("github").unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw).expect("remove keeps legal YAML");
        assert!(!raw.contains("serverName: github"));
        assert!(!raw.contains("process.exit(1)"));
        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        let insert = root[0]["insert"].as_sequence().unwrap();
        assert_eq!(insert.len(), 1);
        assert_eq!(insert[0]["config"]["theme"].as_str(), Some("dark"));
        assert_eq!(root[1]["merge"]["keep"].as_bool(), Some(true));
        assert!(adapter.list_entries().unwrap().is_empty());
    }

    fn adapter_from(yaml: &str) -> (tempfile::TempDir, PathBuf, DeepseekAdapter) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        std::fs::write(&path, yaml).unwrap();
        let adapter = DeepseekAdapter::with_path(path.clone());
        (dir, path, adapter)
    }

    fn js_env_key<'a>(entry: &'a McpEntry, key: &str) -> Option<&'a str> {
        entry
            .extras
            .get("jsEnv")
            .and_then(Value::as_object)
            .and_then(|obj| obj.get(key))
            .and_then(Value::as_str)
    }

    fn server_config<'a>(root: &'a serde_yaml_ng::Value, server: &str) -> &'a serde_yaml_ng::Value {
        let seq = root.as_sequence().expect("root sequence");
        for item in seq {
            let Some(insert) = item.get("insert").and_then(|v| v.as_sequence()) else {
                continue;
            };
            for plugin in insert {
                if plugin["config"]["serverName"].as_str() == Some(server) {
                    return &plugin["config"];
                }
            }
        }
        panic!("missing server {server} in {root:?}");
    }

    #[test]
    fn deepseek_server_name_roundtrips_dotted_and_rejects_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        let adapter = DeepseekAdapter::with_path(path.clone());
        for name in [
            "my.server",
            "git hub",
            "mcp.server.name.with.dots.and.extra.length",
        ] {
            adapter.upsert_entry(&stdio_entry(name, "npx")).unwrap();
            let raw = std::fs::read_to_string(&path).unwrap();
            let parsed: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&raw).expect("dotted names stay legal YAML");
            assert_eq!(
                server_config(&parsed, name)["serverName"].as_str(),
                Some(name),
                "serverName must roundtrip via serde_yaml_ng, got:\n{raw}"
            );
            let listed = adapter.list_entries().unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].name, name);
            adapter.remove_entry(name).unwrap();
        }

        adapter
            .upsert_entry(&stdio_entry("my.server", "npx"))
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let err = adapter.upsert_entry(&stdio_entry("", "npx")).unwrap_err();
        assert!(
            err.to_string().contains("unsafe"),
            "empty serverName stays rejected, got {err}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deepseek_upsert_rejects_unsupported_transport() {
        let (_dir, path, adapter) = fixture_adapter();
        let before = std::fs::read(&path).unwrap();
        let entry = McpEntry {
            name: "hooks".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("http://127.0.0.1/sse".into()),
            headers: None,
            env: None,
            extras: Map::new(),
        };
        let err = adapter.upsert_entry(&entry).unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deepseek_upsert_rejects_stdio_without_command() {
        let (_dir, path, adapter) = fixture_adapter();
        let before = std::fs::read(&path).unwrap();
        let entry = McpEntry {
            name: "fetch".into(),
            transport: Transport::Stdio,
            command: None,
            args: None,
            url: None,
            headers: None,
            env: Some(BTreeMap::new()),
            extras: Map::new(),
        };
        let err = adapter.upsert_entry(&entry).unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deepseek_upsert_rejects_non_sequence_root() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        let original = "theme: dark\n";
        std::fs::write(&path, original).unwrap();
        let adapter = DeepseekAdapter::with_path(path.clone());
        let err = adapter
            .upsert_entry(&stdio_entry("fetch", "uvx"))
            .unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn deepseek_upsert_creates_patch_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("cordis.patch.yml");
        let adapter = DeepseekAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());
        adapter.upsert_entry(&stdio_entry("fetch", "uvx")).unwrap();
        assert!(path.is_file());
        let raw = adapter.read_raw().unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw).unwrap();
        assert!(raw.contains("@deepseek-ai/dsh-mcp-manager/server"));
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "fetch");
        assert_eq!(list[0].command.as_deref(), Some("uvx"));
        assert_eq!(list[0].transport, Transport::Stdio);
    }

    #[test]
    fn deepseek_upsert_http_uses_streamable_http() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        let adapter = DeepseekAdapter::with_path(path);
        let entry = McpEntry {
            name: "web".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("http://localhost:3000/mcp".into()),
            headers: None,
            env: None,
            extras: Map::new(),
        };
        adapter.upsert_entry(&entry).unwrap();
        let raw = adapter.read_raw().unwrap();
        assert!(
            raw.contains("streamable-http"),
            "http transport must be written as streamable-http, got:\n{raw}"
        );
        let list = adapter.list_entries().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].transport, Transport::Http);
        assert_eq!(list[0].url.as_deref(), Some("http://localhost:3000/mcp"));
        assert!(list[0].command.is_none());
    }

    #[test]
    fn deepseek_write_raw_preserves_js_tag_and_rejects_invalid_yaml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles").join("cordis.patch.yml");
        let adapter = DeepseekAdapter::with_path(path.clone());
        adapter.write_raw(FIXTURE).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FIXTURE);
        assert!(adapter.read_raw().unwrap().contains("!!js process.exit(1)"));

        let before = std::fs::read(&path).unwrap();
        assert!(adapter.write_raw("[\n").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deepseek_js_tag_stays_on_its_own_env_node() {
        let yaml = r#"
- insert:
    - id: mcp-plain
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: plain
        transport: stdio
        command: npx
        env:
          TOKEN: process.exit(1)
    - id: mcp-real
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: real
        transport: stdio
        command: npx
        env:
          TOKEN: !!js process.exit(1)
          PLAIN: hello
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        let plain = listed.iter().find(|e| e.name == "plain").unwrap();
        let real = listed.iter().find(|e| e.name == "real").unwrap();
        assert_eq!(
            plain
                .env
                .as_ref()
                .and_then(|m| m.get("TOKEN"))
                .map(String::as_str),
            Some("process.exit(1)")
        );
        assert!(js_env_key(plain, "TOKEN").is_none());
        assert!(real.env.as_ref().and_then(|m| m.get("TOKEN")).is_none());
        assert_eq!(js_env_key(real, "TOKEN"), Some("process.exit(1)"));

        let mut updated = plain.clone();
        updated.command = Some("uvx".into());
        adapter.upsert_entry(&updated).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw).expect("legal YAML");
        assert_eq!(
            raw.matches("!!js").count(),
            1,
            "plain TOKEN must not be promoted to !!js, got:\n{raw}"
        );
        assert!(
            raw.contains("!!js process.exit(1)"),
            "real !!js must stay, got:\n{raw}"
        );

        let listed = adapter.list_entries().unwrap();
        let plain = listed.iter().find(|e| e.name == "plain").unwrap();
        let real = listed.iter().find(|e| e.name == "real").unwrap();
        assert_eq!(plain.command.as_deref(), Some("uvx"));
        assert_eq!(
            plain
                .env
                .as_ref()
                .and_then(|m| m.get("TOKEN"))
                .map(String::as_str),
            Some("process.exit(1)")
        );
        assert!(js_env_key(plain, "TOKEN").is_none());
        assert_eq!(js_env_key(real, "TOKEN"), Some("process.exit(1)"));
        assert!(real.env.as_ref().unwrap().get("TOKEN").is_none());

        let mut real_edit = real.clone();
        real_edit.command = Some("node".into());
        adapter.upsert_entry(&real_edit).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            raw.matches("!!js").count(),
            1,
            "editing the !!js plugin must not move the tag onto the plain secret, got:\n{raw}"
        );
        let listed = adapter.list_entries().unwrap();
        let plain = listed.iter().find(|e| e.name == "plain").unwrap();
        let real = listed.iter().find(|e| e.name == "real").unwrap();
        assert_eq!(real.command.as_deref(), Some("node"));
        assert_eq!(js_env_key(real, "TOKEN"), Some("process.exit(1)"));
        assert!(js_env_key(plain, "TOKEN").is_none());
        assert_eq!(
            plain
                .env
                .as_ref()
                .and_then(|m| m.get("TOKEN"))
                .map(String::as_str),
            Some("process.exit(1)")
        );
    }

    #[test]
    fn deepseek_unpreservable_js_is_not_plain_env() {
        let block = r#"
- insert:
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: multi
        transport: stdio
        command: npx
        env:
          TOKEN: !!js |
            process.exit(1)
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: ok
        transport: stdio
        command: uvx
"#;
        let (_dir, path, adapter) = adapter_from(block);
        let listed = adapter
            .list_entries()
            .expect("block !!js must not fail the list");
        assert!(listed.iter().any(|e| e.name == "ok"));
        assert!(
            listed.iter().all(|e| e.name != "multi"),
            "multi-line !!js must not be listed as a plain env entry: {listed:?}"
        );
        assert!(listed.iter().all(|e| js_env_key(e, "TOKEN").is_none()));
        assert!(
            listed
                .iter()
                .all(|e| { e.env.as_ref().and_then(|m| m.get("TOKEN")).is_none() })
        );

        let before = std::fs::read(&path).unwrap();
        let err = adapter
            .upsert_entry(&stdio_entry("multi", "node"))
            .unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let mut ok = listed.into_iter().find(|e| e.name == "ok").unwrap();
        ok.command = Some("node".into());
        adapter.upsert_entry(&ok).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw)
            .expect("sibling upsert stays legal YAML");
        assert!(
            raw.contains("!!js |") || raw.contains("!!js|"),
            "multi-line !!js must survive a sibling upsert, got:\n{raw}"
        );
        assert!(raw.contains("process.exit(1)"), "{raw}");
        let listed = adapter.list_entries().unwrap();
        assert!(listed.iter().all(|e| e.name != "multi"));
        assert_eq!(
            listed
                .iter()
                .find(|e| e.name == "ok")
                .unwrap()
                .command
                .as_deref(),
            Some("node")
        );

        let flow = r#"
- insert:
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: flow
        transport: stdio
        command: npx
        env: { TOKEN: !!js process.exit(1), PLAIN: hello }
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: ok
        transport: stdio
        command: uvx
"#;
        let (_dir, path, adapter) = adapter_from(flow);
        let listed = adapter
            .list_entries()
            .expect("flow !!js must not fail the list");
        assert!(listed.iter().any(|e| e.name == "ok"));
        assert!(listed.iter().all(|e| e.name != "flow"));
        assert!(listed.iter().all(|e| {
            e.env.as_ref().and_then(|m| m.get("TOKEN")).is_none()
                && js_env_key(e, "TOKEN").is_none()
        }));
        let mut ok = listed.into_iter().find(|e| e.name == "ok").unwrap();
        ok.command = Some("node".into());
        adapter.upsert_entry(&ok).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&raw).unwrap();
        assert!(
            raw.contains("!!js process.exit(1)"),
            "flow !!js must not become a plain env value, got:\n{raw}"
        );
    }

    #[test]
    fn deepseek_non_string_env_does_not_fail_list() {
        let yaml = r#"
- insert:
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: loose
        transport: stdio
        command: npx
        env:
          PORT: 8080
          ENABLED: yes
          DISABLED: no
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: argsbad
        transport: stdio
        command: npx
        args: 1
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: ok
        transport: stdio
        command: uvx
"#;
        let (_dir, _path, adapter) = adapter_from(yaml);
        let listed = adapter
            .list_entries()
            .expect("YAML 1.1 numbers/yes/no must not wipe the list");
        assert_eq!(
            listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["ok"]
        );
        assert_eq!(listed[0].command.as_deref(), Some("uvx"));
    }

    #[test]
    fn deepseek_unknown_transport_is_not_rewritten() {
        let yaml = r#"
- insert:
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: custom
        transport: websocket
        command: npx
        url: http://example.test/mcp
    - name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: github
        transport: stdio
        command: uvx
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        let custom = listed.iter().find(|e| e.name == "custom").unwrap();
        assert_eq!(custom.transport, Transport::Other);
        assert!(custom.command.as_deref().is_some());
        assert!(custom.url.as_deref().is_some());

        let err = adapter.upsert_entry(custom).unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains("transport: websocket"),
            "rejected upsert must leave the original token, got:\n{raw}"
        );

        let mut github = listed.into_iter().find(|e| e.name == "github").unwrap();
        github.command = Some("node".into());
        adapter.upsert_entry(&github).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        assert_eq!(
            server_config(&parsed, "custom")["transport"].as_str(),
            Some("websocket"),
            "unknown transport must not be inferred from command/url, got:\n{raw}"
        );
        assert_eq!(
            server_config(&parsed, "github")["command"].as_str(),
            Some("node")
        );
    }

    #[test]
    fn deepseek_global_profile_path_and_default_write_format() {
        let global = DeepseekAdapter::global();
        assert_eq!(global.id(), "deepseek-global");
        assert_eq!(global.display_name(), "DeepSeek Harness (Global)");
        assert_eq!(global.format_id(), "dsh-cordis-patch-yaml");

        let custom = resolve_deepseek_path(
            DeepseekProfile::Global,
            Some(OsStr::new("/custom/dsh")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(
            custom,
            PathBuf::from("/custom/dsh").join("cordis.patch.yml")
        );

        let fallback = resolve_deepseek_path(
            DeepseekProfile::Global,
            Some(OsStr::new("  ")),
            Some(Path::new("/home/u")),
        )
        .unwrap();
        assert_eq!(
            fallback,
            PathBuf::from("/home/u")
                .join(".dsh")
                .join("cordis.patch.yml")
        );

        let dir = tempfile::tempdir().unwrap();
        let global_path = dir.path().join("global.cordis.patch.yml");
        let global_adapter =
            DeepseekAdapter::with_profile_path(DeepseekProfile::Global, global_path.clone());
        global_adapter
            .upsert_entry(&stdio_entry("fetch", "uvx"))
            .unwrap();
        let global_raw = std::fs::read_to_string(&global_path).unwrap();
        assert!(
            global_raw.contains("@deepseek-ai/dsh-mcp-client"),
            "global default write must use dsh-mcp-client, got:\n{global_raw}"
        );
        assert!(global_raw.contains("id: mcp-fetch"), "{global_raw}");

        for profile in [DeepseekProfile::Web, DeepseekProfile::Desktop] {
            let path = dir
                .path()
                .join(format!("{}.cordis.patch.yml", profile.as_str()));
            let adapter = DeepseekAdapter::with_profile_path(profile, path.clone());
            adapter.upsert_entry(&stdio_entry("fetch", "uvx")).unwrap();
            let raw = std::fs::read_to_string(&path).unwrap();
            assert!(
                raw.contains("@deepseek-ai/dsh-mcp-manager/server"),
                "{profile:?} default write must use dsh-mcp-manager/server, got:\n{raw}"
            );
            assert!(raw.contains("id: mcp-server-fetch"), "{raw}");
        }
    }

    #[test]
    fn deepseek_manager_server_row_read_edit_remove_and_overrides() {
        let yaml = r#"
- insert:
    - id: mcp-server-github
      name: '@deepseek-ai/dsh-mcp-manager/server'
      disabled: true
      config:
        serverName: github
        transport: stdio
        command: npx
        args: ['-y', '@modelcontextprotocol/server-github']
        url: ""
        cwd: /work
        env:
          GITHUB_TOKEN: '${credential:MCP_GITHUB_TOKEN}'
        toolLoading: on-demand
    - id: mcp-server-remote
      name: deepseek-ai/dsh-mcp-manager/server
      config:
        serverName: remote
        transport: streamable-http
        command: ""
        args: []
        cwd: ""
        url: https://mcp.example.com/mcp
        headers:
          Authorization: 'Bearer ${credential:MCP_REMOTE_TOKEN}'
        oauth:
          credentialKey: mcp-client/remote
- id: mcp-server-github
  name: '@deepseek-ai/dsh-mcp-manager/server'
  config:
    serverName: github
    transport: stdio
    command: uvx
    args: ['mcp-github']
    env:
      GITHUB_TOKEN: '${credential:MCP_GITHUB_TOKEN}'
    toolLoading: on-demand
- id: mcp-server-github
  disabled: true
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        assert_eq!(
            listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["github", "remote"]
        );

        let gh = listed.iter().find(|e| e.name == "github").unwrap();
        assert_eq!(gh.command.as_deref(), Some("uvx"));
        assert_eq!(gh.args.as_deref(), Some(&["mcp-github".to_string()][..]));
        assert!(gh.url.is_none());
        assert_eq!(
            gh.env.as_ref().unwrap()["GITHUB_TOKEN"],
            "${credential:MCP_GITHUB_TOKEN}"
        );

        let remote = listed.iter().find(|e| e.name == "remote").unwrap();
        assert_eq!(remote.transport, Transport::Http);
        assert!(remote.command.is_none());
        assert!(remote.args.is_none());
        assert!(!remote.extras.contains_key("cwd"));
        assert_eq!(remote.url.as_deref(), Some("https://mcp.example.com/mcp"));
        assert_eq!(
            remote.headers.as_ref().unwrap()["Authorization"],
            "Bearer ${credential:MCP_REMOTE_TOKEN}"
        );
        assert_eq!(
            remote.extras["oauth"]["credentialKey"].as_str(),
            Some("mcp-client/remote")
        );

        // Editing github updates its effective override in place.
        let mut gh_edit = gh.clone();
        gh_edit.command = Some("node".into());
        adapter.upsert_entry(&gh_edit).unwrap();
        let after_edit = adapter.list_entries().unwrap();
        assert_eq!(
            after_edit
                .iter()
                .find(|e| e.name == "github")
                .unwrap()
                .command
                .as_deref(),
            Some("node")
        );

        // Removing github removes both the insert row and all top-level overrides for its id.
        adapter.remove_entry("github").unwrap();
        let raw_after_rm = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw_after_rm.contains("mcp-server-github"),
            "{raw_after_rm}"
        );
        assert_eq!(
            adapter
                .list_entries()
                .unwrap()
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["remote"]
        );
    }

    #[test]
    fn deepseek_manager_servers_map_all_variants_and_js_preservation() {
        let yaml = r#"
- id: mcp-manager
  config:
    servers:
      github:
        transport: stdio
        command: npx
        args: ['-y', '@modelcontextprotocol/server-github']
        env:
          GITHUB_TOKEN: !!js process.env.GITHUB_TOKEN
          PLAIN: ok
        enabled: true
        startupTimeoutMs: 15000
      secret-http:
        transport: streamable-http
        url: https://secret.example.com/mcp
        headers:
          Authorization: !!js '`Bearer ${process.env.SECRET_TOKEN}`'
      disabled-srv:
        transport: streamable-http
        command: ""
        args: []
        url: https://disabled.example.com/mcp
        enabled: false
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        assert_eq!(
            listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["disabled-srv", "github"]
        );

        let gh = listed.iter().find(|e| e.name == "github").unwrap();
        assert_eq!(gh.command.as_deref(), Some("npx"));
        assert_eq!(
            js_env_key(gh, "GITHUB_TOKEN"),
            Some("process.env.GITHUB_TOKEN")
        );
        assert_eq!(gh.env.as_ref().unwrap()["PLAIN"], "ok");
        assert_eq!(gh.extras["startupTimeoutMs"].as_u64(), Some(15000));

        let dis = listed.iter().find(|e| e.name == "disabled-srv").unwrap();
        assert_eq!(dis.transport, Transport::Http);
        assert!(dis.command.is_none());
        assert!(dis.args.is_none());
        assert_eq!(dis.extras["enabled"].as_bool(), Some(false));

        // Sibling edit preserves !!js env and verbatim !!js header in config.servers.
        let mut gh_edit = gh.clone();
        gh_edit.command = Some("uvx".into());
        adapter.upsert_entry(&gh_edit).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains("GITHUB_TOKEN: !!js process.env.GITHUB_TOKEN"),
            "{raw}"
        );
        assert!(
            raw.contains("Authorization: !!js '`Bearer ${process.env.SECRET_TOKEN}`'"),
            "{raw}"
        );
        // Existing format is preserved (stays inside mcp-manager config.servers, not duplicated into insert).
        assert!(!raw.contains("insert:"), "{raw}");

        // Overwriting unpreservable server inside config.servers is rejected safely.
        let before = std::fs::read(&path).unwrap();
        let err = adapter
            .upsert_entry(&plain_http_entry_with_headers("secret-http"))
            .unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // Removing servers cleans up cleanly.
        adapter.remove_entry("github").unwrap();
        adapter.remove_entry("disabled-srv").unwrap();
        let after_rm = std::fs::read_to_string(&path).unwrap();
        assert!(
            after_rm.contains("Authorization: !!js '`Bearer ${process.env.SECRET_TOKEN}`'"),
            "{after_rm}"
        );
        assert!(!after_rm.contains("disabled-srv"), "{after_rm}");
        adapter.remove_entry("secret-http").unwrap();
        let after_all_rm = std::fs::read_to_string(&path).unwrap();
        assert!(!after_all_rm.contains("mcp-manager"), "{after_all_rm}");
    }

    #[test]
    fn deepseek_manager_servers_supports_id_mcp_and_inserted_manager() {
        let yaml_id_mcp = r#"
- id: mcp
  config:
    servers:
      alpha:
        transport: stdio
        command: npx
"#;
        let (_d1, _p1, a1) = adapter_from(yaml_id_mcp);
        let l1 = a1.list_entries().unwrap();
        assert_eq!(l1.len(), 1);
        assert_eq!(l1[0].name, "alpha");

        let yaml_inserted = r#"
- insert:
    - id: custom-mgr
      name: '@deepseek-ai/dsh-mcp-manager'
      inject: [credentials]
      config:
        servers:
          beta:
            transport: stdio
            command: uvx
"#;
        let (_d2, p2, a2) = adapter_from(yaml_inserted);
        let l2 = a2.list_entries().unwrap();
        assert_eq!(l2.len(), 1);
        assert_eq!(l2[0].name, "beta");
        // Removing the last server from an inserted manager row keeps the manager row itself.
        a2.remove_entry("beta").unwrap();
        let raw2 = std::fs::read_to_string(&p2).unwrap();
        assert!(raw2.contains("@deepseek-ai/dsh-mcp-manager"), "{raw2}");
        assert!(a2.list_entries().unwrap().is_empty());
    }

    #[test]
    fn deepseek_mixed_formats_and_replace_all_preserve_formats() {
        let yaml = r#"
- insert:
    - id: theme-plugin
      name: '@deepseek-ai/dsh-theme'
      config:
        theme: dark
    - id: mcp-server-conn
      name: '@deepseek-ai/dsh-mcp-manager/server'
      config:
        serverName: conn
        transport: stdio
        command: npx
    - id: mcp-legacy
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: legacy
        transport: stdio
        command: uvx
    - id: mcp-mem
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: mem
        transport: stdio
        command: engram
        cwd: !!js process.cwd()
- id: mcp-manager
  name: '@deepseek-ai/dsh-mcp-manager'
  config:
    servers:
      managed:
        transport: streamable-http
        url: https://managed.example.com/mcp
      drop-me:
        transport: stdio
        command: echo
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        // `mem` has `cwd: !!js process.cwd()`, so it is unpreservable and omitted from list.
        assert_eq!(
            listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["conn", "drop-me", "legacy", "managed"]
        );

        let mut conn_new = stdio_entry("conn", "node");
        conn_new
            .extras
            .insert("enabled".into(), serde_json::Value::Bool(false));
        let managed_new = plain_http_entry_with_headers("managed");
        let brand_new = stdio_entry("fresh", "bun");
        adapter
            .replace_all_entries(&[conn_new, managed_new, brand_new])
            .unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        // Non-MCP and unpreservable cwd: !!js survive verbatim.
        assert!(raw.contains("theme-plugin"), "{raw}");
        assert!(raw.contains("cwd: !!js process.cwd()"), "{raw}");
        // Dropped entries across formats are gone.
        assert!(!raw.contains("drop-me"), "{raw}");
        assert!(!raw.contains("serverName: legacy"), "{raw}");
        // `conn` stays dsh-mcp-manager/server, never writes `config.enabled`, converts enabled=false to row disabled=true.
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        let insert = parsed[0]["insert"].as_sequence().unwrap();
        let conn_row = insert
            .iter()
            .find(|v| v["config"]["serverName"].as_str() == Some("conn"))
            .unwrap();
        assert_eq!(
            conn_row["name"].as_str(),
            Some("@deepseek-ai/dsh-mcp-manager/server")
        );
        assert_eq!(conn_row["disabled"].as_bool(), Some(true));
        assert!(conn_row["config"].get("enabled").is_none());
        // `fresh` uses Web default format (@deepseek-ai/dsh-mcp-manager/server).
        let fresh_row = insert
            .iter()
            .find(|v| v["config"]["serverName"].as_str() == Some("fresh"))
            .unwrap();
        assert_eq!(
            fresh_row["name"].as_str(),
            Some("@deepseek-ai/dsh-mcp-manager/server")
        );
        assert_eq!(fresh_row["id"].as_str(), Some("mcp-server-fresh"));
        // `managed` stays inside mcp-manager config.servers.
        assert_eq!(
            parsed[1]["config"]["servers"]["managed"]["url"].as_str(),
            Some("https://plain.example.com/mcp")
        );
    }

    #[test]
    fn deepseek_standalone_nameless_override_and_duplicate_manager_blocks() {
        // Standalone nameless top-level override (e.g. in global patch overriding a bundle/profile row).
        let yaml = r#"
- id: mcp-server-override
  config:
    serverName: override
    transport: stdio
    command: npx
"#;
        let (_dir, path, adapter) = adapter_from(yaml);
        let listed = adapter.list_entries().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "override");
        assert_eq!(listed[0].command.as_deref(), Some("npx"));

        let mut edited = listed[0].clone();
        edited.command = Some("uvx".into());
        adapter.upsert_entry(&edited).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(!after.contains("insert:"), "{after}");
        assert_eq!(
            adapter.list_entries().unwrap()[0].command.as_deref(),
            Some("uvx")
        );

        adapter.remove_entry("override").unwrap();
        assert!(adapter.list_entries().unwrap().is_empty());

        // Superseded earlier mcp-manager override must not resurface after replace_all.
        let dup_mgr = r#"
- id: mcp-manager
  config:
    servers:
      stale:
        transport: stdio
        command: old-cmd
- id: mcp-manager
  config:
    servers:
      active:
        transport: stdio
        command: active-cmd
"#;
        let (_d2, _p2, a2) = adapter_from(dup_mgr);
        assert_eq!(
            a2.list_entries()
                .unwrap()
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["active"]
        );
        a2.replace_all_entries(&[stdio_entry("fresh", "bun")])
            .unwrap();
        assert_eq!(
            a2.list_entries()
                .unwrap()
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh"]
        );

        // Disabled-only override with !!js refuses write instead of stripping !!js.
        let js_disabled = r#"
- insert:
    - id: mcp-server-a
      name: '@deepseek-ai/dsh-mcp-manager/server'
      config:
        serverName: a
        transport: stdio
        command: npx
- id: mcp-server-a
  disabled: !!js process.env.OFF === '1'
"#;
        let (_d3, p3, a3) = adapter_from(js_disabled);
        let before = std::fs::read(&p3).unwrap();
        let err = a3.upsert_entry(&stdio_entry("b", "uvx")).unwrap_err();
        assert!(err.to_string().contains("unsafe"), "{err}");
        assert_eq!(std::fs::read(&p3).unwrap(), before);
    }
}
