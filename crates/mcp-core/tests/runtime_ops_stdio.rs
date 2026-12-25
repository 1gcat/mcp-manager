use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use mcp_core::domain::{McpEntry, Transport};
use mcp_core::runtime_ops::{ProbeStatus, probe_entry};
use serde_json::{Map, Value, json};

fn main() {
    match std::env::var("MCP_MOCK_MODE").as_deref() {
        Ok("ok") => run_mock_ok(false),
        Ok("stderr_flood") => run_mock_ok(true),
        Ok("hang") => run_mock_hang(),
        _ => run_tests(),
    }
}

fn run_mock_ok(flood_stderr: bool) {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();

    let _ = writeln!(stdout, "Starting mock MCP server banner...");
    let _ = stdout.flush();

    if flood_stderr {
        let chunk = "e".repeat(1024);
        for _ in 0..80 {
            let _ = writeln!(stderr, "{chunk}");
        }
    } else {
        let _ = writeln!(stderr, "mock-diag: server initialized");
    }
    let _ = stderr.flush();

    let stdin = std::io::stdin().lock();
    for line in stdin.lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let Some(id) = req.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {}, "resources": {}, "prompts": {} },
                    "serverInfo": { "name": "mock-stdio", "version": "0.1.0" }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "read_file",
                            "description": "Reads a file",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "path": { "type": "string" },
                                    "encoding": { "type": "string" }
                                },
                                "required": ["path"]
                            }
                        },
                        { "name": "ping" }
                    ]
                }
            }),
            "resources/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "resources": [
                        { "name": "readme", "uri": "file:///README.md", "description": "Docs" }
                    ]
                }
            }),
            "prompts/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "prompts": [
                        { "name": "summarize", "description": "Summarize text" }
                    ]
                }
            }),
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "Method not found" }
            }),
        };
        let _ = writeln!(stdout, "{resp}");
        let _ = stdout.flush();
    }
}

fn run_mock_hang() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "HOLD_PORT={port}");
    let _ = stderr.flush();
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn stdio_entry(name: &str, exe: &str, mode: &str) -> McpEntry {
    McpEntry {
        name: name.into(),
        transport: Transport::Stdio,
        command: Some(exe.into()),
        args: None,
        url: None,
        headers: None,
        env: Some(BTreeMap::from([("MCP_MOCK_MODE".into(), mode.into())])),
        extras: Map::new(),
    }
}

fn test_skips_banner_captures_stderr_and_lists_tools(exe: &str) {
    let entry = stdio_entry("mock-ok", exe, "ok");
    let res = probe_entry(&entry, Duration::from_secs(5));
    assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
    assert_eq!(res.protocol_version.as_deref(), Some("2024-11-05"));
    assert_eq!(res.server_name.as_deref(), Some("mock-stdio"));
    assert_eq!(res.server_version.as_deref(), Some("0.1.0"));
    assert_eq!(res.tools.len(), 2);
    assert_eq!(res.tools[0].name, "read_file");
    assert_eq!(res.tools[0].required_params, vec!["path"]);
    assert_eq!(res.tools[0].all_params, vec!["encoding", "path"]);
    assert_eq!(res.resources.len(), 1);
    assert_eq!(res.prompts.len(), 1);
    assert!(
        res.stderr_log.contains("mock-diag: server initialized"),
        "stderr_log={}",
        res.stderr_log
    );
    assert!(
        res.stderr_log
            .contains("Starting mock MCP server banner..."),
        "expected banner in diagnostics: {}",
        res.stderr_log
    );
}

fn test_caps_stderr_at_64_kib(exe: &str) {
    let entry = stdio_entry("mock-flood", exe, "stderr_flood");
    let res = probe_entry(&entry, Duration::from_secs(5));
    assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
    assert!(
        res.stderr_log.contains("truncated"),
        "expected truncation marker, len={}",
        res.stderr_log.len()
    );
    assert!(
        res.stderr_log.len() <= 65_536 + 64,
        "stderr_log exceeded cap: {}",
        res.stderr_log.len()
    );
}

