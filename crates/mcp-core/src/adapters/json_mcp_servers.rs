use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::adapters::jsonc;
use crate::domain::{McpEntry, Transport};
use crate::error::{AppError, AppResult};

const BASE_KNOWN_KEYS: &[&str] = &["command", "args", "headers", "env"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlKeyMode {
    UrlOnly,
    PreferUrlAcceptServerUrl,
    PreferServerUrlAcceptUrl,
    SplitHttpUrlAndSseUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonServerSchema {
    pub servers_path: &'static [&'static str],
    pub url_mode: UrlKeyMode,
    pub allowed_transports: &'static [Transport],
}

impl JsonServerSchema {
    pub const fn standard() -> Self {
        Self {
            servers_path: &["mcpServers"],
            url_mode: UrlKeyMode::UrlOnly,
            allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
        }
    }

    pub const fn zcode() -> Self {
        Self {
            servers_path: &["mcp", "servers"],
            url_mode: UrlKeyMode::UrlOnly,
            allowed_transports: &[Transport::Stdio, Transport::Sse, Transport::Http],
        }
    }

    pub fn skeleton(&self) -> String {
        let mut current = Value::Object(Map::new());
        for segment in self.servers_path.iter().rev() {
            let mut parent = Map::new();
            parent.insert((*segment).to_string(), current);
            current = Value::Object(parent);
        }
        current.to_string()
    }
}

pub fn parse_servers(raw: &str) -> AppResult<Vec<McpEntry>> {
    parse_servers_with(raw, &JsonServerSchema::standard())
}

pub fn upsert(raw: &str, entry: &McpEntry) -> AppResult<String> {
    upsert_with(raw, entry, &JsonServerSchema::standard())
}

pub fn remove(raw: &str, name: &str) -> AppResult<String> {
    remove_with(raw, name, &JsonServerSchema::standard())
}

pub fn parse_servers_with(raw: &str, schema: &JsonServerSchema) -> AppResult<Vec<McpEntry>> {
    let root: Value = jsonc::parse_value(raw)?;
    let Some(servers) = get_servers_map(&root, schema.servers_path)? else {
        return Ok(Vec::new());
    };

    let mut entries: Vec<McpEntry> = servers
        .iter()
        .map(|(name, value)| server_value_to_entry(name, value, schema.url_mode))
        .collect::<AppResult<_>>()?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

pub fn upsert_with(raw: &str, entry: &McpEntry, schema: &JsonServerSchema) -> AppResult<String> {
    validate_entry(entry, schema)?;
    let mut root = parse_root_or_empty(raw)?;
    let server_map = ensure_servers_map_mut(&mut root, schema.servers_path)?;
    let preserve_secondary =
        preserve_secondary_url_key(server_map.get(&entry.name), entry, schema.url_mode);
    server_map.insert(
        entry.name.clone(),
        entry_to_server_value(entry, schema.url_mode, preserve_secondary),
    );
    to_pretty_json(&root)
}

pub fn remove_with(raw: &str, name: &str, schema: &JsonServerSchema) -> AppResult<String> {
    let mut root: Value = jsonc::parse_value(raw)?;
    if let Some(server_map) = get_servers_map_mut(&mut root, schema.servers_path)? {
        server_map.remove(name);
    }
    to_pretty_json(&root)
}

pub fn replace_all_with(
    raw: &str,
    entries: &[McpEntry],
    schema: &JsonServerSchema,
) -> AppResult<String> {
    for entry in entries {
        validate_entry(entry, schema)?;
    }
    let mut root = parse_root_or_empty(raw)?;
    let server_map = ensure_servers_map_mut(&mut root, schema.servers_path)?;
    server_map.clear();
    for entry in entries {
        server_map.insert(
            entry.name.clone(),
            entry_to_server_value(entry, schema.url_mode, false),
        );
    }
    to_pretty_json(&root)
}

pub fn to_pretty_json(value: &Value) -> AppResult<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

fn parse_root_or_empty(raw: &str) -> AppResult<Value> {
    if raw.trim().is_empty() {
        Ok(Value::Object(Map::new()))
    } else {
        jsonc::parse_value(raw)
    }
}

fn validate_entry(entry: &McpEntry, schema: &JsonServerSchema) -> AppResult<()> {
    if !schema.allowed_transports.contains(&entry.transport) {
        return Err(AppError::Message(format!(
            "unsafe mapping: transport `{}` is not supported by this format",
            transport_label(entry.transport)
        )));
    }
    Ok(())
}

fn transport_label(transport: Transport) -> &'static str {
    match transport {
        Transport::Stdio => "stdio",
        Transport::Sse => "sse",
        Transport::Http => "http",
        Transport::Other => "other",
    }
}

fn get_servers_map<'a>(
    root: &'a Value,
    path: &[&str],
) -> AppResult<Option<&'a Map<String, Value>>> {
    if path.is_empty() {
        return Err(AppError::Message("servers_path must not be empty".into()));
    }
    let mut current = root;
    for segment in path {
        let Some(obj) = current.as_object() else {
            return Err(AppError::Message("root must be a JSON object".into()));
        };
        let Some(next) = obj.get(*segment) else {
            return Ok(None);
        };
        if !next.is_object() {
            return Err(AppError::Message(format!("`{segment}` must be an object")));
        }
        current = next;
    }
    Ok(current.as_object())
}

