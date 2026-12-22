use std::io::{BufRead, ErrorKind};

use serde_json::{Value, json};

use crate::runtime_ops::{DiscoveredItem, DiscoveredTool, ProbeResult, ProbeStatus};

pub(crate) const PROTOCOL_VERSION: &str = "2025-03-26";
pub(crate) const STDERR_MAX_BYTES: usize = 65_536;
pub(crate) const HTTP_ERROR_BODY_MAX_BYTES: usize = 4_096;
pub(crate) const MAX_JSON_BODY_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const INIT_REQUEST_ID: u64 = 1;
pub(crate) const TOOLS_LIST_REQUEST_ID: u64 = 2;
pub(crate) const RESOURCES_LIST_REQUEST_ID: u64 = 3;
pub(crate) const PROMPTS_LIST_REQUEST_ID: u64 = 4;
pub(crate) const METHOD_NOT_FOUND_CODE: i64 = -32601;

const TRUNCATION_NOTICE: &str = "\n...[truncated at 64 KiB]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InitializeInfo {
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools_explicit: bool,
    pub tools_disabled: bool,
    pub capabilities_empty: bool,
    pub has_resources: bool,
    pub has_prompts: bool,
}

impl InitializeInfo {
    pub(crate) fn should_list_tools(&self) -> bool {
        self.tools_explicit || (self.capabilities_empty && !self.tools_disabled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RpcError {
    pub code: Option<i64>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub event: String,
    pub data: String,
}

pub(crate) enum TransportError {
    TimedOut,
    Failed {
        http_status: Option<u16>,
        message: String,
    },
}

impl TransportError {
    pub(crate) fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            http_status: None,
            message: message.into(),
        }
    }

    pub(crate) fn http_failed(status: u16, message: impl Into<String>) -> Self {
        Self::Failed {
            http_status: Some(status),
            message: message.into(),
        }
    }
}

pub(crate) struct HandshakeOutcome {
    pub info: InitializeInfo,
    pub tools: Vec<DiscoveredTool>,
    pub resources: Vec<DiscoveredItem>,
    pub prompts: Vec<DiscoveredItem>,
}

pub(crate) trait RpcSession {
    fn request(&mut self, payload: &Value, id: u64) -> Result<Value, TransportError>;
    fn notify(&mut self, payload: &Value) -> Result<(), TransportError>;
}

pub(crate) fn initialize_request(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "mcp-manager",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    })
}

pub(crate) fn initialized_notification() -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    })
}

pub(crate) fn list_request(id: u64, method: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method
    })
}

pub(crate) fn response_id(val: &Value) -> Option<u64> {
    if val.get("method").is_some() {
        return None;
    }
    if val.get("result").is_none() && val.get("error").is_none() {
        return None;
    }
    val.get("id").and_then(Value::as_u64)
}

pub(crate) fn extract_rpc_result(val: &Value) -> Result<&Value, RpcError> {
    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
        let code = err.get("code").and_then(Value::as_i64);
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| err.to_string());
        return Err(RpcError { code, message });
    }
    val.get("result").ok_or_else(|| RpcError {
        code: None,
        message: "Missing JSON-RPC result and error fields".into(),
    })
}

pub(crate) fn parse_initialize(result: &Value) -> InitializeInfo {
    let protocol_version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let server_info = result.get("serverInfo");
    let server_name = server_info
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let server_version = server_info
        .and_then(|s| s.get("version"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (tools_explicit, tools_disabled, capabilities_empty, has_resources, has_prompts) =
        match result.get("capabilities").and_then(Value::as_object) {
            Some(caps) => {
                let (tools_explicit, tools_disabled) = match caps.get("tools") {
                    Some(Value::Bool(false)) | Some(Value::Null) => (false, true),
                    Some(_) => (true, false),
                    None => (false, false),
                };
                let has_resources = matches!(
                    caps.get("resources"),
                    Some(v) if !v.is_null() && !matches!(v, Value::Bool(false))
                );
                let has_prompts = matches!(
                    caps.get("prompts"),
                    Some(v) if !v.is_null() && !matches!(v, Value::Bool(false))
                );
                (
                    tools_explicit,
                    tools_disabled,
                    caps.is_empty(),
                    has_resources,
                    has_prompts,
                )
            }
            None => (false, false, true, false, false),
        };

    InitializeInfo {
        protocol_version,
        server_name,
        server_version,
        tools_explicit,
        tools_disabled,
        capabilities_empty,
        has_resources,
        has_prompts,
    }
}

pub(crate) fn parse_tools(result: &Value) -> Vec<DiscoveredTool> {
    let Some(items) = result.get("tools").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let schema = item.get("inputSchema").or_else(|| item.get("input_schema"));
            let required_params = schema
                .and_then(|s| s.get("required"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let all_params = schema
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default();
            Some(DiscoveredTool {
                name,
                description,
                required_params,
                all_params,
            })
        })
        .collect()
}

pub(crate) fn parse_items(result: &Value, key: &str) -> Vec<DiscoveredItem> {
    let Some(items) = result.get(key).and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    if key == "resources" {
                        item.get("uri").and_then(Value::as_str)
                    } else {
                        None
                    }
                })?
                .to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            Some(DiscoveredItem { name, description })
        })
        .collect()
}

