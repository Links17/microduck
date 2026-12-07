//! One logging setup for every studio binary.
//!
//! Libraries only emit `tracing` events. The app and `studio-probe` call
//! [`init`] once, which installs the global subscriber: a stderr console layer
//! and, optionally, a daily file layer that can be JSON. Holding the returned
//! guard is what flushes the non-blocking file writer.

use std::io::{self, IsTerminal};
use std::path::PathBuf;

use studio_core::{Error, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

const DEFAULT_DIRECTIVES: &str = "info";

#[derive(Clone, Debug)]
pub struct LoggingConfig {
    /// Explicit directives; when `None`, `STUDIO_LOG`, then `RUST_LOG`, then
    /// `info` decide.
    pub level: Option<String>,
    /// When set, also write a daily `studio.log` under this directory.
    pub directory: Option<PathBuf>,
    /// Write the file layer as JSON lines. The console stays human-readable.
    pub json: bool,
    /// ANSI colour on the console; defaults to whether stderr is a terminal.
    pub ansi: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: None,
            directory: None,
            json: false,
            ansi: io::stderr().is_terminal(),
        }
    }
}

impl LoggingConfig {
    pub fn console() -> Self {
        Self::default()
    }

    pub fn file(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: Some(directory.into()),
            ..Self::default()
        }
    }

    pub fn with_level(mut self, level: impl Into<String>) -> Self {
        self.level = Some(level.into());
        self
    }

    pub fn with_json(self, json: bool) -> Self {
        self.with_flag(json, |config| &mut config.json)
    }

    pub fn with_ansi(self, ansi: bool) -> Self {
        self.with_flag(ansi, |config| &mut config.ansi)
    }

    fn with_flag(mut self, value: bool, field: impl FnOnce(&mut Self) -> &mut bool) -> Self {
        *field(&mut self) = value;
        self
    }
}

/// Keep this alive until the process exits; dropping it flushes buffered file
/// writes.
#[must_use = "hold the guard for the process lifetime or file logs are truncated"]
pub struct LoggingGuard {
    _file: Option<WorkerGuard>,
}

pub fn init(config: LoggingConfig) -> Result<LoggingGuard> {
    let filter = build_filter(config.level.as_deref())?;
    let console = fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(config.ansi)
        .with_target(true)
        .with_timer(fmt::time::UtcTime::rfc_3339());

    let mut guard = LoggingGuard { _file: None };

    if let Some(directory) = config.directory {
        std::fs::create_dir_all(&directory)
            .map_err(|error| Error::Logging(format!("create {}: {error}", directory.display())))?;

        let appender = tracing_appender::rolling::daily(&directory, "studio.log");
        let (writer, worker) = tracing_appender::non_blocking(appender);
        guard._file = Some(worker);

        let file = fmt::layer()
            .with_writer(writer)
            .with_ansi(false)
            .with_target(true)
            .with_timer(fmt::time::UtcTime::rfc_3339());

        if config.json {
            tracing_subscriber::registry()
                .with(filter)
                .with(console)
                .with(file.json())
                .try_init()
                .map_err(|error| Error::Logging(error.to_string()))?;
        } else {
            tracing_subscriber::registry()
                .with(filter)
                .with(console)
                .with(file)
                .try_init()
                .map_err(|error| Error::Logging(error.to_string()))?;
        }
    } else {
        tracing_subscriber::registry()
            .with(filter)
            .with(console)
            .try_init()
            .map_err(|error| Error::Logging(error.to_string()))?;
    }

    Ok(guard)
}

/// Console plus an optional daily file, with the filter taken from the
/// environment. The smallest useful call for a binary's `main`.
pub fn init_from_env(directory: Option<PathBuf>) -> Result<LoggingGuard> {
    init(LoggingConfig {
        directory,
        ..LoggingConfig::default()
    })
}

fn build_filter(explicit: Option<&str>) -> Result<EnvFilter> {
    let directives = resolve_directives(explicit);
    EnvFilter::try_new(&directives)
        .map_err(|error| Error::Logging(format!("invalid log filter {directives:?}: {error}")))
}

fn resolve_directives(explicit: Option<&str>) -> String {
    let directives = explicit
        .map(str::to_owned)
        .or_else(|| std::env::var("STUDIO_LOG").ok())
        .or_else(|| std::env::var("RUST_LOG").ok())
        .unwrap_or_default();
    if directives.trim().is_empty() {
        DEFAULT_DIRECTIVES.to_owned()
    } else {
        directives
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_directives_win() {
        assert_eq!(resolve_directives(Some("debug")), "debug");
        assert_eq!(
            resolve_directives(Some("studio_robot=debug,info")),
            "studio_robot=debug,info"
        );
    }

    #[test]
    fn blank_directives_fall_back_to_info() {
        assert_eq!(resolve_directives(Some("   ")), DEFAULT_DIRECTIVES);
    }

    #[test]
    fn a_level_is_a_valid_filter() {
        assert!(build_filter(Some("debug")).is_ok());
    }

    #[test]
    fn init_writes_a_json_file_and_refuses_a_second_subscriber() {
        let directory = tempfile::tempdir().unwrap();
        let guard = init(LoggingConfig {
            level: Some("info".to_owned()),
            directory: Some(directory.path().to_path_buf()),
            json: true,
            ..LoggingConfig::default()
        })
        .unwrap();
        tracing::info!("studio logging test message");
        drop(guard);

        let log = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("studio.log"))
            })
            .expect("a daily log file");
        let text = std::fs::read_to_string(log).unwrap();
        assert!(text.contains("studio logging test message"));

        let error = init(LoggingConfig::console())
            .err()
            .expect("a second subscriber must be refused");
        assert_eq!(error.code(), studio_core::ErrorCode::LoggingInit);
    }

    #[test]
    fn a_file_in_place_of_the_log_directory_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-directory");
        std::fs::write(&path, b"x").unwrap();
        let error = init(LoggingConfig::file(&path))
            .err()
            .expect("a file cannot be a log directory");
        assert_eq!(error.code(), studio_core::ErrorCode::LoggingInit);
    }
}
