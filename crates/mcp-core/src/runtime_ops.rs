mod http;
mod protocol;
mod sse;
mod stdio;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::domain::{McpEntry, Transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeStatus {
    Connected,
    Failed,
    TimedOut,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredTool {
    pub name: String,
    pub description: Option<String>,
    pub required_params: Vec<String>,
    pub all_params: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredItem {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub entry_name: String,
    pub status: ProbeStatus,
    pub latency_ms: u64,
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<DiscoveredTool>,
    pub resources: Vec<DiscoveredItem>,
    pub prompts: Vec<DiscoveredItem>,
    pub http_status: Option<u16>,
    pub error_summary: Option<String>,
    pub stderr_log: String,
}

impl ProbeResult {
    pub(crate) fn failed(entry_name: &str, message: impl Into<String>, start: Instant) -> Self {
        Self {
            entry_name: entry_name.to_string(),
            status: ProbeStatus::Failed,
            latency_ms: elapsed_ms(start),
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            http_status: None,
            error_summary: Some(message.into()),
            stderr_log: String::new(),
        }
    }

    pub(crate) fn unsupported(
        entry_name: &str,
        message: impl Into<String>,
        start: Instant,
    ) -> Self {
        Self {
            entry_name: entry_name.to_string(),
            status: ProbeStatus::Unsupported,
            latency_ms: elapsed_ms(start),
            protocol_version: None,
            server_name: None,
            server_version: None,
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            http_status: None,
            error_summary: Some(message.into()),
            stderr_log: String::new(),
        }
    }
}

pub(crate) fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub fn probe_entry(entry: &McpEntry, timeout: Duration) -> ProbeResult {
    let start = Instant::now();
    match entry.transport {
        Transport::Stdio => stdio::probe(entry, timeout, start),
        Transport::Http => http::probe(entry, timeout, start),
        Transport::Sse => sse::probe(entry, timeout, start),
        Transport::Other => ProbeResult::unsupported(
            &entry.name,
            "Unsupported transport for connection probe",
            start,
        ),
    }
}

pub fn probe_batch(
    entries: Vec<McpEntry>,
    timeout: Duration,
    max_concurrency: usize,
    cancel: Arc<AtomicBool>,
    on_result: impl Fn(ProbeResult) + Send + Sync + 'static,
) {
    if entries.is_empty() || cancel.load(Ordering::Relaxed) {
        return;
    }
    let worker_count = max_concurrency.max(1).min(entries.len());
    let queue = Arc::new(Mutex::new(VecDeque::from(entries)));
    let callback = Arc::new(on_result);

    let mut handles = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let cancel = Arc::clone(&cancel);
        let callback = Arc::clone(&callback);
        handles.push(thread::spawn(move || {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let next = match queue.lock() {
                    Ok(mut guard) => guard.pop_front(),
                    Err(poisoned) => poisoned.into_inner().pop_front(),
                };
                let Some(entry) = next else {
                    break;
                };
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let result = probe_entry(&entry, timeout);
                callback(result);
            }
        }));
    }

    for handle in handles {
        let _ = handle.join();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use serde_json::Map;

    use super::*;
    use crate::domain::Transport;

    fn empty_entry(name: &str, transport: Transport) -> McpEntry {
        McpEntry {
            name: name.into(),
            transport,
            command: None,
            args: None,
            url: None,
            headers: None,
            env: None,
            extras: Map::new(),
        }
    }

    #[test]
    fn probe_entry_returns_unsupported_for_other_transport() {
        let entry = empty_entry("other", Transport::Other);
        let res = probe_entry(&entry, Duration::from_secs(1));
        assert_eq!(res.entry_name, "other");
        assert_eq!(res.status, ProbeStatus::Unsupported);
        assert!(res.error_summary.is_some());
    }

    #[test]
    fn probe_entry_fails_when_required_target_is_missing() {
        let stdio = empty_entry("stdio-missing", Transport::Stdio);
        let res = probe_entry(&stdio, Duration::from_secs(1));
        assert_eq!(res.status, ProbeStatus::Failed);
        assert!(res.error_summary.is_some());

        let http = empty_entry("http-missing", Transport::Http);
        let res = probe_entry(&http, Duration::from_secs(1));
        assert_eq!(res.status, ProbeStatus::Failed);
        assert!(res.error_summary.is_some());

        let sse = empty_entry("sse-missing", Transport::Sse);
        let res = probe_entry(&sse, Duration::from_secs(1));
        assert_eq!(res.status, ProbeStatus::Failed);
        assert!(res.error_summary.is_some());
    }

    fn spawn_delayed_http_server(
        active: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
        delay: Duration,
    ) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            let mut workers = Vec::new();
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let active = Arc::clone(&active);
                        let peak = Arc::clone(&peak);
                        workers.push(thread::spawn(move || {
                            let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(cur, Ordering::SeqCst);
                            let mut buf = [0u8; 4096];
                            let _ = stream.read(&mut buf);
                            thread::sleep(delay);
                            let body = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"slow","version":"1.0"}}}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                            active.fetch_sub(1, Ordering::SeqCst);
                        }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for w in workers {
                let _ = w.join();
            }
        });
        (format!("http://{addr}/mcp"), stop, handle)
    }

    #[test]
    fn probe_batch_bounds_concurrency() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (url, stop, handle) = spawn_delayed_http_server(
            Arc::clone(&active),
            Arc::clone(&peak),
            Duration::from_millis(80),
        );

        let entries: Vec<McpEntry> = (0..6)
            .map(|i| {
                let mut e = empty_entry(&format!("srv-{i}"), Transport::Http);
                e.url = Some(url.clone());
                e
            })
            .collect();

        let results = Arc::new(Mutex::new(Vec::new()));
        let results_cb = Arc::clone(&results);
        probe_batch(
            entries,
            Duration::from_secs(2),
            2,
            Arc::new(AtomicBool::new(false)),
            move |res| {
                results_cb.lock().unwrap().push(res);
            },
        );

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();

        assert_eq!(results.lock().unwrap().len(), 6);
        assert!(
            peak.load(Ordering::SeqCst) <= 2,
            "peak concurrency was {}",
            peak.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn probe_batch_stops_dequeuing_when_cancelled() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (url, stop, handle) = spawn_delayed_http_server(
            Arc::clone(&active),
            Arc::clone(&peak),
            Duration::from_millis(40),
        );

        let entries: Vec<McpEntry> = (0..6)
            .map(|i| {
                let mut e = empty_entry(&format!("srv-{i}"), Transport::Http);
                e.url = Some(url.clone());
                e
            })
            .collect();

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_cb = Arc::clone(&cancel);
        let count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&count);
        probe_batch(entries, Duration::from_secs(2), 1, cancel, move |_| {
            count_cb.fetch_add(1, Ordering::SeqCst);
            cancel_cb.store(true, Ordering::Relaxed);
        });

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();

        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}
