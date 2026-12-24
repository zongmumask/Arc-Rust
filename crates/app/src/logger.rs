static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn selection_log(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let path = std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.codebuddy/selection-debug.log"
    ));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!("[sel {now}] {args}");
    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut output) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(output, "{line}");
        let _ = output.flush();
    }
    eprintln!("{line}");
}

pub fn selection_log_throttled(interval_ms: u64, args: std::fmt::Arguments<'_>) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if now.saturating_sub(LAST_MS.load(Ordering::Relaxed)) >= interval_ms {
        LAST_MS.store(now, Ordering::Relaxed);
        selection_log(args);
    }
}

pub fn layout_log(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let path = std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.codebuddy/layout-debug.log"
    ));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!("[layout {now}] {args}");
    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut output) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(output, "{line}");
        let _ = output.flush();
    }
}

pub fn layout_log_throttled(tag: &'static str, interval_ms: u64, args: std::fmt::Arguments<'_>) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};
    static LAST: Mutex<Option<HashMap<&'static str, u64>>> = Mutex::new(None);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let Ok(mut guard) = LAST.lock() else {
        return;
    };
    let map = guard.get_or_insert_with(HashMap::new);
    if now.saturating_sub(*map.get(tag).unwrap_or(&0)) < interval_ms {
        return;
    }
    map.insert(tag, now);
    drop(guard);
    layout_log(format_args!("{tag}: {args}"));
}

#[cfg(debug_assertions)]
fn debug_log_path() -> std::path::PathBuf {
    // `.app` bundles launched by `open` have `/` as their working directory.
    // Anchor the debug log to the source tree so it is always readable here.
    std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.codebuddy/render-debug.log"
    ))
}

pub fn init() {
    #[cfg(debug_assertions)]
    let level = log::LevelFilter::Debug;
    #[cfg(not(debug_assertions))]
    let level = log::LevelFilter::Info;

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
