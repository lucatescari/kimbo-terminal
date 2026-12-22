//! Kimbo's log: its own warnings and errors, in `kimbo.log` in the data
//! folder. It stays on this Mac. What a terminal shows never belongs in a
//! log message; a message is cut, and put on one line, before it is kept.
//!
//! The file is written on a thread of its own, so logging never waits for
//! the disk. When messages come faster than the disk takes them, the rest
//! is dropped.

use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::data::DataPaths;

pub(crate) const LOG_FILE: &str = "kimbo.log";
/// The log starts over at this size; the full one is kept once, as
/// `kimbo.log.old`.
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_MESSAGE_CHARS: usize = 500;
const QUEUE: usize = 256;

struct FileLog {
    lines: SyncSender<String>,
}

/// Kimbo's own crates, and nothing below a warning.
fn wanted(meta: &log::Metadata<'_>) -> bool {
    meta.level() <= log::Level::Warn && meta.target().starts_with("kimbo")
}

impl log::Log for FileLog {
    fn enabled(&self, meta: &log::Metadata<'_>) -> bool {
        wanted(meta)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !wanted(record.metadata()) {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let line = line(
            now,
            record.level(),
            record.target(),
            &record.args().to_string(),
        );
        // Full queue: the message is lost rather than waited for.
        self.lines.try_send(line).ok();
    }

    fn flush(&self) {}
}

/// One line of the log, its time in UTC.
fn line(secs: u64, level: log::Level, target: &str, message: &str) -> String {
    let mut text: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_MESSAGE_CHARS)
        .collect();
    if message.chars().nth(MAX_MESSAGE_CHARS).is_some() {
        text.push('…');
    }
    format!("{} {level} {target}: {text}\n", utc(secs))
}

/// `secs` since 1970 as `2026-12-22T13:05:09Z`. The date is counted in
/// years that start in March, so the leap day comes last.
fn utc(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let since_march_0000 = days + 719_468;
    let era = since_march_0000 / 146_097;
    let day_of_era = since_march_0000 % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Keeps Kimbo's warnings and errors in `data` from now on. Call once, at
/// the start of the app; tests and the benchmark log nothing.
pub(crate) fn install(data: DataPaths) {
    let (lines, waiting) = sync_channel::<String>(QUEUE);
    let writer = std::thread::Builder::new()
        .name("kimbo-log".into())
        .spawn(move || {
            for line in waiting {
                // Nowhere is left to report a log that cannot be written.
                data.append(LOG_FILE, line.as_bytes(), MAX_BYTES).ok();
            }
        });
    if writer.is_ok() && log::set_boxed_logger(Box::new(FileLog { lines })).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::{Level, Metadata};

    #[test]
    fn keeps_only_kimbos_own_warnings_and_errors() {
        let meta = |level, target| Metadata::builder().level(level).target(target).build();
        assert!(wanted(&meta(Level::Warn, "kimbo::session::book")));
        assert!(wanted(&meta(Level::Error, "kimbo_vt::terminal")));
        assert!(!wanted(&meta(Level::Info, "kimbo::links::open")));
        assert!(!wanted(&meta(Level::Error, "gpui::window")));
    }

    #[test]
    fn a_line_has_the_time_the_level_and_the_place() {
        assert_eq!(
            line(1_798_117_509, Level::Warn, "kimbo::data", "disk full"),
            "2026-12-24T13:05:09Z WARN kimbo::data: disk full\n"
        );
    }

    #[test]
    fn a_message_stays_on_one_line_and_is_cut() {
        let got = line(0, Level::Error, "kimbo", "a\nb\u{1b}[31mc");
        assert_eq!(got, "1970-01-01T00:00:00Z ERROR kimbo: a b [31mc\n");
        let long = line(0, Level::Error, "kimbo", &"x".repeat(501));
        assert!(long.ends_with("x…\n"));
        assert_eq!(long.matches('x').count(), 500);
    }

    #[test]
    fn dates_around_leap_days_are_right() {
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(951_868_800), "2000-03-01T00:00:00Z");
        assert_eq!(utc(1_767_225_599), "2025-12-31T23:59:59Z");
        assert_eq!(utc(1_767_225_600), "2026-01-01T00:00:00Z");
    }
}
