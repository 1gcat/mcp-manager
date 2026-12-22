use std::error::Error;
use std::io::{IsTerminal, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tracing::Subscriber;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::time::ChronoLocal;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::app_config::{MAX_LOG_MAX_FILES, MIN_LOG_MAX_FILES, load_app_config};
use crate::domain::{LogConfig, LogRotation};
use crate::error::{AppError, AppResult};

pub const DEFAULT_DEV_LOG_FILTER: &str = "mcp_core=debug,mcp_app=debug,info";
pub const DEFAULT_RELEASE_LOG_FILTER: &str = "info";

const LOG_FILE_PREFIX: &str = "mcp-manager";
const LOG_FILE_SUFFIX: &str = "log";

static PANIC_LOG_TARGET: OnceLock<(PathBuf, LogRotation)> = OnceLock::new();

/// Guard keeping the non-blocking file appender background thread alive.
///
/// Hold this value in `main()` for the lifetime of the process so buffered log
/// lines are flushed cleanly to disk before exit.
#[must_use = "dropping LogGuard stops background file log flushing"]
pub struct LogGuard {
    worker: Option<WorkerGuard>,
}

impl LogGuard {
    pub fn is_active(&self) -> bool {
        self.worker.is_some()
    }
}

pub fn init() -> AppResult<LogGuard> {
    crate::paths::ensure_data_layout()?;
    let data_root = crate::paths::data_dir()?;
    let log_cfg = load_app_config(&data_root)
        .map(|cfg| cfg.logging)
        .unwrap_or_default();
    init_with_config(&data_root, &log_cfg, cfg!(debug_assertions))
}

pub fn init_with_dirs(data_root: &Path, dev: bool) -> AppResult<LogGuard> {
    init_with_config(data_root, &LogConfig::default(), dev)
}

pub fn init_with_config(data_root: &Path, config: &LogConfig, dev: bool) -> AppResult<LogGuard> {
    let log_dir = data_root.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let _ = PANIC_LOG_TARGET.set((log_dir.clone(), config.rotation));

    let rust_log = std::env::var("RUST_LOG").ok();
    let stderr_is_tty = std::io::stderr().is_terminal();
    let (subscriber, guard) = build_subscriber(
        &log_dir,
        config,
        dev,
        rust_log.as_deref(),
        std::io::stderr,
        stderr_is_tty,
    )?;

    let active_guard = match subscriber.try_init() {
        Ok(()) => guard,
        Err(err) if subscriber_already_initialized(&err) => LogGuard { worker: None },
        Err(err) => {
            return Err(AppError::Message(format!(
                "failed to initialize tracing subscriber: {err}"
            )));
        }
    };

    install_panic_hook();
    Ok(active_guard)
}

fn to_appender_rotation(rotation: LogRotation) -> Rotation {
    match rotation {
        LogRotation::Daily => Rotation::DAILY,
        LogRotation::Hourly => Rotation::HOURLY,
        LogRotation::Weekly => Rotation::WEEKLY,
        LogRotation::Minutely => Rotation::MINUTELY,
        LogRotation::Never => Rotation::NEVER,
    }
}

pub fn resolve_filter_directive(rust_log: Option<&str>, config: &LogConfig, dev: bool) -> String {
    if let Some(env_val) = rust_log.map(str::trim).filter(|s| !s.is_empty()) {
        return env_val.to_string();
    }
    if let Some(cfg_val) = config
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return cfg_val.to_string();
    }
    if dev {
        DEFAULT_DEV_LOG_FILTER.to_string()
    } else {
        DEFAULT_RELEASE_LOG_FILTER.to_string()
    }
}

fn build_env_filter(rust_log: Option<&str>, config: &LogConfig, dev: bool) -> EnvFilter {
    let directive = resolve_filter_directive(rust_log, config, dev);
    EnvFilter::try_new(&directive).unwrap_or_else(|err| {
        let fallback = if dev {
            DEFAULT_DEV_LOG_FILTER
        } else {
            DEFAULT_RELEASE_LOG_FILTER
        };
        eprintln!("invalid log filter `{directive}` ({err}); falling back to `{fallback}`");
        EnvFilter::new(fallback)
    })
}

pub fn build_rolling_file_appender(
    log_dir: &Path,
    config: &LogConfig,
) -> AppResult<RollingFileAppender> {
    let mut builder = RollingFileAppender::builder()
        .rotation(to_appender_rotation(config.rotation))
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix(LOG_FILE_SUFFIX);

    if config.rotation != LogRotation::Never {
        let max_files = config.max_files.clamp(MIN_LOG_MAX_FILES, MAX_LOG_MAX_FILES);
        builder = builder.max_log_files(max_files);
    }

    builder
        .build(log_dir)
        .map_err(|err| AppError::Message(format!("failed to initialize rolling log file: {err}")))
}