fn test_times_out_and_terminates_hanging_child(exe: &str) {
    let entry = stdio_entry("mock-hang", exe, "hang");
    let start = Instant::now();
    let res = probe_entry(&entry, Duration::from_millis(300));
    let elapsed = start.elapsed();

    assert_eq!(res.status, ProbeStatus::TimedOut, "{res:?}");
    assert!(
        elapsed < Duration::from_secs(5),
        "probe hung too long: {elapsed:?}"
    );
    let port_line = res
        .stderr_log
        .lines()
        .find_map(|line| line.strip_prefix("HOLD_PORT="))
        .expect("expected HOLD_PORT line in stderr_log");
    let port: u16 = port_line.trim().parse().expect("valid port");
    // Give the OS a brief moment to release the closed socket on busy CI hosts.
    let mut released = false;
    for _ in 0..10 {
        if TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(100),
        )
        .is_err()
        {
            released = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        released,
        "hanging child still holds port {port} after timeout"
    );
}

#[cfg(windows)]
fn test_windows_cmd_shim_resolution(exe: &str) {
    let dir = tempfile::tempdir().unwrap();
    let shim_base = dir.path().join("mock-shim");
    let shim_cmd = dir.path().join("mock-shim.cmd");
    std::fs::write(&shim_cmd, format!("@echo off\r\n\"{exe}\"\r\n")).unwrap();

    let entry = stdio_entry("mock-shim", shim_base.to_str().unwrap(), "ok");
    let res = probe_entry(&entry, Duration::from_secs(5));
    assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
    assert_eq!(res.tools.len(), 2);
}

#[cfg(windows)]
fn test_windows_cmd_shim_prefers_cmd_over_posix_sibling(exe: &str) {
    let dir = tempfile::tempdir().unwrap();
    let posix_shim = dir.path().join("codegraph-mock");
    let cmd_shim = dir.path().join("codegraph-mock.cmd");
    std::fs::write(&posix_shim, "#!/bin/sh\necho posix shim\n").unwrap();
    std::fs::write(&cmd_shim, format!("@echo off\r\n\"{exe}\"\r\n")).unwrap();

    let entry = stdio_entry("codegraph-mock", posix_shim.to_str().unwrap(), "ok");
    let res = probe_entry(&entry, Duration::from_secs(5));
    assert_eq!(res.status, ProbeStatus::Connected, "{res:?}");
    assert_eq!(res.tools.len(), 2);
}

#[cfg(windows)]
fn test_windows_cmd_shim_terminates_hanging_grandchild(exe: &str) {
    let dir = tempfile::tempdir().unwrap();
    let shim_cmd = dir.path().join("hang-shim.cmd");
    std::fs::write(&shim_cmd, format!("@echo off\r\n\"{exe}\"\r\n")).unwrap();

    let entry = stdio_entry("mock-shim-hang", shim_cmd.to_str().unwrap(), "hang");
    let start = Instant::now();
    let res = probe_entry(&entry, Duration::from_millis(300));
    let elapsed = start.elapsed();

    assert_eq!(res.status, ProbeStatus::TimedOut, "{res:?}");
    assert!(
        elapsed < Duration::from_secs(5),
        "cmd shim probe hung too long: {elapsed:?}"
    );
    let port_line = res
        .stderr_log
        .lines()
        .find_map(|line| line.strip_prefix("HOLD_PORT="))
        .expect("expected HOLD_PORT line in stderr_log");
    let port: u16 = port_line.trim().parse().expect("valid port");
    let mut released = false;
    for _ in 0..10 {
        if TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(100),
        )
        .is_err()
        {
            released = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        released,
        "hanging grandchild spawned by .cmd shim still holds port {port} after timeout"
    );
}

fn run_tests() {
    let exe = std::env::current_exe().expect("current_exe");
    let exe_str = exe.to_str().expect("utf-8 exe path");
    test_skips_banner_captures_stderr_and_lists_tools(exe_str);
    test_caps_stderr_at_64_kib(exe_str);
    test_times_out_and_terminates_hanging_child(exe_str);
    #[cfg(windows)]
    test_windows_cmd_shim_resolution(exe_str);
    #[cfg(windows)]
    test_windows_cmd_shim_prefers_cmd_over_posix_sibling(exe_str);
    #[cfg(windows)]
    test_windows_cmd_shim_terminates_hanging_grandchild(exe_str);
    println!("runtime_ops_stdio: all tests passed");
}
