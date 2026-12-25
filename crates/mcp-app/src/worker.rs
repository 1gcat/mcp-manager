use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mcp_core::domain::{DocRef, McpEntry};
use mcp_core::git::{
    self, GitRepoStatus, RestoreItemResult, RestoreSelection, SnapshotChange, SnapshotCommit,
};
use mcp_core::runtime_ops::{self, ProbeResult};
use mcp_core::scan;
use mcp_core::updater::{self, CheckTrigger, UpdateCheckOutcome};

pub const MIN_SCAN_INTERVAL_MS: u64 = 2_000;
const MAX_PROBE_CONCURRENCY: usize = 4;
const GIT_HISTORY_LIMIT: usize = 100;
const STARTUP_UPDATE_DELAY: Duration = Duration::from_secs(5);

type UpdateCheckFn = Arc<dyn Fn() -> Result<UpdateCheckOutcome, String> + Send + Sync>;

struct CoordinatorConfig {
    data_root: PathBuf,
    initial_scan_interval_ms: u64,
    check_update_on_startup: bool,
    startup_update_delay: Duration,
    update_checker: UpdateCheckFn,
}

#[derive(Debug)]
pub enum WorkerCommand {
    Rescan,
    UpdateScanInterval(u64),
    ProbeOne {
        doc_key: String,
        entry: McpEntry,
        timeout_ms: u64,
    },
    ProbeAll {
        doc_key: String,
        entries: Vec<McpEntry>,
        timeout_ms: u64,
    },
    CancelProbes,
    GitRefreshStatus(Vec<DocRef>),
    GitCreateSnapshot {
        docs: Vec<DocRef>,
        message: String,
    },
    GitLoadHistory,
    GitDiffCommit {
        docs: Vec<DocRef>,
        sha: String,
    },
    GitSetRemote(String),
    GitPush,
    GitPull,
    GitRestore {
        docs: Vec<DocRef>,
        sha: String,
        selected: Vec<RestoreSelection>,
    },
    GitDeleteSnapshot {
        sha: String,
    },
    CheckForUpdates {
        trigger: CheckTrigger,
    },
    SetCheckUpdateOnStartup(bool),
}

#[derive(Debug)]
pub enum WorkerEvent {
    Scanned(Result<Vec<DocRef>, String>),
    ProbeStarted {
        doc_key: String,
        entry_name: String,
    },
    ProbeFinished {
        doc_key: String,
        result: ProbeResult,
    },
    BatchFinished {
        doc_key: String,
    },
    GitStatusLoaded(Result<GitRepoStatus, String>),
    GitSnapshotCreated(Result<SnapshotCommit, String>),
    GitHistoryLoaded(Result<Vec<SnapshotCommit>, String>),
    GitDiffLoaded {
        sha: String,
        result: Result<Vec<SnapshotChange>, String>,
    },
    GitRemoteOpFinished {
        op: &'static str,
        result: Result<String, String>,
    },
    GitRestored(Result<Vec<RestoreItemResult>, String>),
    GitSnapshotDeleted {
        sha: String,
        result: Result<(), String>,
    },
    UpdateCheckStarted {
        trigger: CheckTrigger,
    },
    UpdateCheckFinished {
        trigger: CheckTrigger,
        result: Result<UpdateCheckOutcome, String>,
    },
}

enum CoordinatorMsg {
    Command(Box<WorkerCommand>),
    Shutdown,
}

enum GitJob {
    RefreshStatus(Vec<DocRef>),
    CreateSnapshot {
        docs: Vec<DocRef>,
        message: String,
    },
    LoadHistory,
    DiffCommit {
        docs: Vec<DocRef>,
        sha: String,
    },
    SetRemote(String),
    Push,
    Pull,
    Restore {
        docs: Vec<DocRef>,
        sha: String,
        selected: Vec<RestoreSelection>,
    },
    DeleteSnapshot(String),
}