pub(crate) fn run_handshake<S: RpcSession>(
    session: &mut S,
) -> Result<HandshakeOutcome, TransportError> {
    let init_resp = session.request(&initialize_request(INIT_REQUEST_ID), INIT_REQUEST_ID)?;
    let init_result = extract_rpc_result(&init_resp)
        .map_err(|e| TransportError::failed(format!("initialize failed: {}", e.message)))?;
    let info = parse_initialize(init_result);

    session.notify(&initialized_notification())?;

    let tools = if info.should_list_tools() {
        match list_call(session, TOOLS_LIST_REQUEST_ID, "tools/list")? {
            Some(val) => parse_tools(&val),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let resources = if info.has_resources {
        match list_call(session, RESOURCES_LIST_REQUEST_ID, "resources/list")? {
            Some(val) => parse_items(&val, "resources"),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let prompts = if info.has_prompts {
        match list_call(session, PROMPTS_LIST_REQUEST_ID, "prompts/list")? {
            Some(val) => parse_items(&val, "prompts"),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    Ok(HandshakeOutcome {
        info,
        tools,
        resources,
        prompts,
    })
}

fn list_call<S: RpcSession>(
    session: &mut S,
    id: u64,
    method: &str,
) -> Result<Option<Value>, TransportError> {
    let resp = session.request(&list_request(id, method), id)?;
    match extract_rpc_result(&resp) {
        Ok(result) => Ok(Some(result.clone())),
        Err(err) if err.code == Some(METHOD_NOT_FOUND_CODE) => Ok(None),
        Err(err) => Err(TransportError::failed(format!(
            "{method} failed: {}",
            err.message
        ))),
    }
}

pub(crate) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            return Ok(total);
        }
        let (consumed, found_newline) = match available.iter().position(|&b| b == b'\n') {
            Some(idx) => (idx + 1, true),
            None => (available.len(), false),
        };
        let new_total = total.checked_add(consumed).ok_or_else(|| {
            std::io::Error::new(
                ErrorKind::InvalidData,
                format!("Line exceeded {max_bytes} byte limit"),
            )
        })?;
        if new_total > max_bytes {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                format!("Line exceeded {max_bytes} byte limit"),
            ));
        }
        buf.extend_from_slice(&available[..consumed]);
        reader.consume(consumed);
        total = new_total;
        if found_newline {
            return Ok(total);
        }
    }
}

pub(crate) fn finalize_result(
    entry_name: &str,
    outcome: Result<HandshakeOutcome, TransportError>,
    latency_ms: u64,
    stderr_log: String,
) -> ProbeResult {
    match outcome {
        Ok(ok) => ProbeResult {
            entry_name: entry_name.to_string(),
            status: ProbeStatus::Connected,
            latency_ms,
            protocol_version: ok.info.protocol_version,
            server_name: ok.info.server_name,
            server_version: ok.info.server_version,
            tools: ok.tools,
            resources: ok.resources,
            prompts: ok.prompts,
            http_status: None,
            error_summary: None,
            stderr_log,
        },
        Err(TransportError::TimedOut) => ProbeResult {
            entry_name: entry_name.to_string(),
            status: ProbeStatus::TimedOut,
            latency_ms,
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            http_status: None,
            error_summary: Some("Probe timed out".into()),
            stderr_log,
        },
        Err(TransportError::Failed {
            http_status,
            message,
        }) => ProbeResult {
            entry_name: entry_name.to_string(),
            status: ProbeStatus::Failed,
            latency_ms,
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            http_status,
            error_summary: Some(message),
            stderr_log,
        },
    }
}

pub(crate) struct SseParser {
    event: String,
    data_lines: Vec<String>,
    has_data: bool,
    data_bytes: usize,
    max_data_bytes: usize,
}

impl SseParser {
    pub(crate) fn new() -> Self {
        Self::with_max_bytes(MAX_JSON_BODY_BYTES)
    }

    pub(crate) fn with_max_bytes(max_data_bytes: usize) -> Self {
        Self {
            event: String::new(),
            data_lines: Vec::new(),
            has_data: false,
            data_bytes: 0,
            max_data_bytes,
        }
    }

    pub(crate) fn feed_line(&mut self, raw_line: &str) -> Result<Option<SseEvent>, String> {
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
        if line.is_empty() {
            return Ok(self.flush());
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                let added = value.len() + usize::from(self.has_data);
                let next_bytes = self.data_bytes.saturating_add(added);
                if next_bytes > self.max_data_bytes {
                    self.event.clear();
                    self.data_lines.clear();
                    self.has_data = false;
                    self.data_bytes = 0;
                    return Err(format!(
                        "SSE event data exceeded {} byte limit",
                        self.max_data_bytes
                    ));
                }
                self.data_bytes = next_bytes;
                self.data_lines.push(value.to_string());
                self.has_data = true;
            }
            _ => {}
        }
        Ok(None)
    }

    pub(crate) fn flush(&mut self) -> Option<SseEvent> {
        if !self.has_data {
            self.event.clear();
            self.data_bytes = 0;
            return None;
        }
        let event = if self.event.is_empty() {
            "message".to_string()
        } else {
            std::mem::take(&mut self.event)
        };
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        self.has_data = false;
        self.data_bytes = 0;
        Some(SseEvent { event, data })
    }
}

