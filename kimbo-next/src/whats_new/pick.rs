//! Which entries to show, and the record of the last version whose notes
//! the user saw (`whats-new.json` in the own data dir).

use std::cmp::Ordering;

use crate::data::DataPaths;
use crate::updater::manifest::{is_newer, same_version};
use crate::whats_new::notes::Entry;

/// The record's file, in the own data dir.
pub const SEEN_FILE: &str = "whats-new.json";

/// What the record says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// No record, and this is a first run (the welcome shows).
    FreshInstall,
    /// No record (or an unreadable one) on an install that ran before.
    Missing,
    /// The last version whose notes were shown, or recorded silently.
    At(String),
}

/// The entries to show for `seen` while `current` runs, newest first.
pub fn pick(entries: &[Entry], seen: &Seen, current: &str) -> Vec<Entry> {
    let wanted = |v: &str| match seen {
        Seen::FreshInstall => false,
        Seen::Missing => same_version(v, current),
        Seen::At(seen) => is_newer(v, seen) && !is_newer(v, current),
    };
    let shown: Vec<Entry> = entries
        .iter()
        .filter(|e| wanted(&e.version))
        .cloned()
        .collect();
    newest(&shown, shown.len())
}

/// The `n` newest entries, newest first.
pub fn newest(entries: &[Entry], n: usize) -> Vec<Entry> {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| {
        if is_newer(&a.version, &b.version) {
            Ordering::Less
        } else if is_newer(&b.version, &a.version) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });
    sorted.truncate(n);
    sorted
}

/// The record's contents.
#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    seen: String,
}

/// The record in `data`; `first_run` says whether a missing one means a
/// fresh install.
pub fn read_seen(data: &DataPaths, first_run: bool) -> Seen {
    match data.read_own(SEEN_FILE) {
        Ok(Some(bytes)) => serde_json::from_slice::<Record>(&bytes)
            .map(|r| Seen::At(r.seen))
            .unwrap_or(Seen::Missing),
        Ok(None) if first_run => Seen::FreshInstall,
        _ => Seen::Missing,
    }
}

/// Records `version` as seen.
pub fn write_seen(data: &DataPaths, version: &str) -> anyhow::Result<()> {
    let record = Record {
        seen: version.to_string(),
    };
    data.write(SEEN_FILE, &serde_json::to_vec(&record)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "2.0.0-unstable.";

    fn e(n: u32) -> Entry {
        Entry {
            version: format!("{U}{n}"),
            date: None,
            kimbo: None,
            blocks: Vec::new(),
        }
    }

    fn versions(entries: &[Entry]) -> Vec<String> {
        entries.iter().map(|e| e.version.clone()).collect()
    }

    fn v(n: u32) -> String {
        format!("{U}{n}")
    }

    #[test]
    fn fresh_install_shows_nothing() {
        assert!(pick(&[e(4), e(5)], &Seen::FreshInstall, &v(5)).is_empty());
    }

    #[test]
    fn missing_shows_only_the_current_version() {
        assert_eq!(
            versions(&pick(&[e(4), e(5)], &Seen::Missing, &v(5))),
            [v(5)]
        );
        assert!(pick(&[e(4), e(5)], &Seen::Missing, &v(6)).is_empty());
    }

    #[test]
    fn seen_shows_newer_up_to_current_newest_first() {
        let file = [e(6), e(3), e(5), e(4)];
        assert_eq!(versions(&pick(&file, &Seen::At(v(3)), &v(5))), [v(5), v(4)]);
    }

    #[test]
    fn seen_ahead_of_current_shows_nothing() {
        assert!(pick(&[e(5), e(6)], &Seen::At(v(7)), &v(5)).is_empty());
    }

    #[test]
    fn newest_takes_n_newest() {
        let file: Vec<Entry> = [3, 9, 1, 7, 5, 2, 8].into_iter().map(e).collect();
        assert_eq!(versions(&newest(&file, 5)), [v(9), v(8), v(7), v(5), v(3)]);
    }

    #[test]
    fn seen_round_trips_and_corrupt_is_missing() {
        let home = std::env::temp_dir().join(format!(
            "kimbo-whats-new-seen-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        let data = DataPaths::for_home(&home);
        assert_eq!(read_seen(&data, true), Seen::FreshInstall);
        assert_eq!(read_seen(&data, false), Seen::Missing);
        write_seen(&data, "2.0.0").unwrap();
        assert_eq!(read_seen(&data, true), Seen::At("2.0.0".into()));
        data.write(SEEN_FILE, b"{not json").unwrap();
        assert_eq!(read_seen(&data, true), Seen::Missing);
        let _ = std::fs::remove_dir_all(&home);
    }
}
