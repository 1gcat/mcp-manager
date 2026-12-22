use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Map, Number, Value as JsonValue};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value as TomlValue};

use crate::adapters::AgentAdapter;
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const FORMAT_ID: &str = "codex-config-toml";
const ALLOWED_TRANSPORTS: &[Transport] = &[Transport::Stdio, Transport::Http];
const MAPPED_CORE_KEYS: &[&str] = &["command", "args", "env", "url", "http_headers"];
const ALLOWED_SERVER_KEYS: &[&str] = &[
    "command",
    "args",
    "env",
    "cwd",
    "url",
    "http_headers",
    "env_http_headers",
    "bearer_token_env_var",
    "startup_timeout_sec",
    "tool_timeout_sec",
    "enabled",
    "enabled_tools",
    "disabled_tools",
    "required",
];

pub struct CodexAdapter {
    path_override: Option<PathBuf>,
}

impl CodexAdapter {
    pub fn new() -> Self {
        Self {
            path_override: None,
        }
    }

    pub fn with_path(path: PathBuf) -> Self {
        Self {
            path_override: Some(path),
        }
    }

    fn resolved_path(&self) -> AppResult<PathBuf> {
        if let Some(path) = &self.path_override {
            return Ok(path.clone());
        }
        let codex_home = std::env::var_os("CODEX_HOME");
        let home = dirs::home_dir();
        resolve_codex_path(codex_home.as_deref(), home.as_deref())
    }

    fn read_or_empty(&self) -> AppResult<String> {
        let path = self.resolved_path()?;
        crate::adapters::read_or_skeleton(self.id(), &path, self.read_raw(), String::new)
    }
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn resolve_codex_path(codex_home: Option<&OsStr>, home: Option<&Path>) -> AppResult<PathBuf> {
    let base = if let Some(dir) = crate::adapters::non_empty_env_dir(codex_home) {
        PathBuf::from(dir)
    } else {
        let home =
            home.ok_or_else(|| AppError::Message("could not resolve home directory".into()))?;
        home.join(".codex")
    };
    Ok(base.join("config.toml"))
}

impl AgentAdapter for CodexAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn display_name(&self) -> &'static str {
        "OpenAI Codex"
    }

    fn format_id(&self) -> &'static str {
        FORMAT_ID
    }

    fn brand_key(&self) -> &'static str {
        "openai"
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
            crate::adapters::validate_raw_by_format(FORMAT_ID, raw)?;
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
        parse_entries(&self.read_raw()?)
    }

    fn upsert_entry(&self, entry: &McpEntry) -> AppResult<()> {
        let prepared = prepare_entry(entry)?;
        let original = self.read_or_empty()?;
        let mut doc: DocumentMut = original.parse()?;
        let servers = ensure_servers_table_mut(&mut doc)?;
        upsert_in_table(servers, &prepared)?;
        self.write_raw(&doc.to_string())
    }

    fn remove_entry(&self, name: &str) -> AppResult<()> {
        let original = self.read_raw()?;
        let mut doc: DocumentMut = original.parse()?;
        if let Some(servers) = get_servers_table_mut(&mut doc)? {
            servers.remove(name);
        }
        self.write_raw(&doc.to_string())
    }

    fn replace_all_entries(&self, entries: &[McpEntry]) -> AppResult<()> {
        let mut prepared = Vec::with_capacity(entries.len());
        for entry in entries {
            prepared.push(prepare_entry(entry)?);
        }
        let original = self.read_or_empty()?;
        let mut doc: DocumentMut = original.parse()?;
        if prepared.is_empty() && doc.get("mcp_servers").is_none() {
            return self.write_raw(&doc.to_string());
        }
        let servers = ensure_servers_table_mut(&mut doc)?;
        servers.clear();
        for entry in prepared {
            let name = entry.name.clone();
            let mut table = Table::new();
            apply_prepared_to_table(&mut table, &entry);
            servers.insert(&name, Item::Table(table));
        }
        self.write_raw(&doc.to_string())
    }
}

