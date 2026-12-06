//! Embedded Web hosts need the same engine diagnostics as the native launcher.
use log::{LevelFilter, Log, Metadata, Record};
use std::sync::Once;

struct BrowserLogger;
impl Log for BrowserLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }
    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{} {}] {}", record.level(), record.target(), record.args());
        }
    }
    fn flush(&self) {}
}

pub(crate) fn init() {
    static ONCE: Once = Once::new();
    static LOGGER: BrowserLogger = BrowserLogger;
    ONCE.call_once(|| {
        if log::set_logger(&LOGGER).is_ok() {
            let level = std::env::var("SOFTPAL_LOG")
                .ok()
                .and_then(|value| value.parse::<LevelFilter>().ok())
                .unwrap_or(LevelFilter::Warn);
            log::set_max_level(level);
        }
    });
}
