//! The rate-limit snapshot Claude's status line leaves for the HUD.
//!
//! Kimbo Next's own folder first, else today's (read only). The snapshot
//! is stamped with the account it was captured under; the HUD checks that
//! stamp ([`super::hud::hud_segments`]).

use kimbo_claude_statusline::RateLimits;

use crate::data::DataPaths;

/// The snapshot's file name, in both data folders.
pub const RATE_LIMITS_FILE: &str = "claude-rate-limits.json";
/// Largest snapshot read: another program writes it.
pub(crate) const RATE_LIMITS_CAP: u64 = 64 * 1024;

/// The rate-limit snapshot from the own folder, else today's. `None` when
/// neither is there, or the one found is corrupt, too big or not a regular
/// file (a bad own file never falls back to today's). Blocking file I/O.
pub fn read_rate_limits(data: &DataPaths) -> Option<RateLimits> {
    let body = data.read_capped(RATE_LIMITS_FILE, RATE_LIMITS_CAP).ok()??;
    serde_json::from_slice(&body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataPaths;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-next-limits-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Tmp(dir)
        }

        fn put(&self, data: &DataPaths, own: bool, body: &[u8]) {
            let dir = if own { data.own() } else { data.legacy() };
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(RATE_LIMITS_FILE), body).unwrap();
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn snapshot(pct: u8) -> String {
        format!(
            r#"{{"five_hour":{{"used_percentage":{pct},"resets_at":1900000000}},"seven_day":null,"captured_at_ms":5,"version_too_old":false,"account_email":"a@x"}}"#
        )
    }

    #[test]
    fn own_cache_wins_over_todays() {
        let tmp = Tmp::new();
        let data = DataPaths::from_home(&tmp.0);
        assert_eq!(read_rate_limits(&data), None);
        // Only today's.
        tmp.put(&data, false, snapshot(10).as_bytes());
        let got = read_rate_limits(&data).expect("legacy read");
        assert_eq!(got.five_hour.unwrap().used_percentage, 10);
        assert_eq!(got.account_email.as_deref(), Some("a@x"));
        // Own wins.
        tmp.put(&data, true, snapshot(70).as_bytes());
        assert_eq!(
            read_rate_limits(&data)
                .unwrap()
                .five_hour
                .unwrap()
                .used_percentage,
            70
        );
        // A corrupt own file gives None, not today's.
        tmp.put(&data, true, b"{ torn");
        assert_eq!(read_rate_limits(&data), None);
        // An oversized own file is not read.
        let mut big = snapshot(70).into_bytes();
        big.extend(std::iter::repeat_n(b' ', RATE_LIMITS_CAP as usize));
        tmp.put(&data, true, &big);
        assert_eq!(read_rate_limits(&data), None);
    }
}
