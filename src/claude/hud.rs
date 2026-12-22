//! The HUD strip's model: which spans a pane's Claude strip shows, in
//! what order, with the account gate on the rate limits.
//!
//! Pure: no gpui, no clock (`now_ms` is passed in), no I/O.

pub use kimbo_claude::ClaudeStatus;
use kimbo_claude::SessionId;
use kimbo_claude_statusline::{LimitWindow, RateLimits};

use super::account::AccountInfo;
use super::pricing::{estimate_cost, format_cost, format_duration, format_tokens};

/// What a span is, for its colour and weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudRole {
    Badge,
    Email,
    Session,
    Model,
    Sep,
    Tokens,
    Arrow,
    Cost,
    Duration,
    Mode,
    Count,
    LimitLabel,
    Limit,
    LimitWarn,
    LimitDanger,
    Stale,
    Upgrade,
}

/// What clicking a span copies.
#[derive(Clone, Debug, PartialEq)]
pub enum CopyTarget {
    /// The account email (toast `Copied email`).
    Email(String),
    /// `claude --resume <id>` (toast `Copied resume command`).
    Resume(String),
}

/// One span of the strip.
#[derive(Clone, Debug, PartialEq)]
pub struct HudSegment {
    pub text: String,
    pub role: HudRole,
    pub copy: Option<CopyTarget>,
    pub tooltip: Option<String>,
    /// Part of a stale rate-limit run: drawn faded.
    pub dim: bool,
}

/// The HUD settings (`claude_hud_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudPrefs {
    pub enabled: bool,
    pub extended: bool,
    pub show_plan: bool,
}

/// A rate-limit snapshot older than this is marked stale: the numbers only
/// change when Claude runs a turn, so an idle session freezes them.
pub const STALE_AFTER_MS: u64 = 300_000;

fn seg(text: impl Into<String>, role: HudRole) -> HudSegment {
    HudSegment {
        text: text.into(),
        role,
        copy: None,
        tooltip: None,
        dim: false,
    }
}

fn sep() -> HudSegment {
    seg("·", HudRole::Sep)
}

/// The strip for one pane, or `None` when it is hidden (the HUD is off, or
/// no Claude session runs there). The order: badge,
/// email, session, model, then the rate limits when there is a snapshot for
/// this account (else tokens and cost), duration, the extended fields, and
/// the upgrade pill when Claude is too old for limits.
pub fn hud_segments(
    status: Option<&ClaudeStatus>,
    account: Option<&AccountInfo>,
    limits: Option<&RateLimits>,
    prefs: HudPrefs,
    now_ms: u64,
) -> Option<Vec<HudSegment>> {
    if !prefs.enabled {
        return None;
    }
    let status = status?;
    let mut out = Vec::new();

    let mut badge = seg("◉", HudRole::Badge);
    badge.tooltip = Some("Claude Code session".into());
    out.push(badge);

    match account.filter(|a| a.logged_in).and_then(|a| {
        a.email
            .as_deref()
            .map(|e| (e, a.subscription_type.as_deref()))
    }) {
        Some((email, plan)) => {
            let text = match plan.filter(|_| prefs.show_plan) {
                Some(plan) => format!("{email} ({plan})"),
                None => email.to_string(),
            };
            let mut s = seg(text, HudRole::Email);
            s.copy = Some(CopyTarget::Email(email.to_string()));
            out.push(s);
        }
        None => out.push(seg("not logged in", HudRole::Email)),
    }

    out.push(sep());
    let mut session = seg(
        status.session_id.chars().take(8).collect::<String>(),
        HudRole::Session,
    );
    // The strip shows eight characters: an id that is more than a bare UUID
    // could put a command on the clipboard that nobody saw.
    session.copy = SessionId::parse(&status.session_id)
        .map(|id| CopyTarget::Resume(format!("claude --resume {id}")));
    out.push(session);

    if let Some(model) = status.model.as_deref() {
        out.push(sep());
        out.push(seg(
            model.strip_prefix("claude-").unwrap_or(model),
            HudRole::Model,
        ));
    }

    // The statusLine JSON has no email; the cache's account_email comes from
    // ~/.claude.json. Hide the limits when the two accounts differ, or they
    // would show another account's usage.
    let mismatch = matches!((account.and_then(|a| a.email.as_deref()), limits.and_then(|l| l.account_email.as_deref())),
                            (Some(a), Some(l)) if a != l);
    let show_limits = limits.is_some_and(|l| !l.version_too_old) && !mismatch;

    out.push(sep());
    match limits.filter(|_| show_limits) {
        Some(l) => push_limits(&mut out, l, now_ms),
        None => {
            out.push(seg("↑", HudRole::Arrow));
            out.push(seg(
                format!("{} ", format_tokens(status.input_tokens)),
                HudRole::Tokens,
            ));
            out.push(seg("↓", HudRole::Arrow));
            out.push(seg(format_tokens(status.output_tokens), HudRole::Tokens));
            out.push(sep());
            let cost = estimate_cost(
                status.model.as_deref(),
                status.input_tokens,
                status.output_tokens,
            );
            out.push(seg(
                cost.map_or_else(|| "cost unknown".to_string(), format_cost),
                HudRole::Cost,
            ));
        }
    }

    out.push(sep());
    out.push(seg(
        format_duration(now_ms.saturating_sub(status.started_at_ms)),
        HudRole::Duration,
    ));

    if prefs.extended {
        if let Some(mode) = status.permission_mode.as_deref() {
            out.push(sep());
            out.push(seg(mode, HudRole::Mode));
        }
        out.push(sep());
        out.push(seg(
            format!("{} msgs", status.message_count),
            HudRole::Count,
        ));
        out.push(sep());
        out.push(seg(format!("{} tools", status.tool_count), HudRole::Count));
    }

    if limits.is_some_and(|l| l.version_too_old) {
        let mut pill = seg("Update Claude Code ≥2.1.80 for limits", HudRole::Upgrade);
        pill.tooltip = Some("Rate-limit display requires Claude Code 2.1.80 or newer.".into());
        out.push(pill);
    }
    Some(out)
}