pub(crate) fn resolve_endpoint_url(base_url: &str, endpoint: &str) -> Result<String, String> {
    let ep = endpoint.trim();
    if ep.is_empty() {
        return Err("SSE endpoint event was empty".into());
    }
    if ep.starts_with("http://") || ep.starts_with("https://") {
        return Ok(ep.to_string());
    }
    let (scheme, rest) = base_url
        .split_once("://")
        .ok_or_else(|| format!("Invalid base URL '{base_url}'"))?;
    if scheme != "http" && scheme != "https" {
        return Err(format!("Unsupported URL scheme '{scheme}'"));
    }
    if ep.starts_with("//") {
        return Ok(format!("{scheme}:{ep}"));
    }

    let before_fragment = rest.split('#').next().unwrap_or(rest);
    let before_query = before_fragment.split('?').next().unwrap_or(before_fragment);
    let (authority, base_path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, "/"),
    };
    if authority.is_empty() {
        return Err(format!("Invalid base URL authority in '{base_url}'"));
    }
    let origin = format!("{scheme}://{authority}");

    if ep.starts_with('/') {
        return Ok(format!("{origin}{ep}"));
    }
    if ep.starts_with('?') {
        return Ok(format!("{origin}{base_path}{ep}"));
    }

    let (ep_path, ep_query) = match ep.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (ep, None),
    };
    let parent_dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    let joined = format!("{parent_dir}{ep_path}");
    let normalized = normalize_path(&joined);
    match ep_query {
        Some(q) => Ok(format!("{origin}{normalized}?{q}")),
        None => Ok(format!("{origin}{normalized}")),
    }
}

fn normalize_path(path: &str) -> String {
    let mut segments = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let trailing_slash = path.ends_with('/') && !segments.is_empty();
    let mut out = format!("/{}", segments.join("/"));
    if trailing_slash {
        out.push('/');
    }
    out
}

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn format_http_error(status: u16, body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return format!("HTTP {status}");
    }
    let preview = truncate_utf8(trimmed, HTTP_ERROR_BODY_MAX_BYTES);
    format!("HTTP {status}: {preview}")
}