pub struct WorkerHandle {
    cmd_tx: Sender<CoordinatorMsg>,
    event_rx: Receiver<WorkerEvent>,
    active_cancel: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>>,
    coordinator: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn start(
        data_root: PathBuf,
        initial_scan_interval_ms: u64,
        check_update_on_startup: bool,
        waker: cpui::Waker,
    ) -> Self {
        let update_checker: UpdateCheckFn =
            Arc::new(|| updater::check_for_updates(env!("CARGO_PKG_VERSION")));
        Self::start_with_config(
            CoordinatorConfig {
                data_root,
                initial_scan_interval_ms,
                check_update_on_startup,
                startup_update_delay: STARTUP_UPDATE_DELAY,
                update_checker,
            },
            waker,
        )
    }

    fn start_with_config(config: CoordinatorConfig, waker: cpui::Waker) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<CoordinatorMsg>();
        let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
        let active_cancel: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let active_cancel_worker = Arc::clone(&active_cancel);

        let coordinator = thread::spawn(move || {
            run_coordinator(config, cmd_rx, event_tx, waker, active_cancel_worker);
        });

        Self {
            cmd_tx,
            event_rx,
            active_cancel,
            coordinator: Some(coordinator),
        }
    }

    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.cmd_tx.send(CoordinatorMsg::Command(Box::new(cmd)));
    }

    pub fn try_recv_all(&self) -> Vec<WorkerEvent> {
        self.event_rx.try_iter().collect()
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active_cancel.lock()
            && let Some(cancel) = guard.take()
        {
            cancel.store(true, Ordering::Relaxed);
        }
        let _ = self.cmd_tx.send(CoordinatorMsg::Shutdown);
        if let Some(handle) = self.coordinator.take() {
            let _ = handle.join();
        }
    }
}

fn emit(event_tx: &Sender<WorkerEvent>, waker: &cpui::Waker, event: WorkerEvent) {
    if event_tx.send(event).is_ok() {
        waker.wake();
    }
}

fn run_scan(data_root: &std::path::Path, event_tx: &Sender<WorkerEvent>, waker: &cpui::Waker) {
    let result = scan::scan_all(data_root).map_err(|err| {
        tracing::warn!(error = %err, "background scan failed");
        err.to_string()
    });
    if let Ok(docs) = &result {
        tracing::debug!(docs = docs.len(), "background scan finished");
    }
    emit(event_tx, waker, WorkerEvent::Scanned(result));
}

fn cancel_active_batch(slot: &Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>>) {
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(prev) = guard.take() {
        prev.store(true, Ordering::Relaxed);
    }
}

fn replace_active_batch(slot: &Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>>) -> Arc<AtomicBool> {
    let next = Arc::new(AtomicBool::new(false));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(prev) = guard.replace(Arc::clone(&next)) {
        prev.store(true, Ordering::Relaxed);
    }
    next
}

fn run_git_worker(
    data_root: PathBuf,
    git_rx: Receiver<GitJob>,
    event_tx: Sender<WorkerEvent>,
    waker: cpui::Waker,
) {
    while let Ok(job) = git_rx.recv() {
        match job {
            GitJob::RefreshStatus(docs) => {
                let result = git::git_status(&data_root, &docs).map_err(|err| err.to_string());
                emit(&event_tx, &waker, WorkerEvent::GitStatusLoaded(result));
            }
            GitJob::CreateSnapshot { docs, message } => {
                let result = git::create_snapshot(&data_root, &docs, &message).map_err(|err| {
                    tracing::error!(error = %err, "git snapshot creation failed");
                    err.to_string()
                });
                if let Ok(commit) = &result {
                    tracing::info!(sha = %commit.short_sha, items = commit.item_count, "git snapshot created");
                }
                emit(&event_tx, &waker, WorkerEvent::GitSnapshotCreated(result));
            }
            GitJob::LoadHistory => {
                let result =
                    git::list_snapshots(&data_root, GIT_HISTORY_LIMIT).map_err(|e| e.to_string());
                emit(&event_tx, &waker, WorkerEvent::GitHistoryLoaded(result));
            }
            GitJob::DiffCommit { docs, sha } => {
                let result = git::diff_snapshot_against_live(&data_root, &docs, &sha)
                    .map_err(|err| err.to_string());
                emit(
                    &event_tx,
                    &waker,
                    WorkerEvent::GitDiffLoaded { sha, result },
                );
            }
            GitJob::SetRemote(url) => {
                let result = git::set_remote(&data_root, &url)
                    .map(|()| url)
                    .map_err(|err| err.to_string());
                emit(
                    &event_tx,
                    &waker,
                    WorkerEvent::GitRemoteOpFinished {
                        op: "set_remote",
                        result,
                    },
                );
            }
            GitJob::Push => {
                let result = git::push(&data_root).map_err(|err| err.to_string());
                emit(
                    &event_tx,
                    &waker,
                    WorkerEvent::GitRemoteOpFinished { op: "push", result },
                );
            }
            GitJob::Pull => {
                let result = git::pull(&data_root).map_err(|err| err.to_string());
                emit(
                    &event_tx,
                    &waker,
                    WorkerEvent::GitRemoteOpFinished { op: "pull", result },
                );
            }
            GitJob::Restore {
                docs,
                sha,
                selected,
            } => {
                let result = git::restore_items(&data_root, &docs, &sha, &selected)
                    .map_err(|err| err.to_string());
                emit(&event_tx, &waker, WorkerEvent::GitRestored(result));
            }
            GitJob::DeleteSnapshot(sha) => {
                let result = git::delete_snapshot(&data_root, &sha).map_err(|err| {
                    tracing::error!(sha = %sha, error = %err, "git snapshot deletion failed");
                    err.to_string()
                });
                emit(
                    &event_tx,
                    &waker,
                    WorkerEvent::GitSnapshotDeleted { sha, result },
                );
            }
        }
    }
}

