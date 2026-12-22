use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Value};

use crate::adapters::AgentAdapter;
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const FORMAT_ID: &str = "dsh-cordis-patch-yaml";
const MCP_PACKAGE: &str = "deepseek-ai/dsh-mcp-client";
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
    Web,
    Desktop,
}

impl DeepseekProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
        }
    }

    pub const fn agent_id(self) -> &'static str {
        match self {
            Self::Web => "deepseek-web",
            Self::Desktop => "deepseek-desktop",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Web => "DeepSeek Harness (Web)",
            Self::Desktop => "DeepSeek Harness (Desktop)",
        }
    }
}

pub struct DeepseekAdapter {
    profile: DeepseekProfile,
    path_override: Option<PathBuf>,
}

impl DeepseekAdapter {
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
    Ok(base
        .join("profiles")
        .join(profile.as_str())
        .join("cordis.patch.yml"))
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
        let plan = js_rewrite_plan(&original, Some(entry), None)?;
        let mut root = parse_patch_sequence(&original)?;
        upsert_in_root(&mut root, entry)?;
        let serialized = serde_yaml_ng::to_string(&Value::Sequence(root))?;
        let updated = apply_js_plan(&serialized, &plan)?;
        self.write_raw(&updated)
    }

    fn remove_entry(&self, name: &str) -> AppResult<()> {
        let original = self.read_raw()?;
        let plan = js_rewrite_plan(&original, None, Some(name))?;
        let mut root = parse_patch_sequence(&original)?;
        remove_named(&mut root, name);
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
        let scans = scan_plugins(&original);
        let mut scan_at = 0usize;
        let mut unpreservable_names = BTreeSet::new();
        let mut preserved_plugins: Vec<(String, String)> = Vec::new();
        for item in &mut root {
            let Some(seq) = item
                .as_mapping_mut()
                .and_then(|map| map.get_mut("insert"))
                .and_then(Value::as_sequence_mut)
            else {
                continue;
            };
            let mut kept = Vec::with_capacity(seq.len());
            for plugin in seq.drain(..) {
                if !is_mcp_plugin_value(&plugin) {
                    kept.push(plugin);
                    continue;
                }
                let scan = matched_scan(&plugin, scans.get(scan_at));
                scan_at += 1;
                if let Some(scan) = scan
                    && scan.unpreservable
                {
                    let Some(name) = scan.server_name.clone() else {
                        return Err(AppError::Message(
                            "unsafe mapping: !!js plugin without a valid serverName cannot be preserved safely"
                                .into(),
                        ));
                    };
                    unpreservable_names.insert(name.clone());
                    preserved_plugins.push((name, scan.raw.clone()));
                    kept.push(plugin);
                }
            }
            *seq = kept;
        }
        for entry in entries {
            if unpreservable_names.contains(&entry.name) {
                return Err(AppError::Message(format!(
                    "unsafe mapping: !!js on `{}` cannot be preserved safely",
                    entry.name
                )));
            }
        }
        let mut plan = Vec::new();
        let mut next_occ: BTreeMap<String, usize> = BTreeMap::new();
        for (name, raw) in preserved_plugins {
            let occurrence = next_occ.get(&name).copied().unwrap_or(0);
            next_occ.insert(name.clone(), occurrence + 1);
            plan.push(PlanItem {
                server_name: name,
                occurrence,
                action: PlanAction::Preserve(raw),
            });
        }
        for entry in entries {
            let plugin = new_plugin(entry)?;
            first_insert_mut(&mut root)?.push(Value::Mapping(plugin));
            let occurrence = next_occ.get(&entry.name).copied().unwrap_or(0);
            next_occ.insert(entry.name.clone(), occurrence + 1);
            let tags = entry_js_texts(entry)?;
            if !tags.is_empty() {
                plan.push(PlanItem {
                    server_name: entry.name.clone(),
                    occurrence,
                    action: PlanAction::Retag(tags),
                });
            }
        }
        let serialized = serde_yaml_ng::to_string(&Value::Sequence(root))?;
        let updated = apply_js_plan(&serialized, &plan)?;
        self.write_raw(&updated)
    }
}

