//! Confirmations: the dialog ([`dialog`]), what the close and quit
//! questions say ([`copy_for`]), which panes are busy ([`busy_panes`]),
//! and the text cleaners every name and title shares.

pub mod dialog;

pub use dialog::*;

use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, FutureExt as _, Task};

use crate::menus::APP_NAME;
use crate::pane::Pane;
use crate::panes::PaneId;

/// The close and quit questions' checkbox.
pub const DONT_ASK_AGAIN: &str = "Don't ask again";
/// Their secondary button.
pub const CANCEL: &str = "Cancel";

/// How long the busy check of all panes together may take. A pane whose
/// check has not answered by then counts as idle (today's
/// `catch(() => false)`): better to skip a question than to hang a close.
pub const BUSY_BUDGET: Duration = Duration::from_millis(300);

/// A pane with a program running in the foreground.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusyPane {
    pub pane: PaneId,
    /// The label of the pane's tab, as the questions name it.
    pub tab_label: String,
}

/// Which of `panes` (id, tab label, pane) run a foreground program. Every
/// check runs off the UI thread, all of them at once, within
/// [`BUSY_BUDGET`] in all; a check that does not finish in time counts as
/// not busy. The order is `panes`' order.
pub fn busy_panes<'a>(
    panes: impl Iterator<Item = (PaneId, String, &'a Pane)>,
    cx: &App,
) -> Task<Vec<BusyPane>> {
    let executor = cx.background_executor().clone();
    let deadline = Instant::now() + BUSY_BUDGET;
    let checks: Vec<(PaneId, String, Task<bool>)> = panes
        .map(|(pane, tab_label, p)| {
            let probe = p.busy_probe();
            let check = cx.background_spawn(async move { probe.is_busy(deadline) });
            (pane, tab_label, check)
        })
        .collect();
    cx.background_spawn(async move {
        let mut busy = Vec::new();
        for (pane, tab_label, check) in checks {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Ok(true) = check.with_timeout(left, &executor).await {
                busy.push(BusyPane { pane, tab_label });
            }
        }
        busy
    })
}

/// [`busy_panes`] answered at once, on the calling thread, when it can be:
/// each pane's PTY lock is tried once, never waited for. `None` when a lock
/// was taken (a write in flight): the caller then runs [`busy_panes`].
/// A close or quit of idle panes thus acts in the same turn, as it did
/// before any check (the session is saved before Quit returns).
pub fn busy_now<'a>(
    panes: impl Iterator<Item = (PaneId, String, &'a Pane)>,
) -> Option<Vec<BusyPane>> {
    let mut busy = Vec::new();
    for (pane, tab_label, p) in panes {
        if p.busy_probe().try_now()? {
            busy.push(BusyPane { pane, tab_label });
        }
    }
    Some(busy)
}

/// What a confirmation is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmKind {
    /// Closing one pane of a split.
    ClosePane,
    /// Closing a tab (or its only pane) with `busy` busy panes.
    CloseTab { busy: usize },
    /// Closing a window.
    CloseWindow,
    /// Quitting the app.
    Quit,
}

/// What a confirmation says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmCopy {
    pub title: String,
    pub body: String,
    /// The confirm button's label.
    pub confirm: &'static str,
}

/// Today's wording (`close-confirm.ts`, `quit-confirm.ts`'s
/// `describeBusy`) for `kind`. The window and quit bodies name the tabs
/// of `busy`.
pub fn copy_for(kind: ConfirmKind, busy: &[BusyPane]) -> ConfirmCopy {
    let copy = |title: &str, body: String, confirm| ConfirmCopy {
        title: title.to_string(),
        body,
        confirm,
    };
    match kind {
        ConfirmKind::ClosePane => copy(
            "Close pane?",
            "A process is still running in this pane. Close it and terminate the process?".into(),
            "Close",
        ),
        ConfirmKind::CloseTab { busy } => copy(
            "Close tab?",
            if busy <= 1 {
                "A process is still running in this tab. Close it and terminate the process?".into()
            } else {
                format!(
                    "{busy} panes in this tab are still running processes. Close the tab and terminate them all?"
                )
            },
            "Close",
        ),
        ConfirmKind::CloseWindow => copy(
            "Close window?",
            describe_busy(busy, "Close this window and terminate"),
            "Close",
        ),
        ConfirmKind::Quit => copy(
            &format!("Quit {APP_NAME}?"),
            describe_busy(busy, "Quit and terminate"),
            "Quit",
        ),
    }
}

/// `describeBusy`: one pane, one tab with several, or several tabs (at
/// most three named).
fn describe_busy(busy: &[BusyPane], action: &str) -> String {
    let names: Vec<String> = busy.iter().map(|b| printable(&b.tab_label)).collect();
    if names.len() == 1 {
        return format!("A process is still running in {}. {action} it?", names[0]);
    }
    let mut unique: Vec<&str> = Vec::new();
    for name in &names {
        if !unique.contains(&name.as_str()) {
            unique.push(name);
        }
    }
    let n = names.len();
    if unique.len() == 1 {
        return format!(
            "{n} panes are still running in {}. {action} them?",
            unique[0]
        );
    }
    let head = unique[..unique.len().min(3)].join(", ");
    let more = if unique.len() > 3 {
        format!(" and {} more", unique.len() - 3)
    } else {
        String::new()
    };
    format!(
        "{n} panes across {} tabs ({head}{more}) are still running. {action} them?",
        unique.len()
    )
}

