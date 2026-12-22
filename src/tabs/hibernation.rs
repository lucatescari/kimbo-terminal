//! Tabs behind another, and compressing the history of every tab.

use super::Tabs;
use super::TabsHost;
use gpui::{App, AsyncApp, Context, Task, WeakEntity};
use kimbo_core::workspace::TabId;
use std::time::{Duration, Instant};

/// A hidden tab is hibernated once it has been hidden this long...
pub const HIBERNATE_HIDDEN_FOR: Duration = Duration::from_secs(5);

/// ...and has had no output for this long.
pub const HIBERNATE_IDLE_FOR: Duration = Duration::from_secs(2);

/// The history of a tab that is never quiet (a spinner, a log) is
/// compressed this long after its first output since the last time.
pub const COMPRESS_BUSY_AFTER: Duration = Duration::from_secs(30);

/// When a tab's history is compressed next.
#[derive(Default)]
pub(super) struct Rest {
    /// Behind another tab since then.
    hidden_since: Option<Instant>,
    /// The first and the last output since the history was compressed.
    output: Option<(Instant, Instant)>,
    /// Wakes at the next deadline; `None` once compressed (output arms it
    /// again).
    timer: Option<Task<()>>,
}

impl Rest {
    /// Its panes had output.
    pub(super) fn note_output(&mut self, now: Instant) {
        let first = self.output.map_or(now, |(first, _)| first);
        self.output = Some((first, now));
    }

    fn deadline(&self) -> Option<Instant> {
        let (first, last) = self.output?;
        let due = (last + HIBERNATE_IDLE_FOR).min(first + COMPRESS_BUSY_AFTER);
        Some(match self.hidden_since {
            Some(since) => due.max(since + HIBERNATE_HIDDEN_FOR),
            None => due,
        })
    }
}

impl Tabs {
    /// Tab `ix` is hidden and was hibernated after its last output.
    pub fn is_hibernated(&self, ix: usize) -> bool {
        let rest = &self.tabs[ix].rest;
        rest.hidden_since.is_some() && rest.output.is_none()
    }

    /// How long the last `hibernate()` of tab `ix` took (wall time, on the
    /// UI thread); `None` before its first.
    pub fn hibernate_took(&self, ix: usize) -> Option<Duration> {
        self.tabs[ix].hibernate_took
    }

    /// Brings tab `ix`'s view back. A tab that was hidden has its cwd read
    /// at once: hidden tabs are not polled, so the folder may have changed
    /// meanwhile. A tab just opened keeps the folder `new_tab` gave it
    /// (its shell may not have changed to its launch folder yet).
    pub(super) fn show(&mut self, ix: usize, cx: &mut App) {
        let tab = &mut self.tabs[ix];
        let was_hidden = tab.rest.hidden_since.take().is_some();
        tab.badge = None;
        tab.bell_panes.clear();
        let focused = tab.panes.active();
        if let Some(slot) = tab.panes.slot_mut(focused) {
            slot.unseen = Default::default();
        }
        for (_, slot) in tab.panes.slots_mut() {
            slot.view.update(cx, |view, cx| view.set_visible(true, cx));
        }
        if was_hidden {
            tab.panes.read_cwds(cx);
            self.show_reader(ix, true, cx);
        }
    }

    pub(super) fn hide<H: TabsHost>(&mut self, ix: usize, cx: &mut Context<H>) {
        let now = cx.background_executor().now();
        let tab = &mut self.tabs[ix];
        for (_, slot) in tab.panes.slots() {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        tab.rest.hidden_since = Some(now);
        tab.rest.note_output(now);
        let id = tab.id;
        self.show_reader(ix, false, cx);
        self.arm(id, cx);
    }

    /// Starts the timer that compresses tab `id` if it has none. The
    /// timer sleeps until the deadline, which output may move later while
    /// it sleeps, so it checks again when it wakes.
    pub(super) fn arm<H: TabsHost>(&mut self, id: TabId, cx: &mut Context<H>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        let rest = &mut self.tabs[ix].rest;
        if rest.timer.is_some() {
            return;
        }
        let Some(deadline) = rest.deadline() else {
            return;
        };
        rest.timer = Some(
            cx.spawn(async move |this: WeakEntity<H>, cx: &mut AsyncApp| {
                let mut deadline = deadline;
                loop {
                    let now = cx.background_executor().now();
                    if now < deadline {
                        cx.background_executor().timer(deadline - now).await;
                    }
                    let next = this.update(cx, |this, cx| this.tabs_mut().compress_if_due(id, cx));
                    match next {
                        Ok(Some(later)) => deadline = later,
                        _ => break,
                    }
                }
            }),
        );
    }

    /// Compresses the history of tab `id` if its deadline has passed.
    /// Returns the new deadline when output moved it.
    pub(super) fn compress_if_due<H: TabsHost>(
        &mut self,
        id: TabId,
        cx: &mut Context<H>,
    ) -> Option<Instant> {
        let now = cx.background_executor().now();
        let ix = self.index_of(id)?;
        let tab = &mut self.tabs[ix];
        let deadline = tab.rest.deadline()?;
        if now < deadline {
            return Some(deadline);
        }
        // The timer is the task running this: detached rather than dropped
        // (cancelled) from inside its own poll; its loop ends on `None`.
        if let Some(timer) = tab.rest.timer.take() {
            timer.detach();
        }
        tab.rest.output = None;
        let started = Instant::now();
        let saved: usize = tab
            .panes
            .slots()
            .map(|(_, slot)| slot.view.read(cx).pane().engine().hibernate())
            .sum();
        let took = started.elapsed();
        tab.hibernate_took = Some(took);
        log::debug!(
            "tab {}: history compressed in {took:?}, {saved} bytes saved",
            id.0
        );
        None
    }
}