pub(crate) struct BoundedLog {
    bytes: Vec<u8>,
    max_bytes: usize,
    truncated: bool,
}

impl BoundedLog {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            bytes: Vec::new(),
            max_bytes,
            truncated: false,
        }
    }

    pub(crate) fn push_bytes(&mut self, chunk: &[u8]) {
        if self.truncated {
            return;
        }
        let remaining = self.max_bytes.saturating_sub(self.bytes.len());
        if chunk.len() <= remaining {
            self.bytes.extend_from_slice(chunk);
        } else {
            self.bytes.extend_from_slice(&chunk[..remaining]);
            self.truncated = true;
        }
    }

    pub(crate) fn push_str(&mut self, text: &str) {
        self.push_bytes(text.as_bytes());
    }

    pub(crate) fn finish(&self) -> String {
        let mut out = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            out.push_str(TRUNCATION_NOTICE);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn initialize_request_uses_2025_03_26() {
        let req = super::initialize_request(1);
        assert_eq!(req["jsonrpc"], "2.0");
        assert_eq!(req["id"], 1);
        assert_eq!(req["method"], "initialize");
        assert_eq!(req["params"]["protocolVersion"], "2025-03-26");
        assert_eq!(req["params"]["clientInfo"]["name"], "mcp-manager");
    }

    #[test]
    fn initialized_notification_omits_id() {
        let n = super::initialized_notification();
        assert_eq!(n["jsonrpc"], "2.0");
        assert_eq!(n["method"], "notifications/initialized");
        assert!(n.get("id").is_none());
    }

    #[test]
    fn parse_initialize_extracts_server_info_and_capabilities() {
        let init = super::parse_initialize(&json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": {},
                "resources": { "subscribe": true }
            },
            "serverInfo": {
                "name": "demo",
                "version": "2.1.0"
            }
        }));
        assert_eq!(init.protocol_version.as_deref(), Some("2024-11-05"));
        assert_eq!(init.server_name.as_deref(), Some("demo"));
        assert_eq!(init.server_version.as_deref(), Some("2.1.0"));
        assert!(init.should_list_tools());
        assert!(init.tools_explicit);
        assert!(init.has_resources);
        assert!(!init.has_prompts);

        let empty_caps = super::parse_initialize(&json!({
            "capabilities": {}
        }));
        assert!(empty_caps.should_list_tools());
        assert!(!empty_caps.tools_explicit);
    }

    #[test]
    fn parse_tools_extracts_schema_params() {
        let tools = super::parse_tools(&json!({
            "tools": [
                {
                    "name": "read_file",
                    "description": "Read a file",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "encoding": { "type": "string" }
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "ping",
                    "description": ""
                }
            ]
        }));
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "read_file");
        assert_eq!(tools[0].description.as_deref(), Some("Read a file"));
        assert_eq!(tools[0].required_params, vec!["path"]);
        assert_eq!(tools[0].all_params, vec!["encoding", "path"]);
        assert_eq!(tools[1].name, "ping");
        assert_eq!(tools[1].description, None);
    }

    #[test]
    fn parse_items_handles_resources_and_prompts() {
        let resources = super::parse_items(
            &json!({
                "resources": [
                    { "name": "config", "uri": "file:///cfg", "description": "App config" },
                    { "uri": "file:///unnamed" }
                ]
            }),
            "resources",
        );
        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0].name, "config");
        assert_eq!(resources[0].description.as_deref(), Some("App config"));
        assert_eq!(resources[1].name, "file:///unnamed");
    }

    #[test]
    fn sse_parser_handles_crlf_comments_and_multiline_data() {
        let mut parser = super::SseParser::new();
        let raw = ": keepalive\r\nevent: endpoint\r\ndata: /msg?sid=1\r\n\r\ndata: {\"a\":\r\ndata:1}\r\n\r\n";
        let mut events = Vec::new();
        for line in raw.split_inclusive('\n') {
            if let Some(ev) = parser.feed_line(line).unwrap() {
                events.push(ev);
            }
        }
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, "endpoint");
        assert_eq!(events[0].data, "/msg?sid=1");
        assert_eq!(events[1].event, "message");
        assert_eq!(events[1].data, "{\"a\":\n1}");
    }

    #[test]
    fn resolve_endpoint_url_handles_relative_forms() {
        assert_eq!(
            super::resolve_endpoint_url("http://127.0.0.1:8080/sse", "/msg?sid=1").unwrap(),
            "http://127.0.0.1:8080/msg?sid=1"
        );
        assert_eq!(
            super::resolve_endpoint_url("http://127.0.0.1:8080/v1/sse", "messages?sid=2").unwrap(),
            "http://127.0.0.1:8080/v1/messages?sid=2"
        );
        assert_eq!(
            super::resolve_endpoint_url("http://127.0.0.1:8080/v1/a/sse", "../msg").unwrap(),
            "http://127.0.0.1:8080/v1/msg"
        );
        assert_eq!(
            super::resolve_endpoint_url("https://example.com/sse", "https://other.test/rpc")
                .unwrap(),
            "https://other.test/rpc"
        );
        assert_eq!(
            super::resolve_endpoint_url("https://example.com/sse", "//cdn.test/rpc").unwrap(),
            "https://cdn.test/rpc"
        );
        assert_eq!(
            super::resolve_endpoint_url("http://127.0.0.1:8080/sse", "?sid=9").unwrap(),
            "http://127.0.0.1:8080/sse?sid=9"
        );
    }

    #[test]
    fn bounded_log_caps_at_64_kib() {
        let mut log = super::BoundedLog::new(super::STDERR_MAX_BYTES);
        let chunk = vec![b'x'; 70_000];
        log.push_bytes(&chunk);
        log.push_bytes(b"more bytes");
        let text = log.finish();
        assert!(text.contains("truncated"));
        assert!(text.len() <= super::STDERR_MAX_BYTES + 64);
        assert_eq!(text.matches("truncated").count(), 1);
    }

    #[test]
    fn response_id_rejects_server_requests_and_notifications() {
        // Real responses match.
        assert_eq!(
            super::response_id(&json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
            Some(1)
        );
        assert_eq!(
            super::response_id(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "error": { "code": -32601, "message": "Method not found" }
            })),
            Some(2)
        );
        // Server-to-client request carrying the same id must be ignored.
        assert_eq!(
            super::response_id(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "sampling/createMessage",
                "params": {}
            })),
            None
        );
        // Notification or malformed object without result/error must be ignored.
        assert_eq!(
            super::response_id(&json!({ "jsonrpc": "2.0", "method": "notifications/message" })),
            None
        );
        assert_eq!(
            super::response_id(&json!({ "jsonrpc": "2.0", "id": 1 })),
            None
        );
    }

    #[test]
    fn format_http_error_truncates_utf8_safely() {
        let body = "é".repeat(3000);
        let msg = super::format_http_error(500, &body);
        assert!(msg.starts_with("HTTP 500: "));
        assert!(msg.len() <= super::HTTP_ERROR_BODY_MAX_BYTES + 32);
    }

    #[test]
    fn read_bounded_line_rejects_oversized_line_without_newline() {
        let mut reader = std::io::BufReader::new(std::io::repeat(b'a'));
        let mut buf = Vec::new();
        let err = super::read_bounded_line(&mut reader, &mut buf, 1024).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("1024 byte limit"), "{err}");
        assert!(buf.len() <= 1024);

        // Exact cap against MAX_JSON_BODY_BYTES also terminates cleanly.
        let err_max = super::read_bounded_line(&mut reader, &mut buf, super::MAX_JSON_BODY_BYTES)
            .unwrap_err();
        assert_eq!(err_max.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err_max
                .to_string()
                .contains(&super::MAX_JSON_BODY_BYTES.to_string()),
            "{err_max}"
        );
    }

    #[test]
    fn sse_parser_rejects_oversized_multiline_data_payload() {
        let mut parser = super::SseParser::with_max_bytes(16);
        assert!(parser.feed_line("data: 12345678\n").unwrap().is_none());
        let err = parser.feed_line("data: 12345678\n").unwrap_err();
        assert!(err.contains("16 byte limit"), "{err}");
        // Parser resets after error and can still parse a valid subsequent event.
        assert!(parser.feed_line("data: ok\n").unwrap().is_none());
        let ev = parser.feed_line("\n").unwrap().unwrap();
        assert_eq!(ev.data, "ok");
    }
}
