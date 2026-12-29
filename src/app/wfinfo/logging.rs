//! The app's log output, whose level and timestamps can change while it runs.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use env_logger::{Builder, Logger, Target};
use log::{LevelFilter, Log, Metadata, Record};

/// Environment variable with log filters that take the place of the configured level.
const FILTER_ENV: &str = "WFINFO_RS_LOG";
/// Environment variable that says whether the output is coloured.
const STYLE_ENV: &str = "WFINFO_RS_STYLE";

/// Writes each record with or without a timestamp, as currently set.
struct SwitchLogger {
    stamped: Logger,
    plain: Logger,
    timestamps: Arc<AtomicBool>,
    /// The most verbose level that is written, as a [`LevelFilter`].
    ///
    /// The global maximum of `log` is not enough: `tracing` (used by the D-Bus crates) checks
    /// that against the level of a span and then logs the span's steps at trace level.
    level: Arc<AtomicUsize>,
}

impl Log for SwitchLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() as usize <= self.level.load(Ordering::Relaxed)
            && self.plain.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if record.level() as usize > self.level.load(Ordering::Relaxed) {
            return;
        }
        if self.timestamps.load(Ordering::Relaxed) {
            self.stamped.log(record);
        } else {
            self.plain.log(record);
        }
    }

    fn flush(&self) {
        self.stamped.flush();
        self.plain.flush();
    }
}

/// Builds one of the two loggers. `filters` are the filters from the environment, if any;
/// without them everything passes and [`SwitchLogger`] holds the level.
fn logger(filters: Option<&str>, timestamps: bool, style: &str, target: Option<Target>) -> Logger {
    let mut builder = Builder::new();
    // libwayshot-xcap (Wayland capture in xcap) logs "Ignoring a wl_output with version < 4" as
    // an error for every Wayland global that is not an output, on every capture. It is noise,
    // so the module is off unless WFINFO_RS_LOG names it (e.g. `WFINFO_RS_LOG=info,libwayshot_xcap=debug`).
    // The environment is parsed after this, so its directives win.
    builder.filter_module("libwayshot_xcap", LevelFilter::Off);
    match filters {
        Some(filters) => builder.parse_filters(filters),
        None => builder.filter_level(LevelFilter::Trace),
    };
    builder.parse_write_style(style);
    if timestamps {
        builder.format_timestamp_secs();
    } else {
        builder.format_timestamp(None);
    }
    if let Some(target) = target {
        builder.target(target);
    }
    builder
        .format_level(false)
        .format_module_path(false)
        .format_target(false)
        .build()
}

fn level_filter(level: &str) -> LevelFilter {
    level.parse().unwrap_or(LevelFilter::Info)
}

/// Changes the level and the timestamps of the log output.
pub(super) struct LogControl {
    timestamps: Arc<AtomicBool>,
    level: Arc<AtomicUsize>,
    /// `WFINFO_RS_LOG` is set and decides what is logged.
    level_from_env: bool,
}

impl LogControl {
    /// Logs at `level` from now on, with or without timestamps. Returns false if the level
    /// stays as it is because `WFINFO_RS_LOG` sets it.
    pub(super) fn apply(&self, level: &str, timestamps: bool) -> bool {
        self.timestamps.store(timestamps, Ordering::Relaxed);
        if self.level_from_env {
            return false;
        }
        let level = level_filter(level);
        self.level.store(level as usize, Ordering::Relaxed);
        log::set_max_level(level);
        true
    }
}

