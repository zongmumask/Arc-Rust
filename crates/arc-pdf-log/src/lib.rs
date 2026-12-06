//! Lightweight leveled logging for the Arc PDF app.
//!
//! Mirrors ArcPDFKit's `Logger.swift`: debug/info/warn are compiled out in
//! release builds and carry file:line automatically; error is always emitted.
//! Debug builds echo to stdout and append to `.codebuddy/render-debug.log` so
//! the log can be inspected from outside the IDE. Release builds never write
//! that file and only emit errors to stderr.

pub use log::{debug, error, info, warn};

#[cfg(debug_assertions)]
static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(debug_assertions)]
fn debug_log_path() -> std::path::PathBuf {
    std::env::current_dir()
        .unwrap_or_default()
        .join(".codebuddy")
        .join("render-debug.log")
}

/// Install a logger. Safe to call more than once.
pub fn init() {
    #[cfg(debug_assertions)]
    let level = log::LevelFilter::Debug;
    #[cfg(not(debug_assertions))]
    let level = log::LevelFilter::Error;

    #[cfg(debug_assertions)]
    {
        let path = debug_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, "");
    }

    let _ = log::set_boxed_logger(Box::new(Logger));
    log::set_max_level(level);
    #[cfg(debug_assertions)]
    log::debug!("[Log] debug file sink ready: {:?}", debug_log_path());
}

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let file = record
            .file()
            .and_then(|path| path.rsplit('/').next())
            .unwrap_or("unknown");
        let prefix = match record.level() {
            log::Level::Error => "❌",
            log::Level::Warn => "⚠️",
            log::Level::Info => "ℹ️",
            log::Level::Debug => "•",
            log::Level::Trace => "•",
        };

        #[cfg(debug_assertions)]
        {
            use std::io::Write;
            let _guard = match LOG_LOCK.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let line = format!(
                "{} {}:{} {}",
                prefix,
                file,
                record.line().unwrap_or(0),
                record.args()
            );
            println!("{}", line);
            let _ = std::io::stdout().flush();

            let path = debug_log_path();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut output) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(output, "{}", line);
                let _ = output.flush();
            }
        }

        #[cfg(not(debug_assertions))]
        {
            eprintln!(
                "{} {}:{} {}",
                prefix,
                file,
                record.line().unwrap_or(0),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}
