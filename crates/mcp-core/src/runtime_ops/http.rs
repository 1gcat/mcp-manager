use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::domain::McpEntry;
use crate::runtime_ops::protocol::{
    HTTP_ERROR_BODY_MAX_BYTES, MAX_JSON_BODY_BYTES, RpcSession, SseParser, TransportError,
    finalize_result, format_http_error, read_bounded_line, response_id, run_handshake,
};
use crate::runtime_ops::{ProbeResult, elapsed_ms};

const DELETE_TIMEOUT: Duration = Duration::from_millis(500);

pub(crate) fn probe(entry: &McpEntry, timeout: Duration, start: Instant) -> ProbeResult {
    let url = entry.url.as_deref().unwrap_or("").trim();
    if url.is_empty() {
        return ProbeResult::failed(&entry.name, "Missing URL for HTTP transport", start);
    }

    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut session = HttpSession {
        agent: agent.clone(),
        url: url.to_string(),
        headers: entry.headers.as_ref(),
        session_id: None,
        deadline: start + timeout,
    };

    let outcome = run_handshake(&mut session);
    let handshake_ms = elapsed_ms(start);
    if !matches!(outcome, Err(TransportError::TimedOut))
        && let Some(sid) = session.session_id.take()
    {
        send_delete(&agent, url, entry.headers.as_ref(), &sid);
    }

    finalize_result(&entry.name, outcome, handshake_ms, String::new())
}

struct HttpSession<'a> {
    agent: ureq::Agent,
    url: String,
    headers: Option<&'a BTreeMap<String, String>>,
    session_id: Option<String>,
    deadline: Instant,
}

impl HttpSession<'_> {
    fn remaining(&self) -> Result<Duration, TransportError> {
        let rem = self.deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            Err(TransportError::TimedOut)
        } else {
            Ok(rem)
        }
    }

    fn post_json(
        &mut self,
        payload: &Value,
    ) -> Result<ureq::http::Response<ureq::Body>, TransportError> {
        let remaining = self.remaining()?;
        let body = serde_json::to_string(payload)
            .map_err(|e| TransportError::failed(format!("Failed to serialize request: {e}")))?;

        let mut req = self
            .agent
            .post(&self.url)
            .config()
            .timeout_global(Some(remaining))
            .build()
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(sid) = &self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        if let Some(custom) = self.headers {
            for (k, v) in custom {
                if !k.trim().is_empty() {
                    req = req.header(k.trim(), v);
                }
            }
        }

        let resp = req
            .send(body.as_bytes())
            .map_err(|e| map_ureq_error(e, self.deadline))?;

        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
        {
            self.session_id = Some(sid.to_string());
        }
        Ok(resp)
    }
}

impl RpcSession for HttpSession<'_> {
    fn request(&mut self, payload: &Value, id: u64) -> Result<Value, TransportError> {
        let mut resp = self.post_json(payload)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let preview = read_body_preview(resp.body_mut(), HTTP_ERROR_BODY_MAX_BYTES);
            return Err(TransportError::http_failed(
                status,
                format_http_error(status, &preview),
            ));
        }

        let is_sse = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

        if is_sse {
            read_matching_sse_response(resp.body_mut(), id, self.deadline)
        } else {
            let text = resp
                .body_mut()
                .with_config()
                .limit(MAX_JSON_BODY_BYTES as u64)
                .read_to_string()
                .map_err(|e| map_ureq_error(e, self.deadline))?;
            serde_json::from_str::<Value>(&text)
                .map_err(|e| TransportError::failed(format!("Invalid JSON-RPC response: {e}")))
        }
    }

    fn notify(&mut self, payload: &Value) -> Result<(), TransportError> {
        let mut resp = self.post_json(payload)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let preview = read_body_preview(resp.body_mut(), HTTP_ERROR_BODY_MAX_BYTES);
            return Err(TransportError::http_failed(
                status,
                format_http_error(status, &preview),
            ));
        }
        Ok(())
    }
}

fn read_matching_sse_response(
    body: &mut ureq::Body,
    target_id: u64,
    deadline: Instant,
) -> Result<Value, TransportError> {
    let mut reader = BufReader::new(body.as_reader());
    let mut parser = SseParser::new();
    let mut line_buf = Vec::new();

    loop {
        if Instant::now() >= deadline {
            return Err(TransportError::TimedOut);
        }
        match read_bounded_line(&mut reader, &mut line_buf, MAX_JSON_BODY_BYTES) {
            Ok(0) => {
                if let Some(ev) = parser.flush()
                    && let Ok(val) = serde_json::from_str::<Value>(&ev.data)
                    && response_id(&val) == Some(target_id)
                {
                    return Ok(val);
                }
                return Err(TransportError::failed(
                    "SSE response ended before matching JSON-RPC message",
                ));
            }
            Ok(_) => {
                let line = String::from_utf8_lossy(&line_buf);
                let event = parser.feed_line(&line).map_err(TransportError::failed)?;
                if let Some(ev) = event
                    && let Ok(val) = serde_json::from_str::<Value>(&ev.data)
                    && response_id(&val) == Some(target_id)
                {
                    return Ok(val);
                }
            }
            Err(err) => return Err(map_io_error(err, deadline)),
        }
    }
}