/// Starts logging at `level`, or as `WFINFO_RS_LOG` says if it is set.
pub(super) fn init(level: &str, timestamps: bool) -> LogControl {
    let filters = std::env::var(FILTER_ENV)
        .ok()
        .filter(|filters| !filters.is_empty());
    let style = std::env::var(STYLE_ENV).unwrap_or_else(|_| "always".to_string());
    let timestamps = Arc::new(AtomicBool::new(timestamps));

    let plain = logger(filters.as_deref(), false, &style, None);
    // With filters from the environment the loggers decide themselves, module by module.
    let max_level = match &filters {
        Some(_) => plain.filter(),
        None => level_filter(level),
    };
    let level = Arc::new(AtomicUsize::new(max_level as usize));
    let logger = SwitchLogger {
        stamped: logger(filters.as_deref(), true, &style, None),
        plain,
        timestamps: Arc::clone(&timestamps),
        level: Arc::clone(&level),
    };
    match log::set_boxed_logger(Box::new(logger)) {
        Ok(()) => log::set_max_level(max_level),
        Err(err) => eprintln!("Logging is not available: {err}"),
    }

    LogControl {
        timestamps,
        level,
        level_from_env: filters.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, Write},
        sync::Mutex,
    };

    use log::Level;

    use super::*;

    /// Log output kept in memory.
    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<Vec<u8>>>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Output {
        fn take(&self) -> String {
            String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
        }
    }

    fn switch_logger(filters: Option<&str>, output: &Output) -> SwitchLogger {
        let target = || Some(Target::Pipe(Box::new(output.clone())));
        SwitchLogger {
            stamped: logger(filters, true, "never", target()),
            plain: logger(filters, false, "never", target()),
            timestamps: Arc::default(),
            level: Arc::new(AtomicUsize::new(LevelFilter::Trace as usize)),
        }
    }

    fn log_line(logger: &SwitchLogger, level: Level, target: &str) {
        logger.log(
            &Record::builder()
                .args(format_args!("hello"))
                .level(level)
                .target(target)
                .build(),
        );
    }

    #[test]
    fn timestamps_switch_while_logging() {
        let output = Output::default();
        let logger = switch_logger(None, &output);

        log_line(&logger, Level::Info, "wfinfo");
        assert_eq!(output.take(), "hello\n");

        logger.timestamps.store(true, Ordering::Relaxed);
        log_line(&logger, Level::Info, "wfinfo");
        let stamped = output.take();
        assert!(stamped.starts_with('['), "{stamped}");
        assert!(stamped.ends_with("] hello\n"), "{stamped}");
    }

    #[test]
    fn without_environment_filters_every_level_reaches_the_logger() {
        let output = Output::default();
        let logger = switch_logger(None, &output);

        log_line(&logger, Level::Trace, "wfinfo");
        assert_eq!(output.take(), "hello\n");
        // Still silenced: it is noise at every level.
        log_line(&logger, Level::Error, "libwayshot_xcap");
        assert_eq!(output.take(), "");
    }

    #[test]
    fn records_above_the_level_are_dropped_by_the_logger_itself() {
        let output = Output::default();
        let logger = switch_logger(None, &output);
        logger
            .level
            .store(LevelFilter::Info as usize, Ordering::Relaxed);

        // What `tracing` writes for a span, without asking `log` for its maximum level.
        log_line(&logger, Level::Trace, "tracing::span::active");
        log_line(&logger, Level::Debug, "wfinfo");
        assert_eq!(output.take(), "");
        let trace = Metadata::builder().level(Level::Trace).build();
        assert!(!logger.enabled(&trace));

        log_line(&logger, Level::Info, "wfinfo");
        assert_eq!(output.take(), "hello\n");

        logger
            .level
            .store(LevelFilter::Off as usize, Ordering::Relaxed);
        log_line(&logger, Level::Error, "wfinfo");
        assert_eq!(output.take(), "");
    }

    #[test]
    fn environment_filters_decide_what_is_logged() {
        let output = Output::default();
        let logger = switch_logger(Some("warn,libwayshot_xcap=error"), &output);

        log_line(&logger, Level::Info, "wfinfo");
        assert_eq!(output.take(), "");
        log_line(&logger, Level::Warn, "wfinfo");
        log_line(&logger, Level::Error, "libwayshot_xcap");
        assert_eq!(output.take(), "hello\nhello\n");
    }

    #[test]
    fn unknown_level_falls_back_to_info() {
        assert_eq!(level_filter("debug"), LevelFilter::Debug);
        assert_eq!(level_filter("off"), LevelFilter::Off);
        assert_eq!(level_filter("loud"), LevelFilter::Info);
    }
}
