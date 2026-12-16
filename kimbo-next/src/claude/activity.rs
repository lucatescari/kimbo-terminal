//! Claude Code's own session state folded into the four-value activity a
//! tab dot shows. Pure: no gpui, no clock of its own (`now_ms` is passed
//! in). Today's `claude-activity.ts`, rule for rule.

use std::collections::HashSet;
use std::time::Duration;

use kimbo_terminal::claude_session::BackgroundJobState;

pub use super::probe::PaneClaudeState;

/// What a pane's Claude is doing, least to most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    None,
    Idle,
    Busy,
    /// Needs the user (permission, input): outranks busy.
    Waiting,
}

/// A pane's activity and why (the tooltip).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneActivity {
    pub activity: Activity,
    /// `waiting_for`, or a background job's `detail`.
    pub reason: Option<String>,
}

impl PaneActivity {
    pub const NONE: PaneActivity = PaneActivity {
        activity: Activity::None,
        reason: None,
    };
}

/// How long after its last write a background job stops counting as live:
/// a job's file keeps a live-looking tempo after its process is gone.
pub const BACKGROUND_STALE: Duration = Duration::from_secs(10 * 60);

/// Whether a background job counts as ongoing work: an explicit tempo
/// (`active` or `blocked`), seen on a previous tick (so a launch does not
/// light up tabs from old jobs), and written within [`BACKGROUND_STALE`].
pub fn is_job_live(job: &BackgroundJobState, first_seen: &HashSet<String>, now_ms: u64) -> bool {
    if !matches!(job.tempo.as_deref(), Some("active" | "blocked")) {
        return false;
    }
    if !first_seen.contains(&job.session_id) {
        return false;
    }
    let Some(updated) = job.updated_at.as_deref().and_then(parse_iso_ms) else {
        return false;
    };
    now_ms.saturating_sub(updated) <= BACKGROUND_STALE.as_millis() as u64
}

/// One pane's activity. Waiting (the session's own, or a live blocked
/// job's) beats busy (the session's, or a live active job's), which beats
/// idle; any other status, `shell` and unknown ones included, is idle.
pub fn pane_activity(
    state: Option<&PaneClaudeState>,
    first_seen: &HashSet<String>,
    now_ms: u64,
) -> PaneActivity {
    let Some(state) = state else {
        return PaneActivity::NONE;
    };
    let live: Vec<&BackgroundJobState> = state
        .background
        .iter()
        .filter(|j| is_job_live(j, first_seen, now_ms))
        .collect();
    let blocked = live.iter().find(|j| j.tempo.as_deref() == Some("blocked"));
    if state.status.as_deref() == Some("waiting") {
        return PaneActivity {
            activity: Activity::Waiting,
            reason: state
                .waiting_for
                .clone()
                .or_else(|| blocked.and_then(|j| j.detail.clone())),
        };
    }
    if let Some(job) = blocked {
        return PaneActivity {
            activity: Activity::Waiting,
            reason: job.detail.clone(),
        };
    }
    if state.status.as_deref() == Some("busy") {
        return PaneActivity {
            activity: Activity::Busy,
            reason: None,
        };
    }
    if let Some(job) = live.iter().find(|j| j.tempo.as_deref() == Some("active")) {
        return PaneActivity {
            activity: Activity::Busy,
            reason: job.detail.clone(),
        };
    }
    PaneActivity {
        activity: Activity::Idle,
        reason: None,
    }
}

/// A tab's panes folded into the one state its dot shows: the most urgent,
/// the first of equal rank.
pub fn tab_activity(panes: &[PaneActivity]) -> PaneActivity {
    let mut best = &PaneActivity::NONE;
    for p in panes {
        if p.activity > best.activity {
            best = p;
        }
    }
    best.clone()
}