fn is_mcp_client_name(name: &str) -> bool {
    let bare = name.trim().strip_prefix('@').unwrap_or(name.trim());
    bare == MCP_PACKAGE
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

fn list_from_raw(raw: &str) -> AppResult<Vec<McpEntry>> {
    let root = parse_patch_sequence(raw)?;
    let scans = scan_plugins(raw);
    let mut scan_at = 0usize;
    let mut entries = Vec::new();
    for item in &root {
        let Some(seq) = item
            .as_mapping()
            .and_then(|map| map.get("insert"))
            .and_then(Value::as_sequence)
        else {
            continue;
        };
        for plugin in seq {
            if !is_mcp_plugin_value(plugin) {
                continue;
            }
            let scan = scans.get(scan_at);
            scan_at += 1;
            if let Some(entry) = plugin_to_entry(plugin, scan) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn is_mcp_plugin_value(plugin: &Value) -> bool {
    plugin
        .as_mapping()
        .and_then(|map| map.get("name"))
        .and_then(Value::as_str)
        .is_some_and(is_mcp_client_name)
}

/// A plugin that cannot be mapped (non-string env/args, unpreservable `!!js`)
/// is skipped. That must not fail the rest of the document.
fn plugin_to_entry(plugin: &Value, scan: Option<&ScannedPlugin>) -> Option<McpEntry> {
    let scan = matched_scan(plugin, scan);
    if scan.is_some_and(|item| item.unpreservable) {
        return None;
    }
    let map = plugin.as_mapping()?;
    let package = map.get("name").and_then(Value::as_str)?;
    if !is_mcp_client_name(package) {
        return None;
    }
    let config = map.get("config").and_then(Value::as_mapping)?;
    let server_name = config
        .get("serverName")
        .and_then(Value::as_str)?
        .to_string();
    if server_name.is_empty() {
        return None;
    }

    let command = optional_string(config, "command")?;
    let url = optional_string(config, "url")?;
    let args = match config.get("args") {
        None | Some(Value::Null) => None,
        Some(value) => Some(string_sequence(value)?),
    };
    let headers = read_headers(config)?;
    let (env, js_env) = read_env(config, scan)?;
    let transport = infer_transport(config, command.as_deref(), url.as_deref());

    let mut extras = serde_json::Map::new();
    for (key, value) in config {
        let Some(key) = key.as_str() else {
            continue;
        };
        if KNOWN_CONFIG_KEYS.contains(&key) {
            continue;
        }
        extras.insert(key.to_string(), serde_json::to_value(value).ok()?);
    }
    if !js_env.is_empty() {
        extras.insert(JS_ENV_EXTRA.into(), serde_json::Value::Object(js_env));
    }

    Some(McpEntry {
        name: server_name,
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

fn matched_scan<'a>(plugin: &Value, scan: Option<&'a ScannedPlugin>) -> Option<&'a ScannedPlugin> {
    let scan = scan?;
    match (plugin_server_name(plugin), scan.server_name.as_deref()) {
        (Some(server), Some(scanned)) if server != scanned => None,
        _ => Some(scan),
    }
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
    scan: Option<&ScannedPlugin>,
) -> Option<(
    BTreeMap<String, String>,
    serde_json::Map<String, serde_json::Value>,
)> {
    let mut env = BTreeMap::new();
    let mut js_env = serde_json::Map::new();
    let Some(env_value) = config.get("env") else {
        return Some((env, js_env));
    };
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

fn upsert_in_root(root: &mut Vec<Value>, entry: &McpEntry) -> AppResult<()> {
    if let Some((doc_idx, item_idx)) = find_mcp(root, &entry.name) {
        let plugin = mcp_plugin_mut(root, doc_idx, item_idx)?;
        return apply_entry(plugin, entry);
    }
    let plugin = new_plugin(entry)?;
    first_insert_mut(root)?.push(Value::Mapping(plugin));
    Ok(())
}

fn find_mcp(root: &[Value], server_name: &str) -> Option<(usize, usize)> {
    for (doc_idx, item) in root.iter().enumerate() {
        let Some(seq) = item
            .as_mapping()
            .and_then(|map| map.get("insert"))
            .and_then(Value::as_sequence)
        else {
            continue;
        };
        for (item_idx, plugin) in seq.iter().enumerate() {
            if plugin_server_name(plugin) == Some(server_name) {
                return Some((doc_idx, item_idx));
            }
        }
    }
    None
}

fn plugin_server_name(plugin: &Value) -> Option<&str> {
    let map = plugin.as_mapping()?;
    let package = map.get("name")?.as_str()?;
    if !is_mcp_client_name(package) {
        return None;
    }
    map.get("config")?.as_mapping()?.get("serverName")?.as_str()
}

fn mcp_plugin_mut(root: &mut [Value], doc_idx: usize, item_idx: usize) -> AppResult<&mut Mapping> {
    root.get_mut(doc_idx)
        .and_then(Value::as_mapping_mut)
        .and_then(|map| map.get_mut("insert"))
        .and_then(Value::as_sequence_mut)
        .and_then(|seq| seq.get_mut(item_idx))
        .and_then(Value::as_mapping_mut)
        .ok_or_else(|| AppError::Message("unsafe mapping: mcp plugin is not a mapping".into()))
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

fn new_plugin(entry: &McpEntry) -> AppResult<Mapping> {
    let mut plugin = Mapping::new();
    apply_entry(&mut plugin, entry)?;
    Ok(plugin)
}

fn apply_entry(plugin: &mut Mapping, entry: &McpEntry) -> AppResult<()> {
    if plugin
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        plugin.insert(
            Value::String("id".into()),
            Value::String(format!("mcp-{}", entry.name)),
        );
    }
    plugin.insert(
        Value::String("name".into()),
        Value::String(format!("@{MCP_PACKAGE}")),
    );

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

    insert_string(config, "serverName", &entry.name);
    insert_string(config, "transport", transport_token(&entry.transport));
    set_optional_string(config, "command", entry.command.as_deref());
    set_optional_string(config, "url", entry.url.as_deref());
    set_args(config, entry.args.as_deref());
    set_headers(config, entry.headers.as_ref());
    set_env(config, entry)?;
    write_extras(config, entry)?;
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

fn write_extras(config: &mut Mapping, entry: &McpEntry) -> AppResult<()> {
    let stale: Vec<String> = config
        .keys()
        .filter_map(Value::as_str)
        .filter(|key| {
            !KNOWN_CONFIG_KEYS.contains(key)
                && *key != JS_ENV_EXTRA
                && !entry.extras.contains_key(*key)
        })
        .map(ToOwned::to_owned)
        .collect();
    for key in stale {
        config.shift_remove(key);
    }
    for (key, value) in &entry.extras {
        if key == JS_ENV_EXTRA || KNOWN_CONFIG_KEYS.contains(&key.as_str()) {
            continue;
        }
        config.insert(Value::String(key.clone()), json_to_yaml(value)?);
    }
    Ok(())
}

fn remove_named(root: &mut [Value], name: &str) {
    for item in root {
        let Some(seq) = item
            .as_mapping_mut()
            .and_then(|map| map.get_mut("insert"))
            .and_then(Value::as_sequence_mut)
        else {
            continue;
        };
        seq.retain(|plugin| plugin_server_name(plugin) != Some(name));
    }
}

/// One MCP plugin's `!!js` env, tied to that plugin's env node rather than a
/// file-wide key+text match. `serde_yaml_ng` drops `!!js`, so tags are recovered
/// from the source lines of this env only.
struct ScannedPlugin {
    server_name: Option<String>,
    raw: String,
    span: Range<usize>,
    unpreservable: bool,
    /// Single-line `key: !!js <scalar>` remainder, scoped to this plugin's env.
    inline_raw: BTreeMap<String, String>,
    env_lines: BTreeMap<String, Range<usize>>,
}

struct OpenItem {
    dash_indent: usize,
    start: usize,
    content_indent: Option<usize>,
    is_mcp: bool,
    in_config: bool,
    config_indent: Option<usize>,
    server_name: Option<String>,
    env_key_indent: Option<usize>,
    env_child_indent: Option<usize>,
    headers_key_indent: Option<usize>,
    headers_child_indent: Option<usize>,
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
    /// Multi-line or flow `!!js` cannot be reserialized safely; keep the
    /// original plugin block.
    Preserve(String),
    Retag(BTreeMap<String, JsText>),
}

struct PlanItem {
    server_name: String,
    occurrence: usize,
    action: PlanAction,
}

fn scan_plugins(raw: &str) -> Vec<ScannedPlugin> {
    let mut plugins = Vec::new();
    let mut stack: Vec<OpenItem> = Vec::new();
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
            finish_item(item, line_start, raw, &mut plugins);
        }
        if parsed.seq {
            stack.push(OpenItem::new(parsed.anchor, line_start));
        }
        if let Some(key) = parsed.key.as_deref()
            && let Some(item) = stack.last_mut()
        {
            item.observe(
                key,
                &parsed.value,
                parsed.nested,
                parsed.key_indent,
                parsed.line_range,
            );
        }
    }
    let mut tail = Vec::new();
    while let Some(item) = stack.pop() {
        tail.push(item);
    }
    tail.reverse();
    for item in tail {
        finish_item(item, raw.len(), raw, &mut plugins);
    }
    plugins
}

impl OpenItem {
    fn new(dash_indent: usize, start: usize) -> Self {
        Self {
            dash_indent,
            start,
            content_indent: None,
            is_mcp: false,
            in_config: false,
            config_indent: None,
            server_name: None,
            env_key_indent: None,
            env_child_indent: None,
            headers_key_indent: None,
            headers_child_indent: None,
            unpreservable: false,
            inline_raw: BTreeMap::new(),
            env_lines: BTreeMap::new(),
        }
    }

    fn observe(
        &mut self,
        key: &str,
        value: &str,
        nested: bool,
        key_indent: usize,
        line_range: Range<usize>,
    ) {
        if self.env_key_indent.is_some_and(|ind| key_indent <= ind) {
            self.env_key_indent = None;
            self.env_child_indent = None;
        }
        if self.headers_key_indent.is_some_and(|ind| key_indent <= ind) {
            self.headers_key_indent = None;
            self.headers_child_indent = None;
        }
        if let Some(env_indent) = self.env_key_indent
            && key_indent > env_indent
        {
            self.observe_env_key(key, value, key_indent, line_range);
            return;
        }
        if let Some(headers_indent) = self.headers_key_indent
            && key_indent > headers_indent
        {
            self.observe_headers_key(value, key_indent);
            return;
        }

        if self.content_indent.is_none() {
            self.content_indent = Some(key_indent);
        }
        if self.config_indent.is_some_and(|ind| key_indent <= ind) && key != "config" {
            self.in_config = false;
            self.env_key_indent = None;
            self.env_child_indent = None;
            self.headers_key_indent = None;
            self.headers_child_indent = None;
        }
        if self.content_indent == Some(key_indent)
            && key == "name"
            && is_mcp_client_name(&unquote_yaml_scalar(value))
        {
            self.is_mcp = true;
        }
        if key == "config" && nested && self.content_indent == Some(key_indent) {
            self.in_config = true;
            self.config_indent = Some(key_indent);
        }
        if self.in_config && key == "serverName" {
            let name = unquote_yaml_scalar(value);
            if !name.is_empty() {
                self.server_name = Some(name);
            }
        }
        if self.in_config && key == "env" {
            if mapping_value_unpreservable(value) {
                self.unpreservable = true;
            }
            if nested {
                self.env_key_indent = Some(key_indent);
                self.env_child_indent = None;
            }
        }
        if self.in_config && key == "headers" {
            if classify_js(value).is_some() || mapping_value_unpreservable(value) {
                self.unpreservable = true;
            }
            if nested {
                self.headers_key_indent = Some(key_indent);
                self.headers_child_indent = None;
            }
        }
    }

    fn observe_headers_key(&mut self, value: &str, key_indent: usize) {
        if let Some(child) = self.headers_child_indent {
            if key_indent != child {
                return;
            }
        } else {
            self.headers_child_indent = Some(key_indent);
        }
        if classify_js(value).is_some() || mapping_value_unpreservable(value) {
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
            None => {}
        }
    }
}

fn finish_item(item: OpenItem, end: usize, raw: &str, plugins: &mut Vec<ScannedPlugin>) {
    if !item.is_mcp || end < item.start {
        return;
    }
    let span = item.start..end;
    plugins.push(ScannedPlugin {
        server_name: item.server_name,
        raw: raw[span.clone()].to_string(),
        span,
        unpreservable: item.unpreservable,
        inline_raw: item.inline_raw,
        env_lines: item.env_lines,
    });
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
            value: String::new(),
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

fn js_rewrite_plan(
    original: &str,
    edit: Option<&McpEntry>,
    remove: Option<&str>,
) -> AppResult<Vec<PlanItem>> {
    let mut plan = Vec::new();
    let mut next_occ: BTreeMap<String, usize> = BTreeMap::new();
    let mut edited = false;
    for plugin in scan_plugins(original) {
        let Some(name) = plugin.server_name.clone() else {
            if plugin.unpreservable {
                return Err(AppError::Message(
                    "unsafe mapping: !!js plugin without a valid serverName cannot be preserved safely"
                        .into(),
                ));
            }
            continue;
        };
        if remove == Some(name.as_str()) {
            continue;
        }
        let occurrence = next_occ.get(&name).copied().unwrap_or(0);
        next_occ.insert(name.clone(), occurrence + 1);
        if edit.is_some_and(|entry| entry.name == name) && !edited {
            edited = true;
            if plugin.unpreservable {
                return Err(AppError::Message(format!(
                    "unsafe mapping: !!js on `{name}` cannot be preserved safely"
                )));
            }
            let tags = entry_js_texts(edit.expect("edit checked"))?;
            if !tags.is_empty() {
                plan.push(PlanItem {
                    server_name: name,
                    occurrence,
                    action: PlanAction::Retag(tags),
                });
            }
        } else if plugin.unpreservable {
            plan.push(PlanItem {
                server_name: name,
                occurrence,
                action: PlanAction::Preserve(plugin.raw),
            });
        } else if !plugin.inline_raw.is_empty() {
            let tags = plugin
                .inline_raw
                .into_iter()
                .map(|(key, raw)| (key, JsText::Exact(raw)))
                .collect();
            plan.push(PlanItem {
                server_name: name,
                occurrence,
                action: PlanAction::Retag(tags),
            });
        }
    }
    if let Some(entry) = edit
        && !edited
    {
        let occurrence = next_occ.get(&entry.name).copied().unwrap_or(0);
        let tags = entry_js_texts(entry)?;
        if !tags.is_empty() {
            plan.push(PlanItem {
                server_name: entry.name.clone(),
                occurrence,
                action: PlanAction::Retag(tags),
            });
        }
    }
    Ok(plan)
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
    let output = scan_plugins(serialized);
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut matched = Vec::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for plugin in &output {
        let Some(name) = plugin.server_name.clone() else {
            continue;
        };
        let occurrence = seen.get(&name).copied().unwrap_or(0);
        seen.insert(name.clone(), occurrence + 1);
        let Some(item) = plan
            .iter()
            .find(|item| item.server_name == name && item.occurrence == occurrence)
        else {
            continue;
        };
        matched.push((name.clone(), occurrence));
        match &item.action {
            PlanAction::Preserve(raw) => {
                let new_base =
                    leading_spaces(serialized[plugin.span.start..].lines().next().unwrap_or(""));
                edits.push((
                    plugin.span.start,
                    plugin.span.end,
                    reindent_block(raw, new_base),
                ));
            }
            PlanAction::Retag(tags) => {
                for (key, text) in tags {
                    let Some(range) = plugin.env_lines.get(key) else {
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
            && !matched
                .iter()
                .any(|(name, occ)| name == &item.server_name && *occ == item.occurrence)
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
        assert!(raw.contains("@deepseek-ai/dsh-mcp-client"));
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
}