struct PreparedEntry {
    name: String,
    command: Option<String>,
    args: Option<Vec<String>>,
    url: Option<String>,
    http_headers: Option<BTreeMap<String, String>>,
    env: Option<BTreeMap<String, String>>,
    extras: Vec<(&'static str, Item)>,
}

fn prepare_entry(entry: &McpEntry) -> AppResult<PreparedEntry> {
    if entry.name.trim().is_empty() {
        return Err(AppError::Message(
            "unsafe mapping: server name must not be empty".into(),
        ));
    }
    let (command, args, url, http_headers) = match entry.transport {
        Transport::Stdio => {
            if entry
                .command
                .as_deref()
                .is_none_or(|cmd| cmd.trim().is_empty())
            {
                return Err(AppError::Message(
                    "unsafe mapping: stdio entry requires command".into(),
                ));
            }
            (entry.command.clone(), entry.args.clone(), None, None)
        }
        Transport::Http => {
            if entry.url.as_deref().is_none_or(|url| url.trim().is_empty()) {
                return Err(AppError::Message(
                    "unsafe mapping: http entry requires url".into(),
                ));
            }
            (None, None, entry.url.clone(), entry.headers.clone())
        }
        Transport::Sse => {
            return Err(AppError::Message(
                "unsafe mapping: sse transport is not supported by OpenAI Codex".into(),
            ));
        }
        Transport::Other => {
            return Err(AppError::Message(
                "unsafe mapping: transport cannot be represented in Codex config.toml".into(),
            ));
        }
    };

    let mut extras = Vec::new();
    for key in ALLOWED_SERVER_KEYS {
        if MAPPED_CORE_KEYS.contains(key) {
            continue;
        }
        let Some(value) = entry.extras.get(*key) else {
            continue;
        };
        if let Some(item) = json_extra_to_toml_item(key, value)? {
            extras.push((*key, item));
        }
    }

    Ok(PreparedEntry {
        name: entry.name.clone(),
        command,
        args,
        url,
        http_headers,
        env: entry.env.clone(),
        extras,
    })
}

fn json_extra_to_toml_item(key: &str, value: &JsonValue) -> AppResult<Option<Item>> {
    if value.is_null() {
        return Ok(None);
    }
    match key {
        "cwd" | "bearer_token_env_var" => {
            let text = value.as_str().ok_or_else(|| {
                AppError::Message(format!(
                    "unsafe mapping: codex field `{key}` must be a string"
                ))
            })?;
            Ok(Some(toml_edit::value(text)))
        }
        "startup_timeout_sec" | "tool_timeout_sec" => {
            if let Some(i) = value.as_i64() {
                Ok(Some(toml_edit::value(i)))
            } else if let Some(u) = value.as_u64() {
                let i = i64::try_from(u).map_err(|_| {
                    AppError::Message(format!(
                        "unsafe mapping: codex field `{key}` exceeds i64 range"
                    ))
                })?;
                Ok(Some(toml_edit::value(i)))
            } else if let Some(f) = value.as_f64() {
                Ok(Some(toml_edit::value(f)))
            } else {
                Err(AppError::Message(format!(
                    "unsafe mapping: codex field `{key}` must be a number"
                )))
            }
        }
        "enabled" | "required" => {
            let flag = value.as_bool().ok_or_else(|| {
                AppError::Message(format!(
                    "unsafe mapping: codex field `{key}` must be a boolean"
                ))
            })?;
            Ok(Some(toml_edit::value(flag)))
        }
        "enabled_tools" | "disabled_tools" => {
            let arr = value.as_array().ok_or_else(|| {
                AppError::Message(format!(
                    "unsafe mapping: codex field `{key}` must be an array of strings"
                ))
            })?;
            let mut out = Array::new();
            for item in arr {
                let text = item.as_str().ok_or_else(|| {
                    AppError::Message(format!(
                        "unsafe mapping: codex field `{key}` entries must be strings"
                    ))
                })?;
                out.push(text);
            }
            Ok(Some(toml_edit::value(out)))
        }
        "env_http_headers" => {
            let obj = value.as_object().ok_or_else(|| {
                AppError::Message(format!(
                    "unsafe mapping: codex field `{key}` must be an object of strings"
                ))
            })?;
            let mut map = BTreeMap::new();
            for (k, v) in obj {
                let text = v.as_str().ok_or_else(|| {
                    AppError::Message(format!(
                        "unsafe mapping: codex field `{key}.{k}` must be a string"
                    ))
                })?;
                map.insert(k.clone(), text.to_string());
            }
            if map.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Item::Table(string_map_to_table(&map))))
            }
        }
        _ => Ok(None),
    }
}