/// Milliseconds since the epoch of an RFC 3339 time
/// (`2026-08-31T12:00:00.000Z`, `...+02:00`); `None` for anything else.
pub(crate) fn parse_iso_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(r)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = &s[19..];
    let mut millis = 0i64;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        for (i, c) in frac[..digits].bytes().take(3).enumerate() {
            millis += i64::from(c - b'0') * [100, 10, 1][i];
        }
        rest = &frac[digits..];
    }
    let offset_min = match rest {
        "Z" | "z" => 0,
        _ => {
            let rb = rest.as_bytes();
            if rb.len() != 6 || !matches!(rb[0], b'+' | b'-') || rb[3] != b':' {
                return None;
            }
            let h: i64 = rest.get(1..3)?.parse().ok()?;
            let m: i64 = rest.get(4..6)?.parse().ok()?;
            let sign = if rb[0] == b'-' { -1 } else { 1 };
            sign * (h * 60 + m)
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset_min * 60;
    u64::try_from(secs * 1000 + millis).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::PaneId;
    use kimbo_terminal::claude_session::BackgroundJobState;

    // 2026-08-31T12:00:00.000Z
    const NOW: u64 = 1_788_177_600_000;

    fn iso(ms: u64) -> String {
        // Seconds and millis only change within the test's range.
        let secs = ms / 1000;
        let base = NOW / 1000;
        let delta = base as i64 - secs as i64;
        let t = 12 * 3600 - delta;
        let (h, m, s) = (t / 3600, (t % 3600) / 60, t % 60);
        format!("2026-08-31T{h:02}:{m:02}:{s:02}.{:03}Z", ms % 1000)
    }

    fn fresh() -> String {
        iso(NOW - 1000)
    }

    fn stale() -> String {
        iso(NOW - BACKGROUND_STALE.as_millis() as u64 - 1000)
    }

    fn state(status: Option<&str>) -> PaneClaudeState {
        PaneClaudeState {
            pane: PaneId(1),
            session_id: "parent-a".into(),
            status: status.map(Into::into),
            waiting_for: None,
            status_updated_at_ms: Some(NOW),
            cwd: None,
            background: Vec::new(),
        }
    }

    fn job(
        tempo: Option<&str>,
        updated_at: Option<String>,
        detail: Option<&str>,
    ) -> BackgroundJobState {
        BackgroundJobState {
            session_id: "job-1".into(),
            tempo: tempo.map(Into::into),
            in_flight_tasks: 0,
            updated_at,
            detail: detail.map(Into::into),
        }
    }

    fn active() -> BackgroundJobState {
        job(Some("active"), Some(fresh()), None)
    }

    fn seen(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn pa(activity: Activity, reason: Option<&str>) -> PaneActivity {
        PaneActivity {
            activity,
            reason: reason.map(Into::into),
        }
    }

    #[test]
    fn iso_dates_parse() {
        assert_eq!(parse_iso_ms("2026-08-31T12:00:00.000Z"), Some(NOW));
        assert_eq!(parse_iso_ms("2026-08-31T12:00:00Z"), Some(NOW));
        assert_eq!(parse_iso_ms("2026-08-31T14:00:00.000+02:00"), Some(NOW));
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.5Z"), Some(500));
        for junk in [
            "",
            "not a date",
            "2026-13-01T00:00:00Z",
            "2026-08-31",
            "2026-08-31T25:00:00Z",
        ] {
            assert_eq!(parse_iso_ms(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn interactive_status() {
        assert_eq!(
            pane_activity(None, &seen(&[]), NOW),
            pa(Activity::None, None)
        );
        assert_eq!(
            pane_activity(Some(&state(Some("busy"))), &seen(&[]), NOW).activity,
            Activity::Busy
        );
        let mut w = state(Some("waiting"));
        w.waiting_for = Some("input needed".into());
        assert_eq!(
            pane_activity(Some(&w), &seen(&[]), NOW),
            pa(Activity::Waiting, Some("input needed"))
        );
        assert_eq!(
            pane_activity(Some(&state(Some("idle"))), &seen(&[]), NOW).activity,
            Activity::Idle
        );
        // The shell status, an unknown one and none are idle, never busy.
        for s in [Some("shell"), Some("compacting"), None] {
            assert_eq!(
                pane_activity(Some(&state(s)), &seen(&[]), NOW).activity,
                Activity::Idle,
                "{s:?}"
            );
        }
    }

    #[test]
    fn job_liveness() {
        let s = seen(&["job-1"]);
        assert!(is_job_live(&active(), &s, NOW));
        assert!(is_job_live(
            &job(Some("blocked"), Some(fresh()), None),
            &s,
            NOW
        ));
        // First sighting: not live yet.
        assert!(!is_job_live(&active(), &seen(&[]), NOW));
        // Stale, missing or bad date.
        assert!(!is_job_live(
            &job(Some("active"), Some(stale()), None),
            &s,
            NOW
        ));
        assert!(!is_job_live(&job(Some("active"), None, None), &s, NOW));
        assert!(!is_job_live(
            &job(Some("active"), Some("not a date".into()), None),
            &s,
            NOW
        ));
        // Tempo idle, absent or unknown.
        for t in [Some("idle"), None, Some("draining")] {
            assert!(!is_job_live(&job(t, Some(fresh()), None), &s, NOW), "{t:?}");
        }
    }

    #[test]
    fn background_jobs_fold_by_severity() {
        let s = seen(&["job-1"]);
        let with = |status: &str, j: BackgroundJobState| {
            let mut st = state(Some(status));
            st.background = vec![j];
            st
        };
        // Idle session, live active job: busy with its detail.
        let st = with(
            "idle",
            job(Some("active"), Some(fresh()), Some("still working")),
        );
        assert_eq!(
            pane_activity(Some(&st), &s, NOW),
            pa(Activity::Busy, Some("still working"))
        );
        // Idle session, live blocked job: waiting.
        let st = with(
            "idle",
            job(Some("blocked"), Some(fresh()), Some("needs input")),
        );
        assert_eq!(
            pane_activity(Some(&st), &s, NOW),
            pa(Activity::Waiting, Some("needs input"))
        );
        // Only a stale job: idle.
        let st = with("idle", job(Some("active"), Some(stale()), None));
        assert_eq!(pane_activity(Some(&st), &s, NOW).activity, Activity::Idle);
        // Interactive waiting beats an active job.
        let mut st = with("waiting", active());
        st.waiting_for = Some("needs permission".into());
        assert_eq!(
            pane_activity(Some(&st), &s, NOW),
            pa(Activity::Waiting, Some("needs permission"))
        );
        // Waiting with no reason takes a blocked job's detail.
        let st = with(
            "waiting",
            job(Some("blocked"), Some(fresh()), Some("needs input")),
        );
        assert_eq!(
            pane_activity(Some(&st), &s, NOW),
            pa(Activity::Waiting, Some("needs input"))
        );
        // A blocked job under a busy session escalates to waiting.
        let st = with(
            "busy",
            job(Some("blocked"), Some(fresh()), Some("needs input")),
        );
        assert_eq!(
            pane_activity(Some(&st), &s, NOW),
            pa(Activity::Waiting, Some("needs input"))
        );
        // Busy session with a merely active job stays busy, no reason.
        let st = with("busy", active());
        assert_eq!(pane_activity(Some(&st), &s, NOW), pa(Activity::Busy, None));
        // First sighting of a blocked job: not yet waiting.
        let st = with(
            "idle",
            job(Some("blocked"), Some(fresh()), Some("needs input")),
        );
        assert_eq!(
            pane_activity(Some(&st), &seen(&[]), NOW).activity,
            Activity::Idle
        );
    }

    #[test]
    fn tab_fold_order() {
        assert_eq!(tab_activity(&[]), pa(Activity::None, None));
        assert_eq!(
            tab_activity(&[
                pa(Activity::Busy, None),
                pa(Activity::Waiting, Some("needs permission"))
            ]),
            pa(Activity::Waiting, Some("needs permission"))
        );
        assert_eq!(
            tab_activity(&[pa(Activity::Idle, None), pa(Activity::Busy, None)]).activity,
            Activity::Busy
        );
        assert_eq!(
            tab_activity(&[pa(Activity::None, None), pa(Activity::Idle, None)]).activity,
            Activity::Idle
        );
        // The first of equal rank wins.
        assert_eq!(
            tab_activity(&[pa(Activity::Busy, Some("a")), pa(Activity::Busy, Some("b"))]),
            pa(Activity::Busy, Some("a"))
        );
    }
}