struct ScanScheduler {
    interval: Duration,
    next_scan_at: Instant,
}

impl ScanScheduler {
    fn new(interval_ms: u64, now: Instant) -> Self {
        let interval = Duration::from_millis(interval_ms.max(MIN_SCAN_INTERVAL_MS));
        Self {
            interval,
            next_scan_at: now + interval,
        }
    }

    fn remaining(&self, now: Instant) -> Duration {
        self.next_scan_at.saturating_duration_since(now)
    }

    fn reset(&mut self, now: Instant) {
        self.next_scan_at = now + self.interval;
    }

    fn set_interval(&mut self, interval_ms: u64, now: Instant) {
        self.interval = Duration::from_millis(interval_ms.max(MIN_SCAN_INTERVAL_MS));
        self.next_scan_at = now + self.interval;
    }
}

struct StartupUpdateTimer {
    due_at: Option<Instant>,
}

impl StartupUpdateTimer {
    #[cfg(test)]
    fn new(enabled: bool, now: Instant) -> Self {
        Self::with_delay(enabled, now, STARTUP_UPDATE_DELAY)
    }

    fn with_delay(enabled: bool, now: Instant, delay: Duration) -> Self {
        Self {
            due_at: enabled.then(|| now + delay),
        }
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.due_at.map(|due| due.saturating_duration_since(now))
    }

    fn is_due(&self, now: Instant) -> bool {
        self.due_at.is_some_and(|due| now >= due)
    }

    fn cancel(&mut self) {
        self.due_at = None;
    }
}

struct FlagResetGuard(Arc<AtomicBool>);

impl Drop for FlagResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn spawn_update_check(
    trigger: CheckTrigger,
    update_in_flight: &Arc<AtomicBool>,
    event_tx: &Sender<WorkerEvent>,
    waker: &cpui::Waker,
    checker: &UpdateCheckFn,
) {
    let checker = Arc::clone(checker);
    spawn_update_check_with(trigger, update_in_flight, event_tx, waker, move || {
        checker()
    });
}

fn spawn_update_check_with<F>(
    trigger: CheckTrigger,
    update_in_flight: &Arc<AtomicBool>,
    event_tx: &Sender<WorkerEvent>,
    waker: &cpui::Waker,
    check_fn: F,
) where
    F: FnOnce() -> Result<UpdateCheckOutcome, String> + Send + 'static,
{
    if update_in_flight.swap(true, Ordering::AcqRel) {
        return;
    }
    emit(event_tx, waker, WorkerEvent::UpdateCheckStarted { trigger });
    let guard = FlagResetGuard(Arc::clone(update_in_flight));
    let tx = event_tx.clone();
    let w = waker.clone();
    thread::spawn(move || {
        let guard = guard;
        let result = check_fn();
        drop(guard);
        emit(
            &tx,
            &w,
            WorkerEvent::UpdateCheckFinished { trigger, result },
        );
    });
}