/// `5h <n>% · Wk <n>%`, faded with a ` · stale <age>` suffix when the
/// snapshot is older than [`STALE_AFTER_MS`].
fn push_limits(out: &mut Vec<HudSegment>, l: &RateLimits, now_ms: u64) {
    let age = now_ms.saturating_sub(l.captured_at_ms);
    let stale = age > STALE_AFTER_MS;
    let start = out.len();
    push_window(out, "5h", l.five_hour.as_ref(), now_ms);
    out.push(seg(" · ", HudRole::Sep));
    push_window(out, "Wk", l.seven_day.as_ref(), now_ms);
    if stale {
        for s in &mut out[start..] {
            s.dim = true;
        }
        let mut marker = seg(format!(" · stale {}", format_duration(age)), HudRole::Stale);
        marker.tooltip = Some(format!(
            "last seen {} min ago, may be out of date",
            age / 60_000
        ));
        out.push(marker);
    }
}

/// `<label> ` then the percentage (warn from 80, danger from 95, tooltip
/// `<label> resets in <duration>`), `↻` once the reset time passed, or
/// `--%` with no window.
fn push_window(out: &mut Vec<HudSegment>, label: &str, w: Option<&LimitWindow>, now_ms: u64) {
    out.push(seg(format!("{label} "), HudRole::LimitLabel));
    let Some(w) = w else {
        out.push(seg("--%", HudRole::Limit));
        return;
    };
    let reset_ms = w.resets_at.saturating_mul(1000);
    if reset_ms < now_ms {
        out.push(seg("↻", HudRole::Limit));
        return;
    }
    let role = match w.used_percentage {
        95.. => HudRole::LimitDanger,
        80.. => HudRole::LimitWarn,
        _ => HudRole::Limit,
    };
    let mut pct = seg(format!("{}%", w.used_percentage), role);
    pct.tooltip = Some(format!(
        "{label} resets in {}",
        format_duration(reset_ms - now_ms)
    ));
    out.push(pct);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_claude_statusline::LimitWindow;

    const NOW: u64 = 1_800_000_000_000;
    const ID: &str = "6523937f-34ba-4eec-b5f8-615d4958802f";

    fn status() -> ClaudeStatus {
        ClaudeStatus {
            session_id: ID.into(),
            model: Some("claude-opus-5-5".into()),
            started_at_ms: NOW - 65 * 60_000,
            input_tokens: 45_000,
            output_tokens: 1_200_000,
            permission_mode: Some("acceptEdits".into()),
            message_count: 3,
            tool_count: 2,
        }
    }

    fn account(email: &str) -> AccountInfo {
        AccountInfo {
            logged_in: true,
            email: Some(email.into()),
            subscription_type: Some("max".into()),
        }
    }

    fn window(pct: u8, resets_in_ms: i64) -> Option<LimitWindow> {
        Some(LimitWindow {
            used_percentage: pct,
            resets_at: ((NOW as i64 + resets_in_ms) / 1000) as u64,
        })
    }

    fn limits(email: Option<&str>) -> RateLimits {
        RateLimits {
            five_hour: window(47, 2 * 3_600_000),
            seven_day: window(96, 3 * 86_400_000),
            captured_at_ms: NOW - 30_000,
            version_too_old: false,
            account_email: email.map(Into::into),
        }
    }

    fn prefs() -> HudPrefs {
        HudPrefs {
            enabled: true,
            extended: false,
            show_plan: false,
        }
    }

    fn texts(segs: &[HudSegment]) -> Vec<&str> {
        segs.iter().map(|s| s.text.as_str()).collect()
    }

    fn has_role(segs: &[HudSegment], role: HudRole) -> bool {
        segs.iter().any(|s| s.role == role)
    }

    fn find<'a>(segs: &'a [HudSegment], text: &str) -> &'a HudSegment {
        segs.iter()
            .find(|s| s.text == text)
            .unwrap_or_else(|| panic!("no {text:?} in {:?}", texts(segs)))
    }

    fn limit_roles() -> [HudRole; 3] {
        [HudRole::Limit, HudRole::LimitWarn, HudRole::LimitDanger]
    }

    #[test]
    fn limits_mode_matches_today() {
        let a = account("a@x");
        let l = limits(Some("a@x"));
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        let t = texts(&segs);
        let at = t.iter().position(|s| *s == "5h ").expect("5h label");
        assert_eq!(&t[at..at + 5], &["5h ", "47%", " · ", "Wk ", "96%"]);
        assert_eq!(segs[at].role, HudRole::LimitLabel);
        assert_eq!(segs[at + 1].role, HudRole::Limit);
        assert_eq!(segs[at + 1].tooltip.as_deref(), Some("5h resets in 2h 0m"));
        assert_eq!(segs[at + 4].role, HudRole::LimitDanger);
        assert!(segs.iter().all(|s| !s.dim));
        // Limits replace the tokens and the cost.
        assert!(!has_role(&segs, HudRole::Tokens));
        assert!(!has_role(&segs, HudRole::Cost));
        // 80 is a warning, 79 is not.
        let mut l = limits(Some("a@x"));
        l.five_hour = window(80, 3_600_000);
        l.seven_day = window(79, 3_600_000);
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        assert_eq!(find(&segs, "80%").role, HudRole::LimitWarn);
        assert_eq!(find(&segs, "79%").role, HudRole::Limit);
        // 95 is danger.
        l.five_hour = window(95, 3_600_000);
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        assert_eq!(find(&segs, "95%").role, HudRole::LimitDanger);
    }

    #[test]
    fn account_switch_hides_previous_limits() {
        // Usage stamped for a@x must never show while b@x is logged in.
        let b = account("b@x");
        let stamped_a = limits(Some("a@x"));
        let segs = hud_segments(Some(&status()), Some(&b), Some(&stamped_a), prefs(), NOW).unwrap();
        assert!(
            !segs.iter().any(|s| limit_roles().contains(&s.role)),
            "a@x's usage shown for b@x: {:?}",
            texts(&segs)
        );
        assert!(!segs
            .iter()
            .any(|s| s.text.contains("47%") || s.text.contains("96%")));
        assert!(has_role(&segs, HudRole::Tokens));
        assert_eq!(find(&segs, "b@x").role, HudRole::Email);
        // An unstamped snapshot cannot be checked: shown.
        let unstamped = limits(None);
        let segs = hud_segments(Some(&status()), Some(&b), Some(&unstamped), prefs(), NOW).unwrap();
        assert!(segs.iter().any(|s| s.role == HudRole::LimitDanger));
        // No account known: shown.
        let segs = hud_segments(Some(&status()), None, Some(&stamped_a), prefs(), NOW).unwrap();
        assert!(segs.iter().any(|s| s.role == HudRole::LimitDanger));
        // The matching account: shown.
        let a = account("a@x");
        let segs = hud_segments(Some(&status()), Some(&a), Some(&stamped_a), prefs(), NOW).unwrap();
        assert!(segs.iter().any(|s| s.role == HudRole::LimitDanger));
    }

    #[test]
    fn stale_after_five_minutes() {
        let a = account("a@x");
        let mut l = limits(Some("a@x"));
        l.captured_at_ms = NOW - 12 * 60_000;
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        for s in segs.iter().filter(|s| limit_roles().contains(&s.role)) {
            assert!(s.dim, "{:?} not dimmed", s.text);
        }
        assert!(find(&segs, "5h ").dim);
        let stale = find(&segs, " · stale 12m");
        assert_eq!(stale.role, HudRole::Stale);
        assert_eq!(
            stale.tooltip.as_deref(),
            Some("last seen 12 min ago, may be out of date")
        );
        // Exactly five minutes is not stale yet.
        l.captured_at_ms = NOW - STALE_AFTER_MS;
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        assert!(!has_role(&segs, HudRole::Stale));
        assert!(segs.iter().all(|s| !s.dim));
    }

    #[test]
    fn passed_reset_shows_refresh_glyph() {
        let a = account("a@x");
        let mut l = limits(Some("a@x"));
        l.five_hour = window(47, -1_000);
        l.seven_day = None;
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        let t = texts(&segs);
        let at = t.iter().position(|s| *s == "5h ").unwrap();
        assert_eq!(&t[at..at + 5], &["5h ", "↻", " · ", "Wk ", "--%"]);
        assert_eq!(segs[at + 1].tooltip, None);
        assert!(!t.iter().any(|s| s.contains('\u{2014}')), "{t:?}");
    }

    #[test]
    fn fallback_tokens_cost_duration() {
        let a = account("a@x");
        let segs = hud_segments(Some(&status()), Some(&a), None, prefs(), NOW).unwrap();
        let joined: String = texts(&segs).concat();
        assert!(joined.contains("↑45K ↓1.2M"), "{joined}");
        assert_eq!(find(&segs, "↑").role, HudRole::Arrow);
        assert_eq!(find(&segs, "↓").role, HudRole::Arrow);
        assert!(has_role(&segs, HudRole::Tokens));
        // opus-5-5: 0.045 * 4 + 1.2 * 20 = 24.18
        assert_eq!(find(&segs, "~$24.18").role, HudRole::Cost);
        assert_eq!(find(&segs, "1h 5m").role, HudRole::Duration);
        // A priced model, small numbers.
        let mut s = status();
        s.model = Some("claude-sonnet-5-5".into());
        s.input_tokens = 150_000;
        s.output_tokens = 200_000;
        let segs = hud_segments(Some(&s), Some(&a), None, prefs(), NOW).unwrap();
        assert!(find(&segs, "~$2.30").role == HudRole::Cost);
        assert_eq!(find(&segs, "sonnet-5-5").role, HudRole::Model);
        // An unknown model.
        s.model = Some("gpt-9".into());
        let segs = hud_segments(Some(&s), Some(&a), None, prefs(), NOW).unwrap();
        assert_eq!(find(&segs, "cost unknown").role, HudRole::Cost);
        assert_eq!(find(&segs, "gpt-9").role, HudRole::Model);
        // No model: no model span, cost unknown.
        s.model = None;
        s.started_at_ms = NOW - 12 * 60_000;
        let segs = hud_segments(Some(&s), Some(&a), None, prefs(), NOW).unwrap();
        assert!(!has_role(&segs, HudRole::Model));
        assert!(segs.iter().any(|x| x.text == "cost unknown"));
        assert_eq!(find(&segs, "12m").role, HudRole::Duration);
        // The order: badge, email, session, model, tokens, cost,
        // duration, separated by dots.
        let segs = hud_segments(Some(&status()), Some(&a), None, prefs(), NOW).unwrap();
        assert_eq!(
            texts(&segs),
            vec![
                "◉", "a@x", "·", "6523937f", "·", "opus-5-5", "·", "↑", "45K ", "↓", "1.2M", "·",
                "~$24.18", "·", "1h 5m"
            ]
        );
        assert_eq!(segs[0].role, HudRole::Badge);
        assert_eq!(segs[0].tooltip.as_deref(), Some("Claude Code session"));
        assert_eq!(segs[2].role, HudRole::Sep);
    }

    #[test]
    fn extended_plan_and_upgrade() {
        let a = account("a@x");
        let ext = HudPrefs {
            enabled: true,
            extended: true,
            show_plan: true,
        };
        let segs = hud_segments(Some(&status()), Some(&a), None, ext, NOW).unwrap();
        let t = texts(&segs);
        let tail = &t[t.len() - 6..];
        assert_eq!(tail, &["·", "acceptEdits", "·", "3 msgs", "·", "2 tools"]);
        assert_eq!(find(&segs, "acceptEdits").role, HudRole::Mode);
        assert_eq!(find(&segs, "3 msgs").role, HudRole::Count);
        assert_eq!(find(&segs, "2 tools").role, HudRole::Count);
        let email = find(&segs, "a@x (max)");
        assert_eq!(email.copy, Some(CopyTarget::Email("a@x".into())));
        // No permission mode: no mode span, counts still there.
        let mut s = status();
        s.permission_mode = None;
        let segs = hud_segments(Some(&s), Some(&a), None, ext, NOW).unwrap();
        assert!(!has_role(&segs, HudRole::Mode));
        assert!(segs.iter().any(|x| x.text == "3 msgs"));
        // Plan off: the email alone.
        let segs = hud_segments(Some(&status()), Some(&a), None, prefs(), NOW).unwrap();
        assert!(segs.iter().any(|x| x.text == "a@x"));
        assert!(!has_role(&segs, HudRole::Count));
        // Too old for limits: tokens, and the pill at the end.
        let mut l = limits(Some("a@x"));
        l.version_too_old = true;
        let segs = hud_segments(Some(&status()), Some(&a), Some(&l), prefs(), NOW).unwrap();
        assert!(has_role(&segs, HudRole::Tokens));
        assert!(!segs.iter().any(|x| limit_roles().contains(&x.role)));
        let pill = segs.last().unwrap();
        assert_eq!(pill.role, HudRole::Upgrade);
        assert_eq!(pill.text, "Update Claude Code ≥2.1.80 for limits");
        assert_eq!(
            pill.tooltip.as_deref(),
            Some("Rate-limit display requires Claude Code 2.1.80 or newer.")
        );
    }

    #[test]
    fn disabled_or_no_session_is_none() {
        let a = account("a@x");
        let off = HudPrefs {
            enabled: false,
            ..prefs()
        };
        assert!(hud_segments(Some(&status()), Some(&a), None, off, NOW).is_none());
        assert!(hud_segments(None, Some(&a), None, prefs(), NOW).is_none());
        for acct in [
            None,
            Some(AccountInfo {
                logged_in: false,
                email: Some("a@x".into()),
                subscription_type: None,
            }),
            Some(AccountInfo {
                logged_in: true,
                email: None,
                subscription_type: None,
            }),
        ] {
            let segs = hud_segments(Some(&status()), acct.as_ref(), None, prefs(), NOW).unwrap();
            let e = &segs[1];
            assert_eq!(e.text, "not logged in");
            assert_eq!(e.role, HudRole::Email);
            assert_eq!(e.copy, None);
        }
    }

    #[test]
    fn copy_targets() {
        let a = account("a@x");
        let segs = hud_segments(Some(&status()), Some(&a), None, prefs(), NOW).unwrap();
        assert_eq!(
            find(&segs, "a@x").copy,
            Some(CopyTarget::Email("a@x".into()))
        );
        let session = find(&segs, "6523937f");
        assert_eq!(session.role, HudRole::Session);
        assert_eq!(
            session.copy,
            Some(CopyTarget::Resume(format!("claude --resume {ID}")))
        );
        // Only those two are copyable.
        assert_eq!(segs.iter().filter(|s| s.copy.is_some()).count(), 2);
        // A short or non-ASCII id is cut by chars, never mid-char.
        let mut s = status();
        s.session_id = "ééééééééé".into();
        let segs = hud_segments(Some(&s), Some(&a), None, prefs(), NOW).unwrap();
        assert!(segs.iter().any(|x| x.text == "éééééééé"));
    }

    /// Anything but a bare UUID could carry a second command past the eight
    /// characters the strip shows.
    #[test]
    fn a_session_id_that_is_no_uuid_offers_no_copy() {
        for id in [
            "6523937f; touch /tmp/x",
            "6523937f-34ba-4eec-b5f8-615d4958802f\ntouch /tmp/x",
            "-c",
            "",
        ] {
            let mut s = status();
            s.session_id = id.into();
            let segs = hud_segments(Some(&s), None, None, prefs(), NOW).unwrap();
            let session = segs.iter().find(|x| x.role == HudRole::Session).unwrap();
            assert_eq!(session.copy, None, "{id:?}");
        }
    }
}