fn get_servers_map_mut<'a>(
    root: &'a mut Value,
    path: &[&str],
) -> AppResult<Option<&'a mut Map<String, Value>>> {
    if path.is_empty() {
        return Err(AppError::Message("servers_path must not be empty".into()));
    }
    if !root.is_object() {
        return Err(AppError::Message("root must be a JSON object".into()));
    }
    let mut current = root;
    for segment in path {
        let obj = current
            .as_object_mut()
            .ok_or_else(|| AppError::Message(format!("`{segment}` must be an object")))?;
        if !obj.contains_key(*segment) {
            return Ok(None);
        }
        let next = obj.get_mut(*segment).expect("key checked");
        if !next.is_object() {
            return Err(AppError::Message(format!("`{segment}` must be an object")));
        }
        current = next;
    }
    Ok(current.as_object_mut())
}

fn ensure_servers_map_mut<'a>(
    root: &'a mut Value,
    path: &[&str],
) -> AppResult<&'a mut Map<String, Value>> {
    if path.is_empty() {
        return Err(AppError::Message("servers_path must not be empty".into()));
    }
    if !root.is_object() {
        return Err(AppError::Message("root must be a JSON object".into()));
    }
    let mut current = root;
    for segment in path {
        let obj = current
            .as_object_mut()
            .ok_or_else(|| AppError::Message(format!("`{segment}` must be an object")))?;
        let next = obj
            .entry((*segment).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !next.is_object() {
            return Err(AppError::Message(format!("`{segment}` must be an object")));
        }
        current = next;
    }
    current
        .as_object_mut()
        .ok_or_else(|| AppError::Message("servers target must be an object".into()))
}

fn is_url_key_for_mode(key: &str, mode: UrlKeyMode) -> bool {
    match mode {
        UrlKeyMode::UrlOnly => key == "url",
        UrlKeyMode::PreferUrlAcceptServerUrl | UrlKeyMode::PreferServerUrlAcceptUrl => {
            matches!(key, "url" | "serverUrl")
        }
        UrlKeyMode::SplitHttpUrlAndSseUrl => matches!(key, "url" | "httpUrl"),
    }
}

fn read_url_for_mode(obj: &Map<String, Value>, mode: UrlKeyMode) -> AppResult<Option<String>> {
    let read_opt = |key: &str| {
        obj.get(key)
            .map(string_field)
            .transpose()
            .map(Option::flatten)
    };
    match mode {
        UrlKeyMode::UrlOnly => read_opt("url"),
        UrlKeyMode::PreferUrlAcceptServerUrl => match read_opt("url")? {
            Some(url) => Ok(Some(url)),
            None => read_opt("serverUrl"),
        },
        UrlKeyMode::PreferServerUrlAcceptUrl => match read_opt("serverUrl")? {
            Some(url) => Ok(Some(url)),
            None => read_opt("url"),
        },
        UrlKeyMode::SplitHttpUrlAndSseUrl => match read_opt("httpUrl")? {
            Some(url) => Ok(Some(url)),
            None => read_opt("url"),
        },
    }
}