fn build_subscriber<W>(
    log_dir: &Path,
    config: &LogConfig,
    dev: bool,
    rust_log: Option<&str>,
    console_writer: W,
    console_ansi: bool,
) -> AppResult<(impl Subscriber + Send + Sync, LogGuard)>
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let file_appender = build_rolling_file_appender(log_dir, config)?;
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = build_env_filter(rust_log, config, dev);

    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true)
        .with_thread_names(true)
        .with_timer(ChronoLocal::rfc_3339());

    let console_layer = config.console.then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(console_writer)
            .with_ansi(console_ansi)
            .with_target(true)
            .with_timer(ChronoLocal::rfc_3339())
    });

    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(console_layer);

    Ok((
        subscriber,
        LogGuard {
            worker: Some(guard),
        },
    ))
}

fn active_panic_log_path(log_dir: &Path, rotation: LogRotation) -> PathBuf {
    let now = chrono::Utc::now();
    let filename = match rotation {
        LogRotation::Never => format!("{LOG_FILE_PREFIX}.{LOG_FILE_SUFFIX}"),
        LogRotation::Daily | LogRotation::Weekly => {
            format!(
                "{LOG_FILE_PREFIX}.{}.{LOG_FILE_SUFFIX}",
                now.format("%Y-%m-%d")
            )
        }
        LogRotation::Hourly => {
            format!(
                "{LOG_FILE_PREFIX}.{}.{LOG_FILE_SUFFIX}",
                now.format("%Y-%m-%d-%H")
            )
        }
        LogRotation::Minutely => {
            format!(
                "{LOG_FILE_PREFIX}.{}.{LOG_FILE_SUFFIX}",
                now.format("%Y-%m-%d-%H-%M")
            )
        }
    };
    log_dir.join(filename)
}

fn install_panic_hook() {
    static HOOK_INSTALLED: OnceLock<()> = OnceLock::new();
    let _ = HOOK_INSTALLED.get_or_init(|| {
        std::panic::set_hook(Box::new(|info| {
            let (msg, location) = panic_message_and_location(info);
            if let Some((log_dir, rotation)) = PANIC_LOG_TARGET.get() {
                let path = active_panic_log_path(log_dir, *rotation);
                let _ = write_panic_log(&path, &msg, &location);
            }
            tracing::error!(%msg, %location, "panic");
            eprintln!("panic: {msg} at {location}");
        }));
    });
}

pub fn write_panic_log(log_path: &Path, msg: &str, location: &str) -> AppResult<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    writeln!(file, "panic: {msg} at {location}")?;
    Ok(())
}