fn send_delete(
    agent: &ureq::Agent,
    url: &str,
    headers: Option<&BTreeMap<String, String>>,
    session_id: &str,
) {
    let mut req = agent
        .delete(url)
        .config()
        .timeout_global(Some(DELETE_TIMEOUT))
        .build()
        .header("Mcp-Session-Id", session_id);
    if let Some(custom) = headers {
        for (k, v) in custom {
            if !k.trim().is_empty() {
                req = req.header(k.trim(), v);
            }
        }
    }
    let _ = req.call();
}

pub(crate) fn read_body_preview(body: &mut ureq::Body, max_bytes: usize) -> String {
    let mut buf = Vec::new();
    let _ = body
        .as_reader()
        .take(max_bytes as u64)
        .read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

pub(crate) fn map_ureq_error(err: ureq::Error, deadline: Instant) -> TransportError {
    if matches!(err, ureq::Error::Timeout(_))
        || matches!(
            &err,
            ureq::Error::Io(io_err)
                if matches!(
                    io_err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                )
        )
        || Instant::now() >= deadline
    {
        TransportError::TimedOut
    } else {
        TransportError::failed(err.to_string())
    }
}

pub(crate) fn is_timeout_io_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) || matches!(
        err.get_ref()
            .and_then(|inner| inner.downcast_ref::<ureq::Error>()),
        Some(ureq::Error::Timeout(_))
    )
}