fn preserve_secondary_url_key(
    existing: Option<&Value>,
    entry: &McpEntry,
    mode: UrlKeyMode,
) -> bool {
    let (primary, secondary) = match mode {
        UrlKeyMode::PreferUrlAcceptServerUrl => ("url", "serverUrl"),
        UrlKeyMode::PreferServerUrlAcceptUrl => ("serverUrl", "url"),
        UrlKeyMode::UrlOnly | UrlKeyMode::SplitHttpUrlAndSseUrl => return false,
    };
    let Some(obj) = existing.and_then(Value::as_object) else {
        return false;
    };
    let has_primary = obj.get(primary).and_then(Value::as_str).is_some();
    let has_secondary = obj.get(secondary).and_then(Value::as_str).is_some();
    if has_primary || !has_secondary || entry.url.is_none() {
        return false;
    }
    let existing_command = obj
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let existing_url = obj
        .get(secondary)
        .and_then(Value::as_str)
        .map(str::to_owned);
    infer_transport(obj, existing_command.as_ref(), existing_url.as_ref(), mode) == entry.transport
}

fn write_url_for_mode(
    obj: &mut Map<String, Value>,
    entry: &McpEntry,
    mode: UrlKeyMode,
    preserve_secondary: bool,
) {
    match mode {
        UrlKeyMode::UrlOnly => {
            if let Some(url) = &entry.url {
                obj.insert("url".into(), Value::String(url.clone()));
            } else {
                obj.remove("url");
            }
        }
        UrlKeyMode::PreferUrlAcceptServerUrl | UrlKeyMode::PreferServerUrlAcceptUrl => {
            let (primary, secondary) = if mode == UrlKeyMode::PreferUrlAcceptServerUrl {
                ("url", "serverUrl")
            } else {
                ("serverUrl", "url")
            };
            let (keep, drop_key) = if preserve_secondary {
                (secondary, primary)
            } else {
                (primary, secondary)
            };
            obj.remove(drop_key);
            if let Some(url) = &entry.url {
                obj.insert(keep.into(), Value::String(url.clone()));
            } else {
                obj.remove(keep);
            }
        }
        UrlKeyMode::SplitHttpUrlAndSseUrl => {
            obj.remove("url");
            obj.remove("httpUrl");
            if let Some(url) = &entry.url {
                let key = if entry.transport == Transport::Http {
                    "httpUrl"
                } else {
                    "url"
                };
                obj.insert(key.into(), Value::String(url.clone()));
            }
        }
    }
}

