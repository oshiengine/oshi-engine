//! Daemon logging: stdout plus an optional daily file in `<data>/logs`.
//! `logging.level` and `logging.file` apply live when the config is saved.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use oshi_core::config::{EngineConfig, LoggingConfig};
use oshi_core::env::EnvVars;
use oshi_core::paths::DataPaths;
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::writer::{MakeWriter, OptionalWriter};
use tracing_subscriber::{EnvFilter, Registry, reload};

/// Field formatter for the file. A type of its own, so span fields are not
/// shared with the colored stdout layer and stay free of ANSI codes.
struct PlainFields(tracing_subscriber::fmt::format::DefaultFields);

impl<'w> tracing_subscriber::fmt::FormatFields<'w> for PlainFields {
    fn format_fields<R: tracing_subscriber::field::RecordFields>(
        &self,
        writer: tracing_subscriber::fmt::format::Writer<'w>,
        fields: R,
    ) -> std::fmt::Result {
        self.0.format_fields(writer, fields)
    }
}

/// Log file writer. Writes go nowhere while file logging is off.
#[derive(Clone, Default)]
struct FileSink(Arc<RwLock<Option<NonBlocking>>>);

impl<'a> MakeWriter<'a> for FileSink {
    type Writer = OptionalWriter<NonBlocking>;

    fn make_writer(&'a self) -> Self::Writer {
        match self.0.read().ok().and_then(|w| w.clone()) {
            Some(w) => OptionalWriter::some(w),
            None => OptionalWriter::none(),
        }
    }
}

/// Handle on the installed subscriber.
pub struct Logging {
    filter: reload::Handle<EnvFilter, Registry>,
    /// `RUST_LOG` was set; it wins over `logging.level`.
    rust_log: bool,
    level: Mutex<String>,
    sink: FileSink,
    guard: Mutex<Option<WorkerGuard>>,
    dir: PathBuf,
}

impl Logging {
    /// Installs the global subscriber. `RUST_LOG` (process env or env file)
    /// wins over `logging.level`.
    pub fn init(paths: &DataPaths, cfg: &LoggingConfig, env: &EnvVars) -> Arc<Self> {
        use tracing_subscriber::fmt;
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;

        let from_env = env
            .get("RUST_LOG")
            .filter(|v| !v.trim().is_empty())
            .and_then(|v| EnvFilter::try_new(v).ok());
        let rust_log = from_env.is_some();
        let bad_level = !rust_log && EnvFilter::try_new(&cfg.level).is_err();
        let filter = from_env.unwrap_or_else(|| {
            EnvFilter::try_new(&cfg.level).unwrap_or_else(|_| EnvFilter::new("info"))
        });
        let (filter, handle) = reload::Layer::new(filter);
        let sink = FileSink::default();
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(fmt::layer().with_target(false))
            .with(
                fmt::layer()
                    .with_ansi(false)
                    .fmt_fields(PlainFields(Default::default()))
                    .with_writer(sink.clone()),
            )
            .try_init();
        let logging = Arc::new(Self {
            filter: handle,
            rust_log,
            level: Mutex::new(cfg.level.clone()),
            sink,
            guard: Mutex::new(None),
            dir: paths.logs_dir(),
        });
        if bad_level {
            tracing::warn!(level = %cfg.level, "logging.level is not a valid filter, using info");
        }
        logging.set_file(cfg.file);
        logging
    }

    /// Applies a saved logging section.
    pub fn apply(&self, cfg: &LoggingConfig) {
        self.set_level(&cfg.level);
        self.set_file(cfg.file);
    }

    fn set_level(&self, level: &str) {
        let Ok(mut current) = self.level.lock() else {
            return;
        };
        if *current == level {
            return;
        }
        *current = level.to_string();
        if self.rust_log {
            tracing::info!("RUST_LOG is set, logging.level is not used");
            return;
        }
        match EnvFilter::try_new(level) {
            Ok(f) => match self.filter.reload(f) {
                Ok(()) => tracing::info!(level, "log level changed"),
                Err(e) => tracing::warn!(error = %e, "could not change the log level"),
            },
            Err(e) => tracing::warn!(level, error = %e, "logging.level is not a valid filter"),
        }
    }

    fn set_file(&self, on: bool) {
        let Ok(mut guard) = self.guard.lock() else {
            return;
        };
        if on == guard.is_some() {
            return;
        }
        if !on {
            if let Ok(mut w) = self.sink.0.write() {
                *w = None;
            }
            // Dropping the guard flushes what is left.
            *guard = None;
            return;
        }
        let appender = RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix("oshi.log")
            .build(&self.dir);
        match appender {
            Ok(a) => {
                let (writer, g) = tracing_appender::non_blocking(a);
                if let Ok(mut w) = self.sink.0.write() {
                    *w = Some(writer);
                }
                *guard = Some(g);
            }
            Err(e) => {
                tracing::warn!(dir = %self.dir.display(), error = %e, "cannot write log files")
            }
        }
    }

    /// Flushes the log file. Call before the process exits.
    pub fn flush(&self) {
        if let Ok(mut w) = self.sink.0.write() {
            *w = None;
        }
        if let Ok(mut g) = self.guard.lock() {
            *g = None;
        }
    }
}

/// Applies every saved config to the logging setup.
pub async fn follow(logging: Arc<Logging>, mut rx: tokio::sync::watch::Receiver<EngineConfig>) {
    while rx.changed().await.is_ok() {
        let cfg = rx.borrow_and_update().logging.clone();
        logging.apply(&cfg);
    }
}