fn string_map_to_table(map: &BTreeMap<String, String>) -> Table {
    let mut table = Table::new();
    for (k, v) in map {
        table.insert(k, toml_edit::value(v.as_str()));
    }
    table
}

fn ensure_servers_table_mut(doc: &mut DocumentMut) -> AppResult<&mut Table> {
    if doc.get("mcp_servers").is_none() {
        let mut table = Table::new();
        table.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(table));
    }
    get_servers_table_mut(doc)?
        .ok_or_else(|| AppError::Message("`mcp_servers` table could not be created".into()))
}

fn get_servers_table_mut(doc: &mut DocumentMut) -> AppResult<Option<&mut Table>> {
    let key_prefix = doc
        .as_table()
        .key("mcp_servers")
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|raw| raw.as_str())
        .filter(|p| !p.is_empty())
        .map(str::to_owned);
    let needs_convert = doc.get("mcp_servers").is_some_and(Item::is_inline_table);
    if needs_convert {
        if let Some(mut key) = doc.as_table_mut().key_mut("mcp_servers") {
            key.leaf_decor_mut().clear();
        }
        let item = doc.get_mut("mcp_servers").expect("checked mcp_servers");
        let inline = item
            .as_inline_table()
            .expect("checked inline table")
            .clone();
        let mut table = inline.into_table();
        if let Some(prefix) = key_prefix {
            table.decor_mut().set_prefix(prefix);
            table.set_implicit(false);
        } else {
            table.set_implicit(true);
        }
        *item = Item::Table(table);
    }
    let Some(item) = doc.get_mut("mcp_servers") else {
        return Ok(None);
    };
    match item {
        Item::Table(table) => Ok(Some(table)),
        _ => Err(AppError::Message("`mcp_servers` must be a table".into())),
    }
}

fn upsert_in_table(servers: &mut Table, entry: &PreparedEntry) -> AppResult<()> {
    if let Some(existing) = servers.get_mut(&entry.name) {
        if existing.is_inline_table() {
            let inline = existing
                .as_inline_table()
                .expect("checked inline table")
                .clone();
            *existing = Item::Table(inline.into_table());
        }
        let Some(table) = existing.as_table_mut() else {
            return Err(AppError::Message(format!(
                "server `{}` must be a table",
                entry.name
            )));
        };
        apply_prepared_to_table(table, entry);
        Ok(())
    } else {
        let mut table = Table::new();
        apply_prepared_to_table(&mut table, entry);
        servers.insert(&entry.name, Item::Table(table));
        Ok(())
    }
}

fn apply_prepared_to_table(table: &mut Table, entry: &PreparedEntry) {
    let stale_keys: Vec<String> = table
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| !ALLOWED_SERVER_KEYS.contains(&k.as_str()))
        .collect();
    for key in stale_keys {
        table.remove(&key);
    }

    set_optional_string(table, "command", entry.command.as_deref());
    set_optional_string_array(table, "args", entry.args.as_deref());
    set_optional_string(table, "url", entry.url.as_deref());

    let extra_keys: Vec<&str> = entry.extras.iter().map(|(k, _)| *k).collect();
    for key in ALLOWED_SERVER_KEYS {
        if MAPPED_CORE_KEYS.contains(key) {
            continue;
        }
        if !extra_keys.contains(key) {
            table.remove(key);
        }
    }
    for (key, item) in &entry.extras {
        table.insert(key, item.clone());
    }

    set_optional_string_table(table, "http_headers", entry.http_headers.as_ref());
    set_optional_string_table(table, "env", entry.env.as_ref());
}