fn subscriber_already_initialized(err: &(dyn Error + 'static)) -> bool {
    if err.downcast_ref::<SetGlobalDefaultError>().is_some() {
        return true;
    }
    if err
        .to_string()
        .contains("a global default trace dispatcher has already been set")
    {
        return true;
    }
    err.source().is_some_and(subscriber_already_initialized)
}

fn panic_message_and_location(info: &PanicHookInfo) -> (String, String) {
    let payload = info.payload();
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into());
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown".into());
    (msg, location)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;

    #[test]
    fn init_with_dirs_is_idempotent_when_subscriber_already_set() {
        let dir = tempfile::tempdir().unwrap();
        let g1 = init_with_dirs(dir.path(), true).unwrap();
        let g2 = init_with_dirs(dir.path(), true).unwrap();
        // Either g1 initialized the global subscriber or another test did first,
        // and the second call is always a no-op guard.
        assert!(!g2.is_active());
        drop(g1);
    }

    #[test]
    fn panic_hook_writes_to_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("mcp-manager.log");
        write_panic_log(&log_path, "boom-for-test", "test.rs:1:1").unwrap();
        let mut contents = String::new();
        fs::File::open(&log_path)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert!(contents.contains("boom-for-test"));
        assert!(contents.contains("panic: boom-for-test at test.rs:1:1"));
    }

    #[test]
    fn env_filter_precedence_uses_rust_log_then_config_then_mode_default() {
        use crate::domain::LogConfig;

        let cfg = LogConfig {
            level: Some("warn".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_filter_directive(Some("mcp_core=trace"), &cfg, false),
            "mcp_core=trace"
        );
        assert_eq!(resolve_filter_directive(Some("   "), &cfg, false), "warn");
        assert_eq!(resolve_filter_directive(None, &cfg, true), "warn");

        let default_cfg = LogConfig::default();
        assert_eq!(
            resolve_filter_directive(None, &default_cfg, true),
            DEFAULT_DEV_LOG_FILTER
        );
        assert_eq!(
            resolve_filter_directive(None, &default_cfg, false),
            DEFAULT_RELEASE_LOG_FILTER
        );
    }

    #[test]
    fn rolling_appender_creates_daily_log_and_prunes_beyond_max_files() {
        use crate::domain::{LogConfig, LogRotation};

        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(&log_dir).unwrap();

        for day in 1..=5 {
            let p = log_dir.join(format!("mcp-manager.2020-01-0{day}.log"));
            fs::write(&p, format!("old-{day}\n")).unwrap();
            // Sleep slightly so creation timestamps are distinct on Windows/macOS/Linux.
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        let cfg = LogConfig {
            rotation: LogRotation::Daily,
            max_files: 3,
            ..Default::default()
        };
        let mut appender = build_rolling_file_appender(&log_dir, &cfg).unwrap();
        writeln!(appender, "hello-daily-rotation").unwrap();
        appender.flush().unwrap();

        let entries: Vec<_> = fs::read_dir(&log_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("mcp-manager.") && name.ends_with(".log")
            })
            .collect();
        assert!(
            entries.len() <= 3,
            "expected at most 3 rotated log files, found {}",
            entries.len()
        );
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let active = log_dir.join(format!("mcp-manager.{today}.log"));
        assert!(active.is_file(), "expected daily log file {active:?}");
        assert!(
            fs::read_to_string(&active)
                .unwrap()
                .contains("hello-daily-rotation")
        );
    }

    #[test]
    fn rolling_appender_never_rotation_preserves_existing_file() {
        use crate::domain::{LogConfig, LogRotation};

        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(&log_dir).unwrap();
        let fixed = log_dir.join("mcp-manager.log");
        fs::write(&fixed, "existing-line\n").unwrap();

        let cfg = LogConfig {
            rotation: LogRotation::Never,
            max_files: 1,
            ..Default::default()
        };
        let mut appender = build_rolling_file_appender(&log_dir, &cfg).unwrap();
        writeln!(appender, "appended-line").unwrap();
        appender.flush().unwrap();

        let contents = fs::read_to_string(&fixed).unwrap();
        assert!(contents.contains("existing-line"));
        assert!(contents.contains("appended-line"));
    }

    #[test]
    fn dual_layer_subscriber_writes_to_both_console_and_rolling_file() {
        use std::sync::{Arc, Mutex};

        use crate::domain::{LogConfig, LogRotation};

        #[derive(Clone, Default)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);

        struct BufWriter(Arc<Mutex<Vec<u8>>>);

        impl Write for BufWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedBuf {
            type Writer = BufWriter;
            fn make_writer(&'a self) -> Self::Writer {
                BufWriter(Arc::clone(&self.0))
            }
        }

        // Case 1: console enabled + daily rotating file.
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(&log_dir).unwrap();
        let console_buf = SharedBuf::default();
        let cfg = LogConfig {
            level: Some("info".into()),
            console: true,
            rotation: LogRotation::Daily,
            max_files: 7,
        };
        let (subscriber, guard) =
            build_subscriber(&log_dir, &cfg, false, None, console_buf.clone(), false).unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("dual-sink-event-visible");
        });
        drop(guard);

        let console_out = String::from_utf8(console_buf.0.lock().unwrap().clone()).unwrap();
        assert!(
            console_out.contains("dual-sink-event-visible"),
            "console output missing event: {console_out}"
        );
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let file_out =
            fs::read_to_string(log_dir.join(format!("mcp-manager.{today}.log"))).unwrap();
        assert!(
            file_out.contains("dual-sink-event-visible"),
            "file output missing event: {file_out}"
        );

        // Case 2: console disabled -> file receives log, console stays empty.
        let dir2 = tempfile::tempdir().unwrap();
        let log_dir2 = dir2.path().join("logs");
        fs::create_dir_all(&log_dir2).unwrap();
        let console_buf2 = SharedBuf::default();
        let cfg2 = LogConfig {
            level: Some("info".into()),
            console: false,
            rotation: LogRotation::Never,
            max_files: 7,
        };
        let (subscriber2, guard2) =
            build_subscriber(&log_dir2, &cfg2, false, None, console_buf2.clone(), false).unwrap();
        tracing::subscriber::with_default(subscriber2, || {
            tracing::info!("file-only-event-visible");
        });
        drop(guard2);

        assert!(console_buf2.0.lock().unwrap().is_empty());
        let file_out2 = fs::read_to_string(log_dir2.join("mcp-manager.log")).unwrap();
        assert!(file_out2.contains("file-only-event-visible"));
    }
}