/// `text` with control characters, Unicode format characters (category
/// Cf: bidi marks, embeddings, overrides and isolates, zero-width
/// characters, the BOM) and the line and paragraph separators removed, so a name cannot hide or reorder what is
/// shown.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() && !is_format_char(c) && !is_line_break(c))
        .collect()
}

/// Unicode's bidirectional formatting characters (the Arabic letter
/// mark, marks, embeddings, overrides and isolates: U+061C, U+200E,
/// U+200F, U+202A to U+202E, U+2066 to U+2069), which could reorder the
/// text around them. The one list every name and title cleaner uses.
pub fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// The Unicode line and paragraph separators (U+2028, U+2029), which are
/// not control characters but break a line.
fn is_line_break(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// Unicode general category Cf (format characters), Unicode 15.
pub fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{0600}'..='\u{0605}'
        | '\u{061C}'
        | '\u{06DD}'
        | '\u{070F}'
        | '\u{0890}'..='\u{0891}'
        | '\u{08E2}'
        | '\u{180E}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}'
        | '\u{FEFF}'
        | '\u{FFF9}'..='\u{FFFB}'
        | '\u{110BD}'
        | '\u{110CD}'
        | '\u{13430}'..='\u{1343F}'
        | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0001}'
        | '\u{E0020}'..='\u{E007F}')
}

/// `text` cut to at most `max` characters by replacing its middle with
/// `…`, so both the start and the end of a path stay visible.
pub fn middle_truncate(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max || max < 3 {
        return text.to_string();
    }
    let keep = max - 1;
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_drops_controls_and_format_chars() {
        assert_eq!(
            printable("a\u{202E}cod.exe\u{200B}b\u{1B}[31m"),
            "acod.exeb[31m"
        );
        assert_eq!(printable("plain name"), "plain name");
        assert_eq!(printable("\u{2066}x\u{2069}\u{FEFF}\u{00AD}"), "x");
        assert_eq!(printable("a\u{2028}b\u{2029}c"), "abc");
    }

    fn busy(names: &[&str]) -> Vec<BusyPane> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| BusyPane {
                pane: PaneId(i as u32),
                tab_label: name.to_string(),
            })
            .collect()
    }

    fn says(kind: ConfirmKind, busy: &[BusyPane]) -> (String, String, &'static str) {
        let copy = copy_for(kind, busy);
        (copy.title, copy.body, copy.confirm)
    }

    #[test]
    fn copy_matches_today() {
        let s = |t: &str| t.to_string();
        assert_eq!(
            says(ConfirmKind::ClosePane, &busy(&["a"])),
            (
                s("Close pane?"),
                s("A process is still running in this pane. Close it and terminate the process?"),
                "Close"
            )
        );
        assert_eq!(
            says(ConfirmKind::CloseTab { busy: 1 }, &busy(&["a"])),
            (
                s("Close tab?"),
                s("A process is still running in this tab. Close it and terminate the process?"),
                "Close"
            )
        );
        assert_eq!(
            says(ConfirmKind::CloseTab { busy: 2 }, &busy(&["a", "a"])),
            (
                s("Close tab?"),
                s("2 panes in this tab are still running processes. Close the tab and terminate them all?"),
                "Close"
            )
        );

        let one = busy(&["a"]);
        let same_tab = busy(&["a", "a"]);
        let five = busy(&["a", "b", "c", "d", "e"]);
        assert_eq!(
            says(ConfirmKind::Quit, &one),
            (
                format!("Quit {APP_NAME}?"),
                s("A process is still running in a. Quit and terminate it?"),
                "Quit"
            )
        );
        assert_eq!(
            says(ConfirmKind::Quit, &same_tab).1,
            "2 panes are still running in a. Quit and terminate them?"
        );
        assert_eq!(
            says(ConfirmKind::Quit, &five).1,
            "5 panes across 5 tabs (a, b, c and 2 more) are still running. Quit and terminate them?"
        );
        assert_eq!(
            says(ConfirmKind::Quit, &busy(&["a", "b", "a"])).1,
            "3 panes across 2 tabs (a, b) are still running. Quit and terminate them?"
        );
        assert_eq!(
            says(ConfirmKind::CloseWindow, &one),
            (
                s("Close window?"),
                s("A process is still running in a. Close this window and terminate it?"),
                "Close"
            )
        );
        assert_eq!(
            says(ConfirmKind::CloseWindow, &same_tab).1,
            "2 panes are still running in a. Close this window and terminate them?"
        );
        assert_eq!(
            says(ConfirmKind::CloseWindow, &five).1,
            "5 panes across 5 tabs (a, b, c and 2 more) are still running. Close this window and terminate them?"
        );
        // A tab name cannot reorder or break the body.
        assert_eq!(
            says(ConfirmKind::Quit, &busy(&["x\u{202E}y\n"])).1,
            "A process is still running in xy. Quit and terminate it?"
        );
    }

    #[test]
    fn middle_truncation_keeps_both_ends() {
        assert_eq!(middle_truncate("/short", 10), "/short");
        let cut = middle_truncate("/Users/x/aaaaaaaaaaaaaaaaaaaa/end", 16);
        assert_eq!(cut.chars().count(), 16);
        assert!(cut.starts_with("/Users/"), "{cut}");
        assert!(cut.ends_with("a/end"), "{cut}");
        assert!(cut.contains('…'));
    }
}