fn set_optional_string(table: &mut Table, key: &str, value: Option<&str>) {
    match value {
        Some(text) => {
            table.insert(key, toml_edit::value(text));
        }
        None => {
            table.remove(key);
        }
    }
}

fn set_optional_string_array(table: &mut Table, key: &str, values: Option<&[String]>) {
    match values {
        Some(values) => {
            let mut arr = Array::new();
            for item in values {
                arr.push(item.as_str());
            }
            table.insert(key, toml_edit::value(arr));
        }
        None => {
            table.remove(key);
        }
    }
}

fn set_optional_string_table(table: &mut Table, key: &str, map: Option<&BTreeMap<String, String>>) {
    match map {
        Some(map) if !map.is_empty() => {
            table.insert(key, Item::Table(string_map_to_table(map)));
        }
        _ => {
            table.remove(key);
        }
    }
}

fn parse_entries(raw: &str) -> AppResult<Vec<McpEntry>> {
    let doc: DocumentMut = raw.parse()?;
    let Some(servers_item) = doc.get("mcp_servers") else {
        return Ok(Vec::new());
    };
    let Some(servers) = servers_item.as_table_like() else {
        return Err(AppError::Message("`mcp_servers` must be a table".into()));
    };

    let mut entries = Vec::new();
    for (name, item) in servers.iter() {
        entries.push(table_item_to_entry(name, item)?);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn table_item_to_entry(name: &str, item: &Item) -> AppResult<McpEntry> {
    let Some(table) = item.as_table_like() else {
        return Err(AppError::Message(format!(
            "server `{name}` must be a table"
        )));
    };

    let command = optional_string_field(table, "command")?;
    let url = optional_string_field(table, "url")?;
    let args = match table.get("args") {
        Some(val) => Some(string_array_field(val, "args")?),
        None => None,
    };
    let headers = match table.get("http_headers") {
        Some(val) => Some(string_map_field(val, "http_headers")?),
        None => None,
    };
    let env = match table.get("env") {
        Some(val) => Some(string_map_field(val, "env")?),
        None => None,
    };

    let transport = if command.is_some() {
        Transport::Stdio
    } else if url.is_some() {
        Transport::Http
    } else {
        Transport::Other
    };

    let mut extras = Map::new();
    for (key, val) in table.iter() {
        if MAPPED_CORE_KEYS.contains(&key) || !ALLOWED_SERVER_KEYS.contains(&key) {
            continue;
        }
        extras.insert(key.to_string(), toml_item_to_json(val)?);
    }

    Ok(McpEntry {
        name: name.to_string(),
        transport,
        command,
        args,
        url,
        headers,
        env,
        extras,
    })
}

fn optional_string_field(table: &dyn TableLike, key: &str) -> AppResult<Option<String>> {
    match table.get(key) {
        None => Ok(None),
        Some(item) => item
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| AppError::Message(format!("`{key}` must be a string"))),
    }
}

fn string_array_field(item: &Item, field: &str) -> AppResult<Vec<String>> {
    let Some(arr) = item.as_array() else {
        return Err(AppError::Message(format!("`{field}` must be an array")));
    };
    let mut out = Vec::with_capacity(arr.len());
    for elem in arr.iter() {
        let Some(text) = elem.as_str() else {
            return Err(AppError::Message(format!(
                "`{field}` entries must be strings"
            )));
        };
        out.push(text.to_string());
    }
    Ok(out)
}

fn string_map_field(item: &Item, field: &str) -> AppResult<BTreeMap<String, String>> {
    let Some(table) = item.as_table_like() else {
        return Err(AppError::Message(format!("`{field}` must be a table")));
    };
    let mut out = BTreeMap::new();
    for (k, v) in table.iter() {
        let Some(text) = v.as_str() else {
            return Err(AppError::Message(format!(
                "`{field}` values must be strings"
            )));
        };
        out.insert(k.to_string(), text.to_string());
    }
    Ok(out)
}

fn toml_item_to_json(item: &Item) -> AppResult<JsonValue> {
    if let Some(table) = item.as_table_like() {
        let mut obj = Map::new();
        for (k, v) in table.iter() {
            obj.insert(k.to_string(), toml_item_to_json(v)?);
        }
        return Ok(JsonValue::Object(obj));
    }
    if let Some(value) = item.as_value() {
        return toml_value_to_json(value);
    }
    Err(AppError::Message("unsupported TOML item".into()))
}

fn toml_value_to_json(value: &TomlValue) -> AppResult<JsonValue> {
    match value {
        TomlValue::String(s) => Ok(JsonValue::String(s.value().clone())),
        TomlValue::Integer(i) => Ok(JsonValue::Number(Number::from(*i.value()))),
        TomlValue::Float(f) => Number::from_f64(*f.value())
            .map(JsonValue::Number)
            .ok_or_else(|| AppError::Message("non-finite float in TOML config".into())),
        TomlValue::Boolean(b) => Ok(JsonValue::Bool(*b.value())),
        TomlValue::Datetime(dt) => Ok(JsonValue::String(dt.value().to_string())),
        TomlValue::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for elem in arr.iter() {
                out.push(toml_value_to_json(elem)?);
            }
            Ok(JsonValue::Array(out))
        }
        TomlValue::InlineTable(table) => {
            let mut obj = Map::new();
            for (k, v) in table.iter() {
                obj.insert(k.to_string(), toml_value_to_json(v)?);
            }
            Ok(JsonValue::Object(obj))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::error::AppError;

    const FIXTURE: &str = include_str!("../../tests/fixtures/codex_config.toml");

    fn remote_entry_with_extras() -> McpEntry {
        let mut extras = serde_json::Map::new();
        extras.insert("cwd".into(), json!("/tmp"));
        extras.insert("env_http_headers".into(), json!({ "X-Api": "MY_KEY" }));
        extras.insert("bearer_token_env_var".into(), json!("API_KEY"));
        extras.insert("tool_timeout_sec".into(), json!(30));
        extras.insert("enabled".into(), json!(true));
        extras.insert("enabled_tools".into(), json!(["search"]));
        extras.insert("disabled_tools".into(), json!(["delete"]));
        extras.insert("required".into(), json!(false));
        // Foreign keys that must NOT be written to Codex TOML
        extras.insert("autoApprove".into(), json!(true));
        extras.insert("tools".into(), json!(["*"]));
        extras.insert("type".into(), json!("http"));
        extras.insert("headers".into(), json!({ "X-Ignore": "nope" }));

        McpEntry {
            name: "remote".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://mcp.example.com/mcp".into()),
            headers: Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer tok".into(),
            )])),
            env: None,
            extras,
        }
    }

    #[test]
    fn codex_metadata_and_path_resolution() {
        let adapter = CodexAdapter::new();
        assert_eq!(adapter.id(), "codex");
        assert_eq!(adapter.display_name(), "OpenAI Codex");
        assert_eq!(adapter.brand_key(), "openai");
        assert_eq!(adapter.format_id(), "codex-config-toml");
        assert!(adapter.is_shared_config());
        assert_eq!(
            adapter.supported_transports(),
            &[Transport::Stdio, Transport::Http]
        );

        assert_eq!(
            resolve_codex_path(
                Some(OsStr::new("/custom/codex")),
                Some(Path::new("/home/u"))
            )
            .unwrap(),
            PathBuf::from("/custom/codex").join("config.toml")
        );
        assert_eq!(
            resolve_codex_path(Some(OsStr::new("   ")), Some(Path::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u").join(".codex").join("config.toml")
        );
        assert_eq!(
            resolve_codex_path(None, Some(Path::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u").join(".codex").join("config.toml")
        );
        assert!(resolve_codex_path(None, None).is_err());
    }

    #[test]
    fn codex_roundtrip_preserves_comments_other_tables_and_allowlisted_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FIXTURE).unwrap();
        let adapter = CodexAdapter::with_path(path);

        let initial = adapter.list_entries().unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].name, "fs");
        assert_eq!(initial[0].transport, Transport::Stdio);
        assert_eq!(initial[0].command.as_deref(), Some("npx"));
        assert_eq!(
            initial[0].env.as_ref().unwrap().get("FS_MODE"),
            Some(&"ro".into())
        );
        assert_eq!(
            initial[0].extras.get("startup_timeout_sec"),
            Some(&json!(20))
        );

        let remote = remote_entry_with_extras();
        adapter.upsert_entry(&remote).unwrap();

        let after_upsert = adapter.read_raw().unwrap();
        assert!(after_upsert.contains("# user comment"), "{after_upsert}");
        assert!(after_upsert.contains("model = \"gpt-5\""), "{after_upsert}");
        assert!(
            after_upsert.contains("[profiles.default]"),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("approval_policy = \"on-request\""),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("startup_timeout_sec = 20"),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("[mcp_servers.remote.http_headers]"),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("Authorization = \"Bearer tok\""),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("url = \"https://mcp.example.com/mcp\""),
            "{after_upsert}"
        );
        assert!(
            after_upsert.contains("[mcp_servers.remote.env_http_headers]"),
            "{after_upsert}"
        );
        assert!(!after_upsert.contains("autoApprove"), "{after_upsert}");
        assert!(!after_upsert.contains("\ntools ="), "{after_upsert}");
        assert!(!after_upsert.contains("X-Ignore"), "{after_upsert}");
        assert!(!after_upsert.contains("\ntype ="), "{after_upsert}");

        let doc_after_upsert: DocumentMut = after_upsert.parse().unwrap();
        let remote_tbl = doc_after_upsert["mcp_servers"]["remote"]
            .as_table()
            .unwrap();
        assert!(!remote_tbl.contains_key("autoApprove"));
        assert!(!remote_tbl.contains_key("tools"));
        assert!(!remote_tbl.contains_key("type"));
        assert!(!remote_tbl.contains_key("headers"));

        let parsed = adapter.list_entries().unwrap();
        assert_eq!(parsed.len(), 2);
        let parsed_remote = parsed.iter().find(|e| e.name == "remote").unwrap();
        assert_eq!(parsed_remote.transport, Transport::Http);
        assert_eq!(
            parsed_remote.url.as_deref(),
            Some("https://mcp.example.com/mcp")
        );
        assert_eq!(
            parsed_remote.headers.as_ref().unwrap()["Authorization"],
            "Bearer tok"
        );
        assert_eq!(parsed_remote.extras.get("cwd"), Some(&json!("/tmp")));
        assert_eq!(
            parsed_remote.extras.get("env_http_headers"),
            Some(&json!({ "X-Api": "MY_KEY" }))
        );
        assert_eq!(
            parsed_remote.extras.get("bearer_token_env_var"),
            Some(&json!("API_KEY"))
        );
        assert_eq!(
            parsed_remote.extras.get("tool_timeout_sec"),
            Some(&json!(30))
        );
        assert_eq!(parsed_remote.extras.get("enabled"), Some(&json!(true)));
        assert_eq!(
            parsed_remote.extras.get("enabled_tools"),
            Some(&json!(["search"]))
        );
        assert_eq!(
            parsed_remote.extras.get("disabled_tools"),
            Some(&json!(["delete"]))
        );
        assert_eq!(parsed_remote.extras.get("required"), Some(&json!(false)));
        assert!(!parsed_remote.extras.contains_key("autoApprove"));
        assert!(!parsed_remote.extras.contains_key("http_headers"));

        adapter.replace_all_entries(&[remote]).unwrap();
        let after_replace = adapter.read_raw().unwrap();
        assert!(after_replace.contains("# user comment"), "{after_replace}");
        assert!(
            after_replace.contains("model = \"gpt-5\""),
            "{after_replace}"
        );
        assert!(
            after_replace.contains("[profiles.default]"),
            "{after_replace}"
        );
        assert!(
            after_replace.contains("approval_policy = \"on-request\""),
            "{after_replace}"
        );
        assert!(
            !after_replace.contains("[mcp_servers.fs]"),
            "{after_replace}"
        );
        assert!(
            after_replace.contains("[mcp_servers.remote.http_headers]"),
            "{after_replace}"
        );
        assert!(!after_replace.contains("autoApprove"), "{after_replace}");
    }

    #[test]
    fn codex_rejects_sse_and_other_with_unsafe_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FIXTURE).unwrap();
        let adapter = CodexAdapter::with_path(path.clone());

        let sse = McpEntry {
            name: "bad-sse".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://example.com/sse".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let other = McpEntry {
            name: "bad-other".into(),
            transport: Transport::Other,
            command: None,
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };

        let err = adapter.upsert_entry(&sse).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping"), "{err}");
        let err = adapter.upsert_entry(&other).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping"), "{err}");
        let err = adapter.replace_all_entries(&[sse]).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping"), "{err}");

        assert_eq!(std::fs::read_to_string(&path).unwrap(), FIXTURE);
    }

    #[test]
    fn codex_rejects_invalid_shapes_and_raw_toml_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FIXTURE).unwrap();
        let adapter = CodexAdapter::with_path(path.clone());

        let mut bad_extra = McpEntry {
            name: "bad".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        bad_extra.extras.insert("enabled".into(), json!("yes"));
        let err = adapter.upsert_entry(&bad_extra).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping"), "{err}");

        let no_cmd = McpEntry {
            name: "no-cmd".into(),
            transport: Transport::Stdio,
            command: None,
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        assert!(
            adapter
                .upsert_entry(&no_cmd)
                .unwrap_err()
                .to_string()
                .contains("unsafe mapping")
        );

        let no_url = McpEntry {
            name: "no-url".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("  ".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        assert!(
            adapter
                .upsert_entry(&no_url)
                .unwrap_err()
                .to_string()
                .contains("unsafe mapping")
        );

        let raw_err = adapter.write_raw("[mcp_servers.\n").unwrap_err();
        assert!(matches!(raw_err, AppError::Toml(_)), "{raw_err:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FIXTURE);
    }

    #[test]
    fn codex_missing_file_upsert_and_remove_preserve_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let adapter = CodexAdapter::with_path(path.clone());
        assert!(!adapter.detect().unwrap());

        let entry = McpEntry {
            name: "first".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "pkg".into()]),
            url: None,
            headers: None,
            env: Some(BTreeMap::from([("TOKEN".into(), "abc".into())])),
            extras: Default::default(),
        };
        adapter.upsert_entry(&entry).unwrap();
        assert!(adapter.detect().unwrap());
        let raw = adapter.read_raw().unwrap();
        assert!(raw.contains("[mcp_servers.first]"), "{raw}");
        assert!(raw.contains("[mcp_servers.first.env]"), "{raw}");
        assert!(!raw.contains("[mcp_servers]\n"), "{raw}");

        std::fs::write(&path, FIXTURE).unwrap();
        adapter.remove_entry("fs").unwrap();
        let after = adapter.read_raw().unwrap();
        assert!(after.contains("# user comment"), "{after}");
        assert!(after.contains("model = \"gpt-5\""), "{after}");
        assert!(after.contains("[profiles.default]"), "{after}");
        assert!(!after.contains("[mcp_servers.fs]"), "{after}");
        assert!(adapter.list_entries().unwrap().is_empty());
    }

    #[test]
    fn codex_upsert_drops_stale_foreign_keys_and_handles_inline_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"# header
mcp_servers = { old = { command = "npx", autoApprove = true, env = { A = "1" } } }
"#,
        )
        .unwrap();
        let adapter = CodexAdapter::with_path(path);
        let entries = adapter.list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].env.as_ref().unwrap().get("A"), Some(&"1".into()));
        assert!(!entries[0].extras.contains_key("autoApprove"));

        adapter.upsert_entry(&entries[0]).unwrap();
        let raw = adapter.read_raw().unwrap();
        assert!(raw.contains("# header"), "{raw}");
        assert_eq!(raw.matches("# header").count(), 1, "{raw}");
        assert!(!raw.contains("autoApprove"), "{raw}");
        assert_eq!(adapter.list_entries().unwrap().len(), 1);
    }

    #[test]
    fn codex_clears_opposite_transport_fields_on_write_and_switch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FIXTURE).unwrap();
        let adapter = CodexAdapter::with_path(path);

        // Switch existing stdio `fs` entry to http while still carrying stale command/args.
        let switched_http = McpEntry {
            name: "fs".into(),
            transport: Transport::Http,
            command: Some("npx".into()),
            args: Some(vec!["-y".into(), "stale-pkg".into()]),
            url: Some("https://mcp.example.com/fs".into()),
            headers: Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer ok".into(),
            )])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&switched_http).unwrap();

        let raw_http = adapter.read_raw().unwrap();
        let doc_http: DocumentMut = raw_http.parse().unwrap();
        let tbl_http = doc_http["mcp_servers"]["fs"].as_table().unwrap();
        assert!(!tbl_http.contains_key("command"), "{raw_http}");
        assert!(!tbl_http.contains_key("args"), "{raw_http}");
        assert!(tbl_http.contains_key("url"), "{raw_http}");
        assert!(tbl_http.contains_key("http_headers"), "{raw_http}");

        let reloaded_http = adapter.list_entries().unwrap();
        let fs_http = reloaded_http.iter().find(|e| e.name == "fs").unwrap();
        assert_eq!(fs_http.transport, Transport::Http);
        assert_eq!(fs_http.command, None);
        assert_eq!(fs_http.args, None);
        assert_eq!(fs_http.url.as_deref(), Some("https://mcp.example.com/fs"));

        // Switch `fs` back to stdio while still carrying stale url/headers.
        let switched_stdio = McpEntry {
            name: "fs".into(),
            transport: Transport::Stdio,
            command: Some("node".into()),
            args: Some(vec!["server.js".into()]),
            url: Some("https://stale.example.com/mcp".into()),
            headers: Some(BTreeMap::from([("X-Stale".into(), "drop".into())])),
            env: None,
            extras: Default::default(),
        };
        adapter.upsert_entry(&switched_stdio).unwrap();

        let raw_stdio = adapter.read_raw().unwrap();
        let doc_stdio: DocumentMut = raw_stdio.parse().unwrap();
        let tbl_stdio = doc_stdio["mcp_servers"]["fs"].as_table().unwrap();
        assert!(tbl_stdio.contains_key("command"), "{raw_stdio}");
        assert!(tbl_stdio.contains_key("args"), "{raw_stdio}");
        assert!(!tbl_stdio.contains_key("url"), "{raw_stdio}");
        assert!(!tbl_stdio.contains_key("http_headers"), "{raw_stdio}");

        let reloaded_stdio = adapter.list_entries().unwrap();
        let fs_stdio = reloaded_stdio.iter().find(|e| e.name == "fs").unwrap();
        assert_eq!(fs_stdio.transport, Transport::Stdio);
        assert_eq!(fs_stdio.command.as_deref(), Some("node"));
        assert_eq!(fs_stdio.url, None);
        assert_eq!(fs_stdio.headers, None);
    }

    #[cfg(windows)]
    #[test]
    fn codex_upsert_and_replace_all_keep_config_when_read_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FIXTURE).unwrap();
        let _guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&path);
        let adapter = CodexAdapter::with_path(path.clone());
        let entry = McpEntry {
            name: "fresh".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = adapter
            .upsert_entry(&entry)
            .expect_err("unreadable config must not be rewritten");
        assert!(!err.is_not_found(), "{err}");
        let err2 = adapter
            .replace_all_entries(&[entry])
            .expect_err("unreadable config must not be replaced");
        assert!(!err2.is_not_found(), "{err2}");
        drop(_guard);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FIXTURE);
    }
}
