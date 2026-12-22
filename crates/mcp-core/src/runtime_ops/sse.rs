use std::collections::BTreeMap;
use std::io::BufReader;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::domain::McpEntry;
use crate::runtime_ops::http::{is_timeout_io_error, map_ureq_error, read_body_preview};
use crate::runtime_ops::protocol::{
    HTTP_ERROR_BODY_MAX_BYTES, MAX_JSON_BODY_BYTES, RpcSession, SseParser, TransportError,
    finalize_result, format_http_error, read_bounded_line, resolve_endpoint_url, response_id,
    run_handshake,
};
use crate::runtime_ops::{ProbeResult, elapsed_ms};

const SSE_CHANNEL_BOUND: usize = 64;

enum SseStreamMsg {
    Endpoint(String),
    Message(Value),
    TimedOut,
    Closed(Option<String>),
}

struct SseReaderGuard {
    get_agent: Option<ureq::Agent>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SseReaderGuard {
    fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(agent) = self.get_agent.take() {
            // Shutting down the dedicated SSE GET agent closes its socket immediately
            // so the blocked reader thread wakes up and exits without waiting for timeout.
            agent.shutdown();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SseReaderGuard {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

pub(crate) fn probe(entry: &McpEntry, timeout: Duration, start: Instant) -> ProbeResult {
    let url = entry.url.as_deref().unwrap_or("").trim();
    if url.is_empty() {
        return ProbeResult::failed(&entry.name, "Missing URL for SSE transport", start);
    }

    let deadline = start + timeout;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return finalize_result(
            &entry.name,
            Err(TransportError::TimedOut),
            elapsed_ms(start),
            String::new(),
        );
    }

    let get_agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(remaining))
        .build()
        .new_agent();

    let mut get_req = get_agent.get(url).header("Accept", "text/event-stream");
    if let Some(custom) = &entry.headers {
        for (k, v) in custom {
            if !k.trim().is_empty() {
                get_req = get_req.header(k.trim(), v);
            }
        }
    }

    let mut resp = match get_req.call() {
        Ok(resp) => resp,
        Err(err) => {
            return finalize_result(
                &entry.name,
                Err(map_ureq_error(err, deadline)),
                elapsed_ms(start),
                String::new(),
            );
        }
    };

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let preview = read_body_preview(resp.body_mut(), HTTP_ERROR_BODY_MAX_BYTES);
        return finalize_result(
            &entry.name,
            Err(TransportError::http_failed(
                status,
                format_http_error(status, &preview),
            )),
            elapsed_ms(start),
            String::new(),
        );
    }

    let body = resp.into_body();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    let (tx, rx) = mpsc::sync_channel(SSE_CHANNEL_BOUND);

    let reader_handle = thread::spawn(move || {
        let mut body = body;
        let mut reader = BufReader::new(body.as_reader());
        let mut parser = SseParser::new();
        let mut line_buf = Vec::new();

        loop {
            if stop_reader.load(Ordering::Relaxed) {
                break;
            }
            match read_bounded_line(&mut reader, &mut line_buf, MAX_JSON_BODY_BYTES) {
                Ok(0) => {
                    if let Some(ev) = parser.flush() {
                        let _ = dispatch_event(&tx, ev.event, ev.data);
                    }
                    let _ = tx.send(SseStreamMsg::Closed(None));
                    break;
                }
                Ok(_) => {
                    let line = String::from_utf8_lossy(&line_buf);
                    match parser.feed_line(&line) {
                        Ok(Some(ev)) => {
                            if dispatch_event(&tx, ev.event, ev.data).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(msg) => {
                            let _ = tx.send(SseStreamMsg::Closed(Some(msg)));
                            break;
                        }
                    }
                }
                Err(err) => {
                    if stop_reader.load(Ordering::Relaxed) {
                        break;
                    }
                    if is_timeout_io_error(&err) || Instant::now() >= deadline {
                        let _ = tx.send(SseStreamMsg::TimedOut);
                    } else {
                        let _ = tx.send(SseStreamMsg::Closed(Some(err.to_string())));
                    }
                    break;
                }
            }
        }
    });

    let reader_guard = SseReaderGuard {
        get_agent: Some(get_agent),
        stop,
        handle: Some(reader_handle),
    };

    let endpoint_url = match wait_for_endpoint(&rx, url, deadline) {
        Ok(ep) => ep,
        Err(err) => {
            let latency_ms = elapsed_ms(start);
            drop(rx);
            reader_guard.shutdown();
            return finalize_result(&entry.name, Err(err), latency_ms, String::new());
        }
    };

    let post_agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut session = SseSession {
        agent: post_agent,
        endpoint_url,
        headers: entry.headers.as_ref(),
        rx,
        deadline,
    };

    let outcome = run_handshake(&mut session);
    let handshake_ms = elapsed_ms(start);
    drop(session);
    reader_guard.shutdown();

    finalize_result(&entry.name, outcome, handshake_ms, String::new())
}

fn dispatch_event(
    tx: &mpsc::SyncSender<SseStreamMsg>,
    event: String,
    data: String,
) -> Result<(), mpsc::SendError<SseStreamMsg>> {
    if event == "endpoint" {
        tx.send(SseStreamMsg::Endpoint(data.trim().to_string()))
    } else if event == "message" || event.is_empty() {
        if let Ok(val) = serde_json::from_str::<Value>(&data) {
            tx.send(SseStreamMsg::Message(val))?;
        }
        Ok(())
    } else {
        Ok(())
    }
}

fn wait_for_endpoint(
    rx: &Receiver<SseStreamMsg>,
    base_url: &str,
    deadline: Instant,
) -> Result<String, TransportError> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TransportError::TimedOut);
        }
        match rx.recv_timeout(remaining) {
            Ok(SseStreamMsg::Endpoint(raw)) => {
                return resolve_endpoint_url(base_url, &raw).map_err(TransportError::failed);
            }
            Ok(SseStreamMsg::Message(_)) => {}
            Ok(SseStreamMsg::TimedOut) | Err(RecvTimeoutError::Timeout) => {
                return Err(TransportError::TimedOut);
            }
            Ok(SseStreamMsg::Closed(Some(msg))) => {
                return Err(TransportError::failed(format!(
                    "SSE stream closed before endpoint event: {msg}"
                )));
            }
            Ok(SseStreamMsg::Closed(None)) | Err(RecvTimeoutError::Disconnected) => {
                return Err(TransportError::failed(
                    "SSE stream closed before endpoint event",
                ));
            }
        }
    }
}

