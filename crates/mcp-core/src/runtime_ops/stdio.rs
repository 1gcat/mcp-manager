use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::domain::McpEntry;
use crate::platform;
use crate::runtime_ops::protocol::{
    BoundedLog, MAX_JSON_BODY_BYTES, RpcSession, STDERR_MAX_BYTES, TransportError, finalize_result,
    read_bounded_line, response_id, run_handshake,
};
use crate::runtime_ops::{ProbeResult, elapsed_ms};

const STDOUT_CHANNEL_BOUND: usize = 64;
const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(200);
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);

enum StdoutEvent {
    Line(String),
    Eof,
    Error(String),
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn finish(mut self, graceful: bool) {
        if let Some(mut child) = self.child.take() {
            if graceful {
                let wait_until = Instant::now() + GRACEFUL_EXIT_TIMEOUT;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => return,
                        Ok(None) if Instant::now() < wait_until => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        _ => break,
                    }
                }
            }
            terminate_child(&mut child);
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            terminate_child(&mut child);
            let _ = child.wait();
        }
    }
}

fn terminate_child(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id())
            && pid > 0
        {
            // Child was spawned with process_group(0), so its pgid equals its pid.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let mut kill_cmd = Command::new("taskkill");
        kill_cmd.args(["/F", "/T", "/PID", &child.id().to_string()]);
        kill_cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        platform::configure_hidden_command(&mut kill_cmd);
        let _ = kill_cmd.status();
    }
    let _ = child.kill();
}

struct StdioSession {
    stdin: Option<ChildStdin>,
    stdout_rx: Receiver<StdoutEvent>,
    stderr_buf: Arc<Mutex<BoundedLog>>,
    deadline: Instant,
}

impl StdioSession {
    fn send_json(&mut self, payload: &Value) -> Result<(), TransportError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| TransportError::failed("Child stdin is closed"))?;
        let line = serde_json::to_string(payload)
            .map_err(|e| TransportError::failed(format!("Failed to serialize request: {e}")))?;
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|e| TransportError::failed(format!("Failed to write to child stdin: {e}")))
    }

    fn append_diagnostic(&self, line: &str) {
        let mut guard = match self.stderr_buf.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.push_str("[stdout] ");
        guard.push_str(line);
        guard.push_str("\n");
    }
}

impl RpcSession for StdioSession {
    fn request(&mut self, payload: &Value, id: u64) -> Result<Value, TransportError> {
        self.send_json(payload)?;
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(TransportError::TimedOut);
            }
            match self.stdout_rx.recv_timeout(remaining) {
                Ok(StdoutEvent::Line(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(trimmed) {
                        Ok(val) => {
                            if response_id(&val) == Some(id) {
                                return Ok(val);
                            }
                        }
                        Err(_) => {
                            self.append_diagnostic(trimmed);
                        }
                    }
                }
                Ok(StdoutEvent::Eof) => {
                    return Err(TransportError::failed(
                        "Child process exited before sending JSON-RPC response",
                    ));
                }
                Ok(StdoutEvent::Error(err)) => {
                    return Err(TransportError::failed(format!(
                        "Failed reading child stdout: {err}"
                    )));
                }
                Err(RecvTimeoutError::Timeout) => return Err(TransportError::TimedOut),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(TransportError::failed("Child stdout closed unexpectedly"));
                }
            }
        }
    }

    fn notify(&mut self, payload: &Value) -> Result<(), TransportError> {
        self.send_json(payload)
    }
}

pub(crate) fn probe(entry: &McpEntry, timeout: Duration, start: Instant) -> ProbeResult {
    let command_str = entry.command.as_deref().unwrap_or("").trim();
    if command_str.is_empty() {
        return ProbeResult::failed(&entry.name, "Missing command for stdio transport", start);
    }

    let resolved = platform::resolve_executable(command_str);
    let mut cmd = Command::new(&resolved);
    if let Some(args) = &entry.args {
        cmd.args(args);
    }
    if let Some(env) = &entry.env {
        cmd.envs(env);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_hidden_command(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return ProbeResult::failed(
                &entry.name,
                format!("Failed to spawn '{}': {err}", resolved.display()),
                start,
            );
        }
    };

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let guard = ChildGuard::new(child);

    let stderr_buf = Arc::new(Mutex::new(BoundedLog::new(STDERR_MAX_BYTES)));
    let (stderr_done_tx, stderr_done_rx) = mpsc::channel();
    if let Some(mut stderr_pipe) = stderr {
        let buf = Arc::clone(&stderr_buf);
        thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match stderr_pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut guard = match buf.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.push_bytes(&chunk[..n]);
                    }
                }
            }
            let _ = stderr_done_tx.send(());
        });
    } else {
        let _ = stderr_done_tx.send(());
    }

    let (stdout_tx, stdout_rx) = mpsc::sync_channel(STDOUT_CHANNEL_BOUND);
    if let Some(stdout_pipe) = stdout {
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout_pipe);
            let mut buf = Vec::new();
            loop {
                match read_bounded_line(&mut reader, &mut buf, MAX_JSON_BODY_BYTES) {
                    Ok(0) => {
                        let _ = stdout_tx.send(StdoutEvent::Eof);
                        break;
                    }
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        if stdout_tx.send(StdoutEvent::Line(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = stdout_tx.send(StdoutEvent::Error(err.to_string()));
                        break;
                    }
                }
            }
        });
    } else {
        let _ = stdout_tx.send(StdoutEvent::Eof);
    }

    let mut session = StdioSession {
        stdin,
        stdout_rx,
        stderr_buf: Arc::clone(&stderr_buf),
        deadline: start + timeout,
    };

    let outcome = run_handshake(&mut session);
    let handshake_ms = elapsed_ms(start);
    let graceful = outcome.is_ok();
    // Drop stdin so well-behaved servers exit on EOF; drop stdout_rx to unblock reader thread.
    drop(session);
    guard.finish(graceful);

    let _ = stderr_done_rx.recv_timeout(STDERR_DRAIN_TIMEOUT);
    let stderr_log = match stderr_buf.lock() {
        Ok(g) => g.finish(),
        Err(poisoned) => poisoned.into_inner().finish(),
    };

    finalize_result(&entry.name, outcome, handshake_ms, stderr_log)
}