fn server_value_to_entry(name: &str, value: &Value, url_mode: UrlKeyMode) -> AppResult<McpEntry> {
    let obj = value
        .as_object()
        .ok_or_else(|| AppError::Message(format!("server `{name}` must be a JSON object")))?;

    let command = obj.get("command").map(string_field).transpose()?.flatten();
    let url = read_url_for_mode(obj, url_mode)?;
    let args = match obj.get("args") {
        Some(v) => Some(args_field(v)?),
        None => None,
    };
    let headers = match obj.get("headers") {
        Some(v) => Some(string_map_field(v, "headers")?),
        None => None,
    };
    let env = match obj.get("env") {
        Some(v) => Some(string_map_field(v, "env")?),
        None => None,
    };

    let transport = infer_transport(obj, command.as_ref(), url.as_ref(), url_mode);

    let mut extras = Map::new();
    for (key, val) in obj {
        if !BASE_KNOWN_KEYS.contains(&key.as_str()) && !is_url_key_for_mode(key, url_mode) {
            extras.insert(key.clone(), val.clone());
        }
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

fn entry_to_server_value(
    entry: &McpEntry,
    url_mode: UrlKeyMode,
    preserve_secondary: bool,
) -> Value {
    let mut obj = entry.extras.clone();
    obj.remove("headers");
    if let Some(command) = &entry.command {
        obj.insert("command".into(), Value::String(command.clone()));
    }
    if let Some(args) = &entry.args {
        obj.insert(
            "args".into(),
            Value::Array(args.iter().cloned().map(Value::String).collect()),
        );
    }
    write_url_for_mode(&mut obj, entry, url_mode, preserve_secondary);
    normalize_transport_keys(&mut obj, entry.transport, url_mode);
    if let Some(headers) = &entry.headers {
        let headers_map: Map<String, Value> = headers
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        obj.insert("headers".into(), Value::Object(headers_map));
    }
    if let Some(env) = &entry.env {
        let env_map: Map<String, Value> = env
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        obj.insert("env".into(), Value::Object(env_map));
    }
    Value::Object(obj)
}

fn parse_transport_str(raw: &str) -> Option<Transport> {
    match raw.to_ascii_lowercase().as_str() {
        "sse" => Some(Transport::Sse),
        "http" | "streamable-http" => Some(Transport::Http),
        "stdio" => Some(Transport::Stdio),
        _ => None,
    }
}

fn normalize_transport_keys(
    obj: &mut Map<String, Value>,
    transport: Transport,
    url_mode: UrlKeyMode,
) {
    if url_mode == UrlKeyMode::SplitHttpUrlAndSseUrl {
        obj.remove("type");
        obj.remove("transport");
        return;
    }

    match transport {
        Transport::Sse => {
            let type_is_sse = obj
                .get("type")
                .and_then(Value::as_str)
                .and_then(parse_transport_str)
                == Some(Transport::Sse);
            let transport_is_sse = obj
                .get("transport")
                .and_then(Value::as_str)
                .and_then(parse_transport_str)
                == Some(Transport::Sse);
            if !type_is_sse && (obj.contains_key("type") || !transport_is_sse) {
                obj.insert("type".into(), Value::String("sse".into()));
            }
            if obj.contains_key("transport") && !transport_is_sse {
                obj.remove("transport");
            }
        }
        Transport::Http => {
            for key in ["type", "transport"] {
                if obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(parse_transport_str)
                    .is_some_and(|t| matches!(t, Transport::Sse | Transport::Stdio))
                {
                    obj.remove(key);
                }
            }
        }
        Transport::Stdio => {
            for key in ["type", "transport"] {
                if obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(parse_transport_str)
                    .is_some_and(|t| matches!(t, Transport::Sse | Transport::Http))
                {
                    obj.remove(key);
                }
            }
        }
        Transport::Other => {}
    }
}

fn infer_transport(
    obj: &Map<String, Value>,
    command: Option<&String>,
    url: Option<&String>,
    url_mode: UrlKeyMode,
) -> Transport {
    if command.is_some() {
        return Transport::Stdio;
    }
    if url_mode == UrlKeyMode::SplitHttpUrlAndSseUrl {
        if obj.get("httpUrl").and_then(Value::as_str).is_some() {
            return Transport::Http;
        }
        if obj.get("url").and_then(Value::as_str).is_some() {
            return Transport::Sse;
        }
    }
    if let Some(kind) = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(|v| v.as_str())
        && let Some(transport) = parse_transport_str(kind)
    {
        return transport;
    }
    if url.is_some() {
        return Transport::Http;
    }
    Transport::Other
}

fn string_field(value: &Value) -> AppResult<Option<String>> {
    match value {
        Value::String(s) => Ok(Some(s.clone())),
        Value::Null => Ok(None),
        _ => Err(AppError::Message("expected a string".into())),
    }
}

fn args_field(value: &Value) -> AppResult<Vec<String>> {
    let Some(arr) = value.as_array() else {
        return Err(AppError::Message("`args` must be an array".into()));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Value::String(s) = item else {
            return Err(AppError::Message("`args` entries must be strings".into()));
        };
        out.push(s.clone());
    }
    Ok(out)
}

fn string_map_field(value: &Value, field: &str) -> AppResult<BTreeMap<String, String>> {
    let Some(map) = value.as_object() else {
        return Err(AppError::Message(format!("`{field}` must be an object")));
    };
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let Value::String(s) = v else {
            return Err(AppError::Message(format!(
                "`{field}` values must be strings"
            )));
        };
        out.insert(k.clone(), s.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn parse_servers_from_fixture_shape() {
        let raw = r#"{
          "mcpServers": {
            "memory": {
              "command": "npx",
              "args": ["-y", "pkg"],
              "env": { "FOO": "bar" }
            }
          }
        }"#;
        let entries = parse_servers(raw).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "memory");
        assert_eq!(entries[0].transport, Transport::Stdio);
        assert_eq!(entries[0].command.as_deref(), Some("npx"));
    }

    #[test]
    fn type_and_transport_preserved_through_parse_upsert_roundtrip() {
        let raw = r#"{
          "mcpServers": {
            "remote": {
              "url": "http://localhost:3000/sse",
              "type": "sse",
              "transport": "sse"
            }
          }
        }"#;
        let entries = parse_servers(raw).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].transport, Transport::Sse);
        assert_eq!(
            entries[0].extras.get("type").and_then(|v| v.as_str()),
            Some("sse")
        );
        assert_eq!(
            entries[0].extras.get("transport").and_then(|v| v.as_str()),
            Some("sse")
        );

        let updated = upsert(raw, &entries[0]).unwrap();
        let root: Value = serde_json::from_str(&updated).unwrap();
        let server = root["mcpServers"]["remote"].as_object().unwrap();
        assert_eq!(server.get("type").and_then(|v| v.as_str()), Some("sse"));
        assert_eq!(
            server.get("transport").and_then(|v| v.as_str()),
            Some("sse")
        );
        assert_eq!(
            server.get("url").and_then(|v| v.as_str()),
            Some("http://localhost:3000/sse")
        );
    }

    #[test]
    fn json_servers_roundtrips_headers_and_replace_all_preserves_siblings() {
        let raw = r#"{"theme":"dark","mcpServers":{"old":{"command":"a"}}}"#;
        let entry = McpEntry {
            name: "remote".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://mcp.example.com/mcp".into()),
            headers: Some(BTreeMap::from([(
                "Authorization".into(),
                "Bearer x".into(),
            )])),
            env: None,
            extras: Default::default(),
        };
        let updated = replace_all_with(raw, &[entry], &JsonServerSchema::standard()).unwrap();
        let root: serde_json::Value = serde_json::from_str(&updated).unwrap();
        assert_eq!(root["theme"], "dark");
        assert!(root["mcpServers"].get("old").is_none());
        assert_eq!(
            root["mcpServers"]["remote"]["headers"]["Authorization"],
            "Bearer x"
        );

        let parsed = parse_servers_with(&updated, &JsonServerSchema::standard()).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(!parsed[0].extras.contains_key("headers"));
        assert_eq!(
            parsed[0].headers.as_ref().unwrap()["Authorization"],
            "Bearer x"
        );
    }

    #[test]
    fn url_key_modes_read_write_and_normalize_stale_keys() {
        // PreferUrlAcceptServerUrl
        let prefer_url = JsonServerSchema {
            servers_path: &["mcpServers"],
            url_mode: UrlKeyMode::PreferUrlAcceptServerUrl,
            allowed_transports: &[Transport::Stdio, Transport::Http],
        };
        let legacy = r#"{"mcpServers":{"ag":{"serverUrl":"https://a.example/mcp"}}}"#;
        let entries = parse_servers_with(legacy, &prefer_url).unwrap();
        assert_eq!(entries[0].url.as_deref(), Some("https://a.example/mcp"));
        assert_eq!(entries[0].transport, Transport::Http);
        assert!(!entries[0].extras.contains_key("serverUrl"));
        let saved = upsert_with(legacy, &entries[0], &prefer_url).unwrap();
        let root: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            root["mcpServers"]["ag"]["serverUrl"],
            Value::String("https://a.example/mcp".into())
        );
        assert!(root["mcpServers"]["ag"].get("url").is_none());

        let new_ag = McpEntry {
            name: "fresh".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://fresh.example/mcp".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let saved_new = upsert_with(legacy, &new_ag, &prefer_url).unwrap();
        let root_new: Value = serde_json::from_str(&saved_new).unwrap();
        assert_eq!(
            root_new["mcpServers"]["fresh"]["url"],
            Value::String("https://fresh.example/mcp".into())
        );
        assert!(root_new["mcpServers"]["fresh"].get("serverUrl").is_none());

        let both_ag = r#"{"mcpServers":{"ag":{"url":"https://a.example/new","serverUrl":"https://a.example/old"}}}"#;
        let both_entries = parse_servers_with(both_ag, &prefer_url).unwrap();
        let saved_both = upsert_with(both_ag, &both_entries[0], &prefer_url).unwrap();
        let root_both: Value = serde_json::from_str(&saved_both).unwrap();
        assert_eq!(
            root_both["mcpServers"]["ag"]["url"],
            Value::String("https://a.example/new".into())
        );
        assert!(root_both["mcpServers"]["ag"].get("serverUrl").is_none());

        // PreferServerUrlAcceptUrl
        let prefer_server_url = JsonServerSchema {
            servers_path: &["mcpServers"],
            url_mode: UrlKeyMode::PreferServerUrlAcceptUrl,
            allowed_transports: &[Transport::Stdio, Transport::Http, Transport::Sse],
        };
        let ws_raw = r#"{"mcpServers":{"ws":{"url":"https://b.example/mcp"}}}"#;
        let entries = parse_servers_with(ws_raw, &prefer_server_url).unwrap();
        assert_eq!(entries[0].url.as_deref(), Some("https://b.example/mcp"));
        assert!(!entries[0].extras.contains_key("url"));
        let saved = upsert_with(ws_raw, &entries[0], &prefer_server_url).unwrap();
        let root: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            root["mcpServers"]["ws"]["url"],
            Value::String("https://b.example/mcp".into())
        );
        assert!(root["mcpServers"]["ws"].get("serverUrl").is_none());

        let mut changed_transport = entries[0].clone();
        changed_transport.transport = Transport::Sse;
        let saved_changed = upsert_with(ws_raw, &changed_transport, &prefer_server_url).unwrap();
        let root_changed: Value = serde_json::from_str(&saved_changed).unwrap();
        assert_eq!(
            root_changed["mcpServers"]["ws"]["serverUrl"],
            Value::String("https://b.example/mcp".into())
        );
        assert!(root_changed["mcpServers"]["ws"].get("url").is_none());

        let new_ws = McpEntry {
            name: "fresh".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://ws-fresh.example/mcp".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let saved_ws_new = upsert_with(ws_raw, &new_ws, &prefer_server_url).unwrap();
        let root_ws_new: Value = serde_json::from_str(&saved_ws_new).unwrap();
        assert_eq!(
            root_ws_new["mcpServers"]["fresh"]["serverUrl"],
            Value::String("https://ws-fresh.example/mcp".into())
        );
        assert!(root_ws_new["mcpServers"]["fresh"].get("url").is_none());

        let both_ws = r#"{"mcpServers":{"ws":{"url":"https://b.example/old","serverUrl":"https://b.example/new"}}}"#;
        let both_ws_entries = parse_servers_with(both_ws, &prefer_server_url).unwrap();
        let saved_both_ws = upsert_with(both_ws, &both_ws_entries[0], &prefer_server_url).unwrap();
        let root_both_ws: Value = serde_json::from_str(&saved_both_ws).unwrap();
        assert_eq!(
            root_both_ws["mcpServers"]["ws"]["serverUrl"],
            Value::String("https://b.example/new".into())
        );
        assert!(root_both_ws["mcpServers"]["ws"].get("url").is_none());

        // SplitHttpUrlAndSseUrl
        let split = JsonServerSchema {
            servers_path: &["mcpServers"],
            url_mode: UrlKeyMode::SplitHttpUrlAndSseUrl,
            allowed_transports: &[Transport::Stdio, Transport::Http, Transport::Sse],
        };
        let gem_raw = r#"{"mcpServers":{"h":{"httpUrl":"https://g.example/http"},"s":{"url":"https://g.example/sse"}}}"#;
        let entries = parse_servers_with(gem_raw, &split).unwrap();
        let http = entries.iter().find(|e| e.name == "h").unwrap();
        let sse = entries.iter().find(|e| e.name == "s").unwrap();
        assert_eq!(http.transport, Transport::Http);
        assert_eq!(http.url.as_deref(), Some("https://g.example/http"));
        assert!(!http.extras.contains_key("httpUrl"));
        assert_eq!(sse.transport, Transport::Sse);
        assert_eq!(sse.url.as_deref(), Some("https://g.example/sse"));
        assert!(!sse.extras.contains_key("url"));
        let saved = replace_all_with(gem_raw, &entries, &split).unwrap();
        let root: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(root["mcpServers"]["h"]["httpUrl"], "https://g.example/http");
        assert!(root["mcpServers"]["h"].get("url").is_none());
        assert_eq!(root["mcpServers"]["s"]["url"], "https://g.example/sse");
        assert!(root["mcpServers"]["s"].get("httpUrl").is_none());
    }

    #[test]
    fn disallowed_transport_returns_unsafe_mapping() {
        let stdio_only = JsonServerSchema {
            servers_path: &["mcpServers"],
            url_mode: UrlKeyMode::UrlOnly,
            allowed_transports: &[Transport::Stdio],
        };
        let sse = McpEntry {
            name: "s".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://example.com/sse".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };
        let err = upsert_with("{}", &sse, &stdio_only).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping:"), "{err}");
        let err = replace_all_with("{}", &[sse], &stdio_only).unwrap_err();
        assert!(err.to_string().contains("unsafe mapping:"), "{err}");
    }

    #[test]
    fn sse_and_transport_changes_roundtrip_across_all_json_adapters() {
        use crate::adapters::AgentAdapter;
        use crate::adapters::claude_code::ClaudeCodeAdapter;
        use crate::adapters::cursor::CursorAdapter;
        use crate::adapters::gemini_cli::GeminiCliAdapter;
        use crate::adapters::qoder::QoderAdapter;
        use crate::adapters::template_format::TemplateAdapter;
        use crate::adapters::vscode::VscodeAdapter;
        use crate::adapters::windsurf::WindsurfAdapter;
        use crate::adapters::zcode::ZcodeAdapter;
        use crate::template_store;

        let dir = tempfile::tempdir().unwrap();
        let data_root = tempfile::tempdir().unwrap();
        let tpl = template_store::create_template(data_root.path(), "SseTpl").unwrap();

        let adapters: Vec<Box<dyn AgentAdapter>> = vec![
            Box::new(CursorAdapter::with_path(dir.path().join("cursor.json"))),
            Box::new(ClaudeCodeAdapter::with_path(dir.path().join("claude.json"))),
            Box::new(VscodeAdapter::with_path(dir.path().join("vscode.json"))),
            Box::new(WindsurfAdapter::with_path(dir.path().join("windsurf.json"))),
            Box::new(GeminiCliAdapter::with_path(dir.path().join("gemini.json"))),
            Box::new(ZcodeAdapter::with_path(dir.path().join("zcode.json"))),
            Box::new(QoderAdapter::with_path(dir.path().join("qoder.json"))),
            Box::new(TemplateAdapter::new(data_root.path().to_path_buf(), tpl.id)),
        ];

        let sse = McpEntry {
            name: "events".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://mcp.example.com/sse".into()),
            headers: None,
            env: None,
            extras: Default::default(),
        };

        for adapter in &adapters {
            adapter.upsert_entry(&sse).unwrap();
            let listed = adapter.list_entries().unwrap();
            assert_eq!(listed.len(), 1, "adapter={}", adapter.id());
            assert_eq!(
                listed[0].transport,
                Transport::Sse,
                "adapter={}",
                adapter.id()
            );

            adapter
                .replace_all_entries(std::slice::from_ref(&sse))
                .unwrap();
            let replaced = adapter.list_entries().unwrap();
            assert_eq!(
                replaced[0].transport,
                Transport::Sse,
                "adapter={}",
                adapter.id()
            );
        }

        // Switching SSE -> HTTP clears conflicting `type: "sse"` and removes stale `url` on UrlOnly.
        let std_schema = JsonServerSchema::standard();
        let raw_sse = r#"{"mcpServers":{"srv":{"url":"https://a.example/sse","type":"sse"}}}"#;
        let http = McpEntry {
            name: "srv".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some("https://a.example/mcp".into()),
            headers: None,
            env: None,
            extras: Map::from_iter([("type".into(), Value::String("sse".into()))]),
        };
        let saved_http = upsert_with(raw_sse, &http, &std_schema).unwrap();
        let parsed_http = parse_servers_with(&saved_http, &std_schema).unwrap();
        assert_eq!(parsed_http[0].transport, Transport::Http);

        let stdio = McpEntry {
            name: "srv".into(),
            transport: Transport::Stdio,
            command: Some("npx".into()),
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::from_iter([
                ("type".into(), Value::String("sse".into())),
                ("transport".into(), Value::String("http".into())),
            ]),
        };
        let saved_stdio = upsert_with(raw_sse, &stdio, &std_schema).unwrap();
        let root_stdio: Value = serde_json::from_str(&saved_stdio).unwrap();
        assert!(root_stdio["mcpServers"]["srv"].get("url").is_none());
        assert!(root_stdio["mcpServers"]["srv"].get("type").is_none());
        assert!(root_stdio["mcpServers"]["srv"].get("transport").is_none());

        // Conflicting type="http" + transport="sse" normalizes to SSE cleanly.
        let conflict_sse = McpEntry {
            name: "srv".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some("https://a.example/sse".into()),
            headers: None,
            env: None,
            extras: Map::from_iter([
                ("type".into(), Value::String("http".into())),
                ("transport".into(), Value::String("sse".into())),
            ]),
        };
        let saved_conflict = upsert_with("{}", &conflict_sse, &std_schema).unwrap();
        let parsed_conflict = parse_servers_with(&saved_conflict, &std_schema).unwrap();
        assert_eq!(parsed_conflict[0].transport, Transport::Sse);
    }
}
