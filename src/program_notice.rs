//! Notifications a program in a pane sends (OSC 9, OSC 777): a toast in
//! its window and, when that window is not in front, a system notification.
//! The text is untrusted and any file shown with `cat` can hold one, so it
//! is cleaned, cut and rate limited per pane.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Global};
use kimbo_core::panes::PaneId;

use crate::host;
use crate::notice::{self, Toast};
use crate::system_alert::{self, clean_text};

/// A pane shows at most one notification in this long; more are dropped.
pub const GAP: Duration = Duration::from_secs(1);
/// The same text again within this long is dropped.
pub const REPEAT_GAP: Duration = Duration::from_secs(5);
const TOAST_DURATION: Duration = Duration::from_secs(8);

/// What a program sent, as it came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramNotice {
    pub pane: PaneId,
    /// The pane's tab: the headline when the program gave none.
    pub tab: String,
    pub title: String,
    pub body: String,
}

/// The last notification a pane showed.
struct Shown {
    at: Instant,
    text: (String, String),
}

#[derive(Default)]
struct Gate(HashMap<PaneId, Shown>);

impl Global for Gate {}

impl Gate {
    /// Whether `pane` may show `text` now; if so it counts as shown.
    fn admit(&mut self, pane: PaneId, text: (String, String), now: Instant) -> bool {
        self.0
            .retain(|_, s| now.saturating_duration_since(s.at) < REPEAT_GAP);
        let blocked = self
            .0
            .get(&pane)
            .is_some_and(|s| s.text == text || now.saturating_duration_since(s.at) < GAP);
        if !blocked {
            self.0.insert(pane, Shown { at: now, text });
        }
        !blocked
    }
}

/// Shows `sent`, unless it is empty, comes too soon or the setting is off.
/// Call it outside any window update, for a pane the user is not looking
/// at.
pub fn deliver(cx: &mut App, sent: ProgramNotice) {
    if !crate::settings::current(cx).prefs.notify_programs {
        return;
    }
    let (title, body) = (clean_text(&sent.title), clean_text(&sent.body));
    if title.is_empty() && body.is_empty() {
        return;
    }
    let pane = sent.pane;
    let Some(window) = host::pane_window(cx, pane) else {
        return;
    };
    let now = cx.background_executor().now();
    let text = (title.clone(), body.clone());
    if !cx.default_global::<Gate>().admit(pane, text, now) {
        return;
    }
    let title = if title.is_empty() {
        clean_text(&sent.tab)
    } else {
        title
    };
    let mut toast = Toast::info(title.clone())
        .duration(TOAST_DURATION)
        // The window is being updated while its toast is clicked: focus once
        // that is over.
        .on_click(move |_, cx| cx.defer(move |cx| host::focus_pane(cx, pane, false)));
    if !body.is_empty() {
        toast = toast.detail(body.clone());
    }
    notice::show_in(cx, Some(window), toast);
    if cx.active_window() != Some(window) {
        let tag = format!("program-{}", pane.0).into();
        system_alert::show(cx, pane, tag, title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_pane_has_its_own_limits() {
        let mut gate = Gate::default();
        let start = Instant::now();
        let (a, b) = (PaneId(1), PaneId(2));
        let mut admit = |pane, body: &str, ms| {
            let text = (String::new(), body.to_string());
            gate.admit(pane, text, start + Duration::from_millis(ms))
        };
        assert!(admit(a, "one", 0));
        assert!(!admit(a, "two", 999), "within a second");
        assert!(admit(b, "one", 999), "another pane");
        assert!(admit(a, "two", 1000));
        assert!(!admit(a, "two", 5999), "the same text within five");
        assert!(admit(a, "two", 6000));
    }
}