struct SseSession<'a> {
    agent: ureq::Agent,
    endpoint_url: String,
    headers: Option<&'a BTreeMap<String, String>>,
    rx: Receiver<SseStreamMsg>,
    deadline: Instant,
}

impl SseSession<'_> {
    fn post_json(&self, payload: &Value) -> Result<(), TransportError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TransportError::TimedOut);
        }
        let body = serde_json::to_string(payload)
            .map_err(|e| TransportError::failed(format!("Failed to serialize request: {e}")))?;

        let mut req = self
            .agent
            .post(&self.endpoint_url)
            .config()
            .timeout_global(Some(remaining))
            .build()
            .header("Content-Type", "application/json");
        if let Some(custom) = self.headers {
            for (k, v) in custom {
                if !k.trim().is_empty() {
                    req = req.header(k.trim(), v);
                }
            }
        }

        let mut resp = req
            .send(body.as_bytes())
            .map_err(|e| map_ureq_error(e, self.deadline))?;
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

impl RpcSession for SseSession<'_> {
    fn request(&mut self, payload: &Value, id: u64) -> Result<Value, TransportError> {
        self.post_json(payload)?;
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(TransportError::TimedOut);
            }
            match self.rx.recv_timeout(remaining) {
                Ok(SseStreamMsg::Message(val)) => {
                    if response_id(&val) == Some(id) {
                        return Ok(val);
                    }
                }
                Ok(SseStreamMsg::Endpoint(_)) => {}
                Ok(SseStreamMsg::TimedOut) | Err(RecvTimeoutError::Timeout) => {
                    return Err(TransportError::TimedOut);
                }
                Ok(SseStreamMsg::Closed(Some(msg))) => {
                    return Err(TransportError::failed(format!("SSE stream error: {msg}")));
                }
                Ok(SseStreamMsg::Closed(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(TransportError::failed(
                        "SSE stream closed before JSON-RPC response",
                    ));
                }
            }
        }
    }

    fn notify(&mut self, payload: &Value) -> Result<(), TransportError> {
        self.post_json(payload)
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

    fn sse_entry(url: String, auth: Option<&str>) -> McpEntry {
        let headers = auth.map(|v| BTreeMap::from([("Authorization".into(), v.into())]));
        McpEntry {
            name: "sse-test".into(),
            transport: Transport::Sse,
            command: None,
            args: None,
            url: Some(url),
            headers,
            env: None,
            extras: Map::new(),
        }
    }

    #[test]
    fn sse_probe_resolves_relative_endpoint_and_completes_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let sse_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
        let headers_seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let headers_srv = Arc::clone(&headers_seen);

        let srv = thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    break;
                };
                headers_srv
                    .lock()
                    .unwrap()
                    .push(req.headers.get("authorization").cloned());

                if req.method == "GET" && req.path == "/sse" {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\nevent: endpoint\r\ndata: /msg?sid=1\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.flush();
                    *sse_slot.lock().unwrap() = Some(stream);
                    continue;
                }

                assert_eq!(req.method, "POST");
                assert_eq!(req.path, "/msg?sid=1");
                let val: Value = serde_json::from_str(&req.body).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let _ = stream.write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.flush();

                if let Some(ref mut sse) = *sse_slot.lock().unwrap() {
                    let msg = match method {
                        "initialize" => {
                            let notif = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/log\",\"params\":{}}\n\n";
                            let _ = sse.write_all(notif.as_bytes());
                            // Server-to-client request reusing id=1 must be skipped, not matched.
                            let srv_req = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"sampling/createMessage\",\"params\":{}}\n\n";
                            let _ = sse.write_all(srv_req.as_bytes());
                            Some(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "protocolVersion": "2024-11-05",
                                    "capabilities": { "tools": {} },
                                    "serverInfo": { "name": "legacy-sse", "version": "0.9" }
                                }
                            }))
                        }
                        "tools/list" => Some(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "tools": [{ "name": "search" }, { "name": "fetch" }] }
                        })),
                        _ => None,
                    };
                    if let Some(payload) = msg {
                        let frame = format!("event: message\ndata: {payload}\n\n");
                        let _ = sse.write_all(frame.as_bytes());
                        let _ = sse.flush();
                    }
                }
            }
        });

        let entry = sse_entry(format!("http://{addr}/sse"), Some("Bearer sse-tok"));
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert_eq!(res.protocol_version.as_deref(), Some("2024-11-05"));
        assert_eq!(res.server_name.as_deref(), Some("legacy-sse"));
        assert_eq!(res.tools.len(), 2);
        let auths = headers_seen.lock().unwrap();
        assert_eq!(auths.len(), 4);
        assert!(auths.iter().all(|a| a.as_deref() == Some("Bearer sse-tok")));
    }

    #[test]
    fn sse_probe_surfaces_401_on_initial_get() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let body = "missing api key";
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        let entry = sse_entry(format!("http://{addr}/sse"), None);
        let res = probe_entry(&entry, Duration::from_secs(2));
        srv.join().unwrap();

        assert_eq!(res.status, ProbeStatus::Failed);
        assert_eq!(res.http_status, Some(401));
        assert!(res.error_summary.unwrap().contains("missing api key"));
    }

    #[test]
    fn sse_probe_closes_open_silent_stream_promptly_after_handshake() {
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let sse_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));

        let srv = thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let Some(req) = read_http_request(&mut stream) else {
                    break;
                };
                if req.method == "GET" && req.path == "/sse" {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\nevent: endpoint\r\ndata: /msg?sid=1\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.flush();
                    *sse_slot.lock().unwrap() = Some(stream);
                    continue;
                }
                let val: Value = serde_json::from_str(&req.body).unwrap();
                let method = val["method"].as_str().unwrap_or("");
                let id = val.get("id").and_then(Value::as_u64);
                let _ = stream.write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.flush();

                if let Some(ref mut sse) = *sse_slot.lock().unwrap() {
                    let msg = match method {
                        "initialize" => Some(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": "2024-11-05",
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "silent-sse", "version": "1.0" }
                            }
                        })),
                        "tools/list" => Some(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "tools": [{ "name": "tool-a" }] }
                        })),
                        _ => None,
                    };
                    if let Some(payload) = msg {
                        let frame = format!("event: message\ndata: {payload}\n\n");
                        let _ = sse.write_all(frame.as_bytes());
                        let _ = sse.flush();
                    }
                }
            }
            // Keep SSE socket open and silent; assert client closes it promptly.
            let mut sse = sse_slot.lock().unwrap().take().unwrap();
            sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut buf = [0u8; 16];
            sse.read(&mut buf)
        });

        let entry = sse_entry(format!("http://{addr}/sse"), None);
        let start = Instant::now();
        let res = probe_entry(&entry, Duration::from_secs(5));
        let elapsed = start.elapsed();

        assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
        assert_eq!(res.tools.len(), 1);
        assert!(
            elapsed < Duration::from_secs(1),
            "probe waited too long to close SSE reader: {elapsed:?}"
        );
        let server_read = srv.join().unwrap();
        assert!(
            matches!(server_read, Ok(0)) || server_read.is_err(),
            "expected client to close silent SSE socket promptly, got {server_read:?}"
        );
    }

    #[test]
    fn sse_probe_times_out_when_endpoint_event_never_arrives() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: keepalive\n\n";
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.flush();
            thread::sleep(Duration::from_millis(600));
        });

        let entry = sse_entry(format!("http://{addr}/sse"), None);
        let res = probe_entry(&entry, Duration::from_millis(250));
        assert_eq!(res.status, ProbeStatus::TimedOut, "{res:?}");
        srv.join().unwrap();
    }
}
