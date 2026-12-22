//! System notifications that belong to a pane: posting one, and bringing
//! its pane forward when the user clicks it. Their text comes from programs
//! and is untrusted: [`clean_text`] it first.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Global, SharedString, SystemNotification, SystemNotificationResponse};
use kimbo_core::panes::PaneId;

use crate::host;

/// A click on the system notification focuses the pane for this long.
pub const FOCUS_TTL: Duration = Duration::from_secs(30);
/// The most characters of a program's text a notification shows.
pub const MAX_TEXT_CHARS: usize = 300;

/// Where a click on each notification goes, by its tag, and until when.
#[derive(Default)]
struct PendingFocus(HashMap<SharedString, (PaneId, Instant)>);

impl Global for PendingFocus {}

/// Drops control, bidi and line-break characters and cuts to
/// [`MAX_TEXT_CHARS`] (an ellipsis marks the cut).
pub fn clean_text(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|&c| kimbo_core::names::is_shown(c) && !matches!(c, '\u{2028}' | '\u{2029}'))
        .collect();
    let clean = clean.trim();
    if clean.chars().count() > MAX_TEXT_CHARS {
        let cut: String = clean.chars().take(MAX_TEXT_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        clean.to_string()
    }
}

/// Posts a system notification for `pane`. One with the `tag` of an earlier
/// one replaces it.
pub fn show(cx: &mut App, pane: PaneId, tag: SharedString, title: String, body: String) {
    cx.show_system_notification(SystemNotification {
        tag: tag.clone(),
        title: title.into(),
        body: body.into(),
        actions: vec![],
    });
    let now = cx.background_executor().now();
    let pending = cx.default_global::<PendingFocus>();
    pending.0.retain(|_, (_, until)| *until >= now);
    pending.0.insert(tag, (pane, now + FOCUS_TTL));
}

/// A click on a system notification brings its pane forward, within
/// [`FOCUS_TTL`]. Registered by [`crate::init`].
pub fn on_response(response: SystemNotificationResponse, cx: &mut App) {
    let now = cx.background_executor().now();
    let Some((pane, until)) = cx.default_global::<PendingFocus>().0.remove(&response.tag) else {
        return;
    };
    if now > until {
        return;
    }
    // The pane may have moved to another window since: found anew.
    host::focus_pane(cx, pane, true);
}