fn run_coordinator(
    config: CoordinatorConfig,
    cmd_rx: Receiver<CoordinatorMsg>,
    event_tx: Sender<WorkerEvent>,
    waker: cpui::Waker,
    active_cancel: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>>,
) {
    let CoordinatorConfig {
        data_root,
        initial_scan_interval_ms,
        check_update_on_startup,
        startup_update_delay,
        update_checker,
    } = config;

    let (git_tx, git_rx) = mpsc::channel::<GitJob>();
    let git_root = data_root.clone();
    let git_events = event_tx.clone();
    let git_waker = waker.clone();
    let git_thread = thread::spawn(move || {
        run_git_worker(git_root, git_rx, git_events, git_waker);
    });

    let batch_gen = AtomicU64::new(0);
    let latest_gen_by_doc: Arc<std::sync::Mutex<HashMap<String, u64>>> =
        Arc::new(std::sync::Mutex::new(HashMap::new()));
    let update_in_flight = Arc::new(AtomicBool::new(false));

    // Kick off an initial scan as soon as the worker starts.
    run_scan(&data_root, &event_tx, &waker);
    let now = Instant::now();
    let mut scheduler = ScanScheduler::new(initial_scan_interval_ms, now);
    let mut startup_update_timer =
        StartupUpdateTimer::with_delay(check_update_on_startup, now, startup_update_delay);

    loop {
        let now = Instant::now();
        let scan_wait = scheduler.remaining(now);
        let wait = match startup_update_timer.remaining(now) {
            Some(upd_wait) => scan_wait.min(upd_wait),
            None => scan_wait,
        };
        match cmd_rx.recv_timeout(wait) {
            Ok(CoordinatorMsg::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                let tick_now = Instant::now();
                if startup_update_timer.is_due(tick_now) {
                    startup_update_timer.cancel();
                    spawn_update_check(
                        CheckTrigger::Startup,
                        &update_in_flight,
                        &event_tx,
                        &waker,
                        &update_checker,
                    );
                }
                if scheduler.remaining(tick_now).is_zero() {
                    run_scan(&data_root, &event_tx, &waker);
                    scheduler.reset(Instant::now());
                }
            }
            Ok(CoordinatorMsg::Command(cmd)) => match *cmd {
                WorkerCommand::Rescan => {
                    run_scan(&data_root, &event_tx, &waker);
                    scheduler.reset(Instant::now());
                }
                WorkerCommand::UpdateScanInterval(ms) => {
                    scheduler.set_interval(ms, Instant::now());
                }
                WorkerCommand::ProbeOne {
                    doc_key,
                    entry,
                    timeout_ms,
                } => {
                    let entry_name = entry.name.clone();
                    emit(
                        &event_tx,
                        &waker,
                        WorkerEvent::ProbeStarted {
                            doc_key: doc_key.clone(),
                            entry_name,
                        },
                    );
                    let tx = event_tx.clone();
                    let w = waker.clone();
                    thread::spawn(move || {
                        let result =
                            runtime_ops::probe_entry(&entry, Duration::from_millis(timeout_ms));
                        emit(&tx, &w, WorkerEvent::ProbeFinished { doc_key, result });
                    });
                }
                WorkerCommand::ProbeAll {
                    doc_key,
                    entries,
                    timeout_ms,
                } => {
                    let cancel = replace_active_batch(&active_cancel);
                    let my_gen = batch_gen.fetch_add(1, Ordering::SeqCst) + 1;
                    {
                        let mut guard = match latest_gen_by_doc.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.insert(doc_key.clone(), my_gen);
                    }
                    let gen_map = Arc::clone(&latest_gen_by_doc);
                    for entry in &entries {
                        emit(
                            &event_tx,
                            &waker,
                            WorkerEvent::ProbeStarted {
                                doc_key: doc_key.clone(),
                                entry_name: entry.name.clone(),
                            },
                        );
                    }
                    let tx = event_tx.clone();
                    let w = waker.clone();
                    let batch_doc_key = doc_key.clone();
                    thread::spawn(move || {
                        let cb_tx = tx.clone();
                        let cb_w = w.clone();
                        let cb_doc_key = batch_doc_key.clone();
                        runtime_ops::probe_batch(
                            entries,
                            Duration::from_millis(timeout_ms),
                            MAX_PROBE_CONCURRENCY,
                            cancel,
                            move |result| {
                                emit(
                                    &cb_tx,
                                    &cb_w,
                                    WorkerEvent::ProbeFinished {
                                        doc_key: cb_doc_key.clone(),
                                        result,
                                    },
                                );
                            },
                        );
                        // Emit BatchFinished if this batch is still the latest one for its own doc.
                        // Superseding doc A with doc B cancels doc A while leaving doc A's gen intact
                        // so doc A still clears its unfinished Testing entries cleanly.
                        let should_finish = {
                            let mut guard = match gen_map.lock() {
                                Ok(guard) => guard,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            if guard.get(&batch_doc_key).copied() == Some(my_gen) {
                                guard.remove(&batch_doc_key);
                                true
                            } else {
                                false
                            }
                        };
                        if should_finish {
                            emit(
                                &tx,
                                &w,
                                WorkerEvent::BatchFinished {
                                    doc_key: batch_doc_key,
                                },
                            );
                        }
                    });
                }
                WorkerCommand::CancelProbes => {
                    cancel_active_batch(&active_cancel);
                }
                WorkerCommand::GitRefreshStatus(docs) => {
                    let _ = git_tx.send(GitJob::RefreshStatus(docs));
                }
                WorkerCommand::GitCreateSnapshot { docs, message } => {
                    let _ = git_tx.send(GitJob::CreateSnapshot { docs, message });
                }
                WorkerCommand::GitLoadHistory => {
                    let _ = git_tx.send(GitJob::LoadHistory);
                }
                WorkerCommand::GitDiffCommit { docs, sha } => {
                    let _ = git_tx.send(GitJob::DiffCommit { docs, sha });
                }
                WorkerCommand::GitSetRemote(url) => {
                    let _ = git_tx.send(GitJob::SetRemote(url));
                }
                WorkerCommand::GitPush => {
                    let _ = git_tx.send(GitJob::Push);
                }
                WorkerCommand::GitPull => {
                    let _ = git_tx.send(GitJob::Pull);
                }
                WorkerCommand::GitRestore {
                    docs,
                    sha,
                    selected,
                } => {
                    let _ = git_tx.send(GitJob::Restore {
                        docs,
                        sha,
                        selected,
                    });
                }
                WorkerCommand::GitDeleteSnapshot { sha } => {
                    let _ = git_tx.send(GitJob::DeleteSnapshot(sha));
                }
                WorkerCommand::CheckForUpdates { trigger } => {
                    if trigger == CheckTrigger::Manual {
                        startup_update_timer.cancel();
                    }
                    spawn_update_check(
                        trigger,
                        &update_in_flight,
                        &event_tx,
                        &waker,
                        &update_checker,
                    );
                }
                WorkerCommand::SetCheckUpdateOnStartup(enabled) => {
                    if !enabled {
                        startup_update_timer.cancel();
                    }
                }
            },
        }
    }

    cancel_active_batch(&active_cancel);
    drop(git_tx);
    let _ = git_thread.join();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_for_scan(handle: &WorkerHandle, timeout: Duration) -> Result<Vec<DocRef>, String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            for ev in handle.try_recv_all() {
                if let WorkerEvent::Scanned(res) = ev {
                    return res;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for WorkerEvent::Scanned");
    }

    #[test]
    fn scan_scheduler_preserves_deadline_until_reset_or_interval_change() {
        let start = Instant::now();
        let mut scheduler = ScanScheduler::new(10_000, start);
        let after_3s = start + Duration::from_secs(3);
        assert_eq!(scheduler.remaining(after_3s), Duration::from_secs(7));

        let past_due = start + Duration::from_secs(12);
        assert_eq!(scheduler.remaining(past_due), Duration::ZERO);

        scheduler.reset(past_due);
        assert_eq!(scheduler.remaining(past_due), Duration::from_secs(10));

        let later = past_due + Duration::from_secs(4);
        scheduler.set_interval(500, later);
        assert_eq!(
            scheduler.remaining(later),
            Duration::from_millis(MIN_SCAN_INTERVAL_MS)
        );
    }

    #[test]
    fn worker_emits_batch_finished_for_superseded_other_doc_batch() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        use mcp_core::domain::Transport;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for mut stream in listener.incoming().take(2).flatten() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                thread::sleep(Duration::from_millis(80));
                let body = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"s","version":"1"}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let tmp =
            std::env::temp_dir().join(format!("mcp-app-worker-supersede-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        mcp_core::paths::ensure_data_layout_at(&tmp).unwrap();

        let waker = cpui::Waker::new(|| {});
        let handle = WorkerHandle::start(tmp.clone(), 60_000, false, waker);
        let _ = wait_for_scan(&handle, Duration::from_secs(5)).expect("initial scan ok");

        let mk_entry = |name: &str| McpEntry {
            name: name.into(),
            transport: Transport::Http,
            command: None,
            args: None,
            url: Some(format!("http://{addr}/mcp")),
            headers: None,
            env: None,
            extras: Default::default(),
        };

        handle.send(WorkerCommand::ProbeAll {
            doc_key: "agent:a".into(),
            entries: vec![mk_entry("a1"), mk_entry("a2"), mk_entry("a3")],
            timeout_ms: 2_000,
        });
        thread::sleep(Duration::from_millis(15));
        handle.send(WorkerCommand::ProbeAll {
            doc_key: "agent:b".into(),
            entries: vec![mk_entry("b1")],
            timeout_ms: 2_000,
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut finished = Vec::new();
        while Instant::now() < deadline && finished.len() < 2 {
            for ev in handle.try_recv_all() {
                if let WorkerEvent::BatchFinished { doc_key } = ev {
                    finished.push(doc_key);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            finished.contains(&"agent:a".to_string()),
            "finished={finished:?}"
        );
        assert!(
            finished.contains(&"agent:b".to_string()),
            "finished={finished:?}"
        );

        drop(handle);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn worker_emits_initial_and_manual_rescan_and_wakes_and_drops_cleanly() {
        let tmp = std::env::temp_dir().join(format!("mcp-app-worker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        mcp_core::paths::ensure_data_layout_at(&tmp).unwrap();

        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_clone = Arc::clone(&wakes);
        let waker = cpui::Waker::new(move || {
            wakes_clone.fetch_add(1, Ordering::SeqCst);
        });

        let handle = WorkerHandle::start(tmp.clone(), 60_000, false, waker);
        let first = wait_for_scan(&handle, Duration::from_secs(5)).expect("initial scan ok");
        assert!(first.len() >= 12);

        handle.send(WorkerCommand::Rescan);
        let second = wait_for_scan(&handle, Duration::from_secs(5)).expect("manual rescan ok");
        assert!(second.len() >= 12);
        assert!(wakes.load(Ordering::SeqCst) >= 2);

        drop(handle);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn startup_update_scheduler_respects_cancel_and_manual_override() {
        let start = Instant::now();
        let mut disabled = StartupUpdateTimer::new(false, start);
        assert_eq!(disabled.remaining(start), None);
        assert!(!disabled.is_due(start + STARTUP_UPDATE_DELAY));
        disabled.cancel();

        let mut timer = StartupUpdateTimer::new(true, start);
        assert_eq!(timer.remaining(start), Some(STARTUP_UPDATE_DELAY));
        assert!(!timer.is_due(start + Duration::from_secs(4)));
        assert!(timer.is_due(start + STARTUP_UPDATE_DELAY));

        timer.cancel();
        assert_eq!(timer.remaining(start + STARTUP_UPDATE_DELAY), None);
        assert!(!timer.is_due(start + STARTUP_UPDATE_DELAY));
    }

    #[test]
    fn worker_drop_exits_promptly_with_pending_startup_update_timer() {
        let tmp =
            std::env::temp_dir().join(format!("mcp-app-worker-update-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        mcp_core::paths::ensure_data_layout_at(&tmp).unwrap();

        let waker = cpui::Waker::new(|| {});
        let handle = WorkerHandle::start(tmp.clone(), 60_000, true, waker);
        let _ = wait_for_scan(&handle, Duration::from_secs(5)).expect("initial scan ok");

        let before_drop = Instant::now();
        drop(handle);
        assert!(
            before_drop.elapsed() < Duration::from_secs(1),
            "dropping WorkerHandle with a pending startup update timer must exit promptly"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn spawn_update_check_clears_in_flight_flag_before_emitting_finished() {
        let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
        let (wake_tx, wake_rx) = mpsc::channel::<bool>();
        let update_in_flight = Arc::new(AtomicBool::new(false));

        let flag_for_waker = Arc::clone(&update_in_flight);
        let waker = cpui::Waker::new(move || {
            let _ = wake_tx.send(flag_for_waker.load(Ordering::Acquire));
        });

        spawn_update_check_with(
            CheckTrigger::Manual,
            &update_in_flight,
            &event_tx,
            &waker,
            || Ok(UpdateCheckOutcome::UpToDate),
        );

        let ev1 = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            ev1,
            WorkerEvent::UpdateCheckStarted {
                trigger: CheckTrigger::Manual
            }
        ));
        let in_flight_at_start_wake = wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(in_flight_at_start_wake);

        let ev2 = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            ev2,
            WorkerEvent::UpdateCheckFinished {
                trigger: CheckTrigger::Manual,
                result: Ok(UpdateCheckOutcome::UpToDate)
            }
        ));
        assert!(
            !update_in_flight.load(Ordering::Acquire),
            "update_in_flight must already be cleared when UpdateCheckFinished is received"
        );
        let in_flight_at_finish_wake = wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            !in_flight_at_finish_wake,
            "update_in_flight must be cleared before UpdateCheckFinished wakes the UI"
        );

        // Immediate retry after UpdateCheckFinished must not be dropped.
        spawn_update_check_with(
            CheckTrigger::Manual,
            &update_in_flight,
            &event_tx,
            &waker,
            || Err("retry ran".into()),
        );
        let ev3 = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ev3, WorkerEvent::UpdateCheckStarted { .. }));
        let ev4 = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            ev4,
            WorkerEvent::UpdateCheckFinished {
                result: Err(ref msg),
                ..
            } if msg == "retry ran"
        ));
    }

    #[test]
    fn worker_coordinator_cancels_startup_check_and_deduplicates_concurrent_checks() {
        let tmp = std::env::temp_dir().join(format!(
            "mcp-app-worker-update-coord-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        mcp_core::paths::ensure_data_layout_at(&tmp).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = mpsc::channel::<usize>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));

        let calls_for_cb = Arc::clone(&calls);
        let release_for_cb = Arc::clone(&release_rx);
        let checker: UpdateCheckFn = Arc::new(move || {
            let n = calls_for_cb.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = entered_tx.send(n);
            let _ = release_for_cb
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3));
            Ok(UpdateCheckOutcome::UpToDate)
        });

        let waker = cpui::Waker::new(|| {});
        let handle = WorkerHandle::start_with_config(
            CoordinatorConfig {
                data_root: tmp.clone(),
                initial_scan_interval_ms: 60_000,
                check_update_on_startup: true,
                startup_update_delay: Duration::from_millis(80),
                update_checker: checker,
            },
            waker,
        );
        let _ = wait_for_scan(&handle, Duration::from_secs(5)).expect("initial scan ok");

        // 1. Disabling startup checks before the delay expires cancels the startup check.
        handle.send(WorkerCommand::SetCheckUpdateOnStartup(false));
        thread::sleep(Duration::from_millis(150));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            handle.try_recv_all().is_empty(),
            "disabled startup check must not emit update events"
        );

        // 2. Concurrent manual checks deduplicate while one check is in flight.
        handle.send(WorkerCommand::CheckForUpdates {
            trigger: CheckTrigger::Manual,
        });
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        handle.send(WorkerCommand::CheckForUpdates {
            trigger: CheckTrigger::Manual,
        });
        thread::sleep(Duration::from_millis(40));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Release first check and wait for its completion event.
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut finished_count = 0usize;
        while Instant::now() < deadline && finished_count == 0 {
            for ev in handle.try_recv_all() {
                if matches!(ev, WorkerEvent::UpdateCheckFinished { .. }) {
                    finished_count += 1;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(finished_count, 1);

        // 3. A subsequent manual check after completion succeeds and runs once more.
        handle.send(WorkerCommand::CheckForUpdates {
            trigger: CheckTrigger::Manual,
        });
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && finished_count < 2 {
            for ev in handle.try_recv_all() {
                if matches!(ev, WorkerEvent::UpdateCheckFinished { .. }) {
                    finished_count += 1;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(finished_count, 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        drop(handle);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