pub(crate) fn map_io_error(err: std::io::Error, deadline: Instant) -> TransportError {
    if is_timeout_io_error(&err) || Instant::now() >= deadline {
        TransportError::TimedOut
    } else {
        TransportError::failed(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use serde_json::{Map, Value, json};

    use crate::domain::{McpEntry, Transport};
    use crate::runtime_ops::{ProbeStatus, probe_entry};

    struct HttpRequest {
        method: String,
        path: String,
        headers: BTreeMap<String, String>,
        body: String,
    }

    fn read_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
        let mut reader = BufReader::new(stream.try_clone().ok()?);
        let mut start = String::new();
        if reader.read_line(&mut start).ok()? == 0 {
            return None;
        }
        let mut parts = start.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut headers = BTreeMap::new();
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vv = v.trim().to_string();
                if kl == "content-length" {
                    content_len = vv.parse().unwrap_or(0);
                }
                headers.insert(kl, vv);
            }
        }
        let mut body_bytes = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut body_bytes).ok()?;
        }
        Some(HttpRequest {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&body_bytes).into_owned(),
        })
    }

    fn http_entry(url: String, auth: Option<&str>) -> McpEntry {
        let headers = auth.map(|v| BTreeMap::from([("Authorization".into(), v.into())]));
        McpEntry {
            name: "http-test".into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some(url),
            headers,
            env: None,
            extras: Map::new(),
        }
    }

    #[test]
    fn http_probe_sends_custom_headers_propagates_session_id_and_lists_json_tools() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(
            Vec::<(String, Option<String>, Option<String>)>::new(),
        ));
        let seen_srv = Arc::clone(&seen);

        let srv = thread::spawn(move || {
            for _ in 0..6 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    break;
                };
                assert_eq!(req.path, "/mcp");
                let auth = req.headers.get("authorization").cloned();
                let sid = req.headers.get("mcp-session-id").cloned();
                seen_srv
                    .lock()
                    .unwrap()
                    .push((req.method.clone(), auth, sid));

                if req.method == "DELETE" {
                    let resp = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                    break;
                }

                let val: Value = serde_json::from_str(&req.body).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let (status, extra_hdr, body) = match method {
                    "initialize" => (
                        "200 OK",
                        "Mcp-Session-Id: sess-42\r\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": { "tools": {}, "resources": {}, "prompts": {} },
                                "serverInfo": { "name": "http-srv", "version": "1.2.3" }
                            }
                        })
                        .to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", "", String::new()),
                    "tools/list" => (
                        "200 OK",
                        "",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "tools": [
                                    { "name": "t1", "description": "first", "inputSchema": { "properties": { "a": {} }, "required": ["a"] } },
                                    { "name": "t2" }
                                ]
                            }
                        })
                        .to_string(),
                    ),
                    "resources/list" => (
                        "200 OK",
                        "",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "resources": [{ "name": "res-1", "uri": "file:///1" }] }
                        })
                        .to_string(),
                    ),
                    "prompts/list" => (
                        "200 OK",
                        "",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "prompts": [{ "name": "p-1", "description": "prompt" }] }
                        })
                        .to_string(),
                    ),
                    _ => ("400 Bad Request", "", "unknown method".into()),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\n{extra_hdr}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let entry = http_entry(format!("http://{addr}/mcp"), Some("Bearer secret"));
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert_eq!(res.protocol_version.as_deref(), Some("2025-03-26"));
        assert_eq!(res.server_name.as_deref(), Some("http-srv"));
        assert_eq!(res.server_version.as_deref(), Some("1.2.3"));
        assert_eq!(res.tools.len(), 2);
        assert_eq!(res.resources.len(), 1);
        assert_eq!(res.prompts.len(), 1);

        let recorded = seen.lock().unwrap();
        assert_eq!(recorded[0].1.as_deref(), Some("Bearer secret"));
        for item in recorded.iter().skip(1) {
            assert_eq!(item.1.as_deref(), Some("Bearer secret"));
            assert_eq!(item.2.as_deref(), Some("sess-42"));
        }
        assert_eq!(recorded.last().unwrap().0, "DELETE");
    }

    #[test]
    fn http_probe_parses_sse_response_bodies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    break;
                };
                let val: Value = serde_json::from_str(&req.body).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let (status, ct, body) = match method {
                    "initialize" => (
                        "200 OK",
                        "text/event-stream",
                        format!(
                            "event: message\r\ndata: {}\r\n\r\n",
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "protocolVersion": "2025-03-26",
                                    "capabilities": { "tools": {} },
                                    "serverInfo": { "name": "stream-http", "version": "0.1" }
                                }
                            })
                        ),
                    ),
                    "notifications/initialized" => {
                        ("202 Accepted", "application/json", String::new())
                    }
                    "tools/list" => (
                        "200 OK",
                        "text/event-stream",
                        format!(
                            ": ping\r\nevent: message\r\ndata: {}\r\n\r\n",
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "tools": [{ "name": "alpha" }, { "name": "beta" }] }
                            })
                        ),
                    ),
                    _ => break,
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let entry = http_entry(format!("http://{addr}/mcp"), None);
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert_eq!(res.server_name.as_deref(), Some("stream-http"));
        assert_eq!(res.tools.len(), 2);
    }

    #[test]
    fn http_probe_surfaces_401_status_and_body_preview() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let body = "Unauthorized token";
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        let entry = http_entry(format!("http://{addr}/mcp"), None);
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Failed);
        assert_eq!(res.http_status, Some(401));
        let err = res.error_summary.unwrap();
        assert!(err.contains("401"), "err={err}");
        assert!(err.contains("Unauthorized token"), "err={err}");
    }

    #[test]
    fn http_probe_ignores_method_not_found_when_tools_unadvertised() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    break;
                };
                let val: Value = serde_json::from_str(&req.body).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let (status, body) = match method {
                    "initialize" => (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": "2025-03-26", "capabilities": {} }
                        })
                        .to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/list" => (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": "Method not found" }
                        })
                        .to_string(),
                    ),
                    _ => break,
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let entry = http_entry(format!("http://{addr}/mcp"), None);
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert!(res.tools.is_empty());
    }

    #[test]
    fn http_probe_reuses_keep_alive_connection_across_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            // Accept exactly ONE TCP connection and serve init + notification + tools/list + DELETE.
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_count = 0usize;
            for _ in 0..4 {
                let mut start = String::new();
                if reader.read_line(&mut start).unwrap() == 0 {
                    break;
                }
                let method_word = start.split_whitespace().next().unwrap_or("").to_string();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body_bytes = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body_bytes).unwrap();
                }
                request_count += 1;
                if method_word == "DELETE" {
                    let resp =
                        "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    break;
                }
                let val: Value = serde_json::from_slice(&body_bytes).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let (status, extra_hdr, body) = match method {
                    "initialize" => (
                        "200 OK",
                        "Mcp-Session-Id: ka-1\r\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "keepalive-srv", "version": "1.0" }
                            }
                        })
                        .to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", "", String::new()),
                    "tools/list" => (
                        "200 OK",
                        "",
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "tools": [{ "name": "ping" }] }
                        })
                        .to_string(),
                    ),
                    _ => break,
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\n{extra_hdr}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
            request_count
        });

        let entry = http_entry(format!("http://{addr}/mcp"), None);
        let res = probe_entry(&entry, Duration::from_secs(2));
        let count = srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert_eq!(res.tools.len(), 1);
        assert_eq!(count, 4, "expected all 4 requests on one kept-alive socket");
    }

    #[test]
    fn http_probe_times_out_on_stalled_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(600));
            drop(stream);
        });

        let entry = http_entry(format!("http://{addr}/mcp"), None);
        let res = probe_entry(&entry, Duration::from_millis(200));
        assert_eq!(res.status, ProbeStatus::TimedOut, "{res:?}");
        srv.join().unwrap();
    }
}
