//! Kernel log level filtering for the headless CLI.
//!
//! The kernel's built-in `StderrLogger` writes every record; the headless
//! entry face defaults to warnings and errors so the answer is not buried
//! under fiber and outbound-call traces. `FR_LOG` selects another level
//! (`off|error|warn|info|debug|trace`).

use std::sync::Arc;

use dougong::{LogLevel, LogRecord, Logger, StderrLogger};

/// Environment variable selecting the minimum kernel log level.
pub const LOG_ENV: &str = "FR_LOG";

/// The default minimum: errors and warnings only.
pub const DEFAULT_LEVEL: Option<LogLevel> = Some(LogLevel::Warn);

/// A [`Logger`] wrapper that drops records below `min_level`; `None` is
/// `off` (every record is dropped).
pub struct FilteredLogger {
    min_level: Option<LogLevel>,
    inner: Arc<dyn Logger>,
}

impl FilteredLogger {
    /// Wraps `inner`, keeping records at or above `min_level` (`None`
    /// means off).
    #[must_use]
    pub fn new(min_level: Option<LogLevel>, inner: Arc<dyn Logger>) -> Self {
        Self { min_level, inner }
    }

    /// The standard-error sink at `min_level` (the CLI's production face).
    #[must_use]
    pub fn stderr(min_level: Option<LogLevel>) -> Self {
        Self::new(min_level, Arc::new(StderrLogger))
    }
}

impl std::fmt::Debug for FilteredLogger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilteredLogger")
            .field("min_level", &self.min_level)
            .finish_non_exhaustive()
    }
}

impl Logger for FilteredLogger {
    fn log(&self, level: LogLevel, target: &str, message: &str) {
        if self.min_level.is_some_and(|min_level| level <= min_level) {
            self.inner.log(level, target, message);
        }
    }

    fn log_record(&self, record: &LogRecord) {
        if self
            .min_level
            .is_some_and(|min_level| record.level <= min_level)
        {
            self.inner.log_record(record);
        }
    }
}

/// Parses one `FR_LOG` value; `off` yields `None`.
///
/// # Errors
///
/// Returns the accepted vocabulary (and the raw value) when `value` names
/// no level.
pub fn parse_level(value: &str) -> Result<Option<LogLevel>, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" => Ok(None),
        "error" => Ok(Some(LogLevel::Error)),
        "warn" => Ok(Some(LogLevel::Warn)),
        "info" => Ok(Some(LogLevel::Info)),
        "debug" => Ok(Some(LogLevel::Debug)),
        "trace" => Ok(Some(LogLevel::Trace)),
        _ => Err(format!(
            "fr: {LOG_ENV} must be off, error, warn, info, debug, or trace, got \"{value}\""
        )),
    }
}

/// Resolves the configured level: absent (or blank) = [`DEFAULT_LEVEL`].
///
/// # Errors
///
/// Fails on a non-Unicode value or an unknown level name so a typo cannot
/// silently change the log face.
pub fn level_from_env() -> Result<Option<LogLevel>, String> {
    match std::env::var(LOG_ENV) {
        Ok(value) if value.trim().is_empty() => Ok(DEFAULT_LEVEL),
        Ok(value) => parse_level(&value),
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_LEVEL),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("fr: {LOG_ENV} is not valid UTF-8")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use dougong::{LogLevel, LogRecord, Logger};

    use super::{FilteredLogger, parse_level};

    /// A sink recording the levels it receives.
    #[derive(Default)]
    struct Capture(Mutex<Vec<LogLevel>>);

    impl Logger for Capture {
        fn log(&self, level: LogLevel, _target: &str, _message: &str) {
            self.0.lock().expect("capture lock").push(level);
        }
    }

    fn record(level: LogLevel) -> LogRecord {
        LogRecord::new(level, "test", "event", "message".to_owned())
    }

    #[test]
    fn filters_below_the_minimum() {
        let capture = Arc::new(Capture::default());
        let sink = Arc::clone(&capture) as Arc<dyn Logger>;
        let logger = FilteredLogger::new(Some(LogLevel::Warn), sink);
        logger.log_record(&record(LogLevel::Info));
        logger.log_record(&record(LogLevel::Warn));
        logger.log_record(&record(LogLevel::Error));
        assert_eq!(
            *capture.0.lock().expect("capture lock"),
            [LogLevel::Warn, LogLevel::Error]
        );
    }

    #[test]
    fn off_drops_everything() {
        let capture = Arc::new(Capture::default());
        let sink = Arc::clone(&capture) as Arc<dyn Logger>;
        let logger = FilteredLogger::new(None, sink);
        logger.log_record(&record(LogLevel::Error));
        logger.log(LogLevel::Error, "test", "message");
        assert!(capture.0.lock().expect("capture lock").is_empty());
    }

    #[test]
    fn parses_level_names() {
        assert_eq!(parse_level("INFO").expect("info"), Some(LogLevel::Info));
        assert_eq!(parse_level(" warn ").expect("warn"), Some(LogLevel::Warn));
        assert_eq!(parse_level("off").expect("off"), None);
        assert!(
            parse_level("Verbose")
                .expect_err("unknown")
                .contains("\"Verbose\"")
        );
    }
}
