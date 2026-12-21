//! Tabs behind another: hidden, hibernated once quiet, and shown again.

use super::Tabs;
use super::TabsHost;
use gpui::{App, AsyncApp, Context, Task, WeakEntity};
use kimbo_core::workspace::TabId;
use std::time::{Duration, Instant};

/// A hidden tab is hibernated once it has been hidden this long...
pub const HIBERNATE_HIDDEN_FOR: Duration = Duration::from_secs(5);

/// ...and has had no output for this long.
pub const HIBERNATE_IDLE_FOR: Duration = Duration::from_secs(2);

/// The hibernation state of a hidden tab.
pub(super) struct Hidden {
    since: Instant,
    last_output: Instant,
    /// `hibernate()` ran after the last output.
    hibernated: bool,
    /// Wakes at the next deadline; `None` once hibernated (output arms it
    /// again).
    timer: Option<Task<()>>,
}

impl Hidden {
    /// Its panes had output: it is awake until they are quiet again.
    pub(super) fn note_output(&mut self, now: Instant) {
        self.last_output = now;
        self.hibernated = false;
    }

    fn deadline(&self) -> Instant {
        (self.since + HIBERNATE_HIDDEN_FOR).max(self.last_output + HIBERNATE_IDLE_FOR)
    }
}

impl Tabs {
    /// Tab `ix` is hidden and was hibernated after its last output.
    pub fn is_hibernated(&self, ix: usize) -> bool {
        self.tabs[ix].hidden.as_ref().is_some_and(|h| h.hibernated)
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
        let was_hidden = tab.hidden.take().is_some();
        tab.badge = None;
        tab.bell_panes.clear();
        for (_, slot) in tab.panes.slots_mut() {
            slot.view.update(cx, |view, cx| view.set_visible(true, cx));
        }
        if was_hidden {
            tab.panes.read_cwds(cx);
        }
    }

    pub(super) fn hide<H: TabsHost>(&mut self, ix: usize, cx: &mut Context<H>) {
        let now = cx.background_executor().now();
        let tab = &mut self.tabs[ix];
        for (_, slot) in tab.panes.slots() {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        tab.hidden = Some(Hidden {
            since: now,
            last_output: now,
            hibernated: false,
            timer: None,
        });
        let id = tab.id;
        self.arm(id, cx);
    }

    /// Starts the hibernation timer of hidden tab `id` if it has none. The
    /// timer sleeps until the deadline, which output may move later while
    /// it sleeps, so it checks again when it wakes.
    pub(super) fn arm<H: TabsHost>(&mut self, id: TabId, cx: &mut Context<H>) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        let Some(hidden) = self.tabs[ix].hidden.as_mut() else {
            return;
        };
        if hidden.timer.is_some() {
            return;
        }
        let deadline = hidden.deadline();
        hidden.timer = Some(
            cx.spawn(async move |this: WeakEntity<H>, cx: &mut AsyncApp| {
                let mut deadline = deadline;
                loop {
                    let now = cx.background_executor().now();
                    if now < deadline {
                        cx.background_executor().timer(deadline - now).await;
                    }
                    let next = this.update(cx, |this, cx| this.tabs_mut().hibernate_if_due(id, cx));
                    match next {
                        Ok(Some(later)) => deadline = later,
                        _ => break,
                    }
                }
            }),
        );
    }

    /// Hibernates hidden tab `id` if its deadline has passed. Returns the
    /// new deadline when output moved it.
    pub(super) fn hibernate_if_due<H: TabsHost>(
        &mut self,
        id: TabId,
        cx: &mut Context<H>,
    ) -> Option<Instant> {
        let now = cx.background_executor().now();
        let ix = self.index_of(id)?;
        let tab = &mut self.tabs[ix];
        let hidden = tab.hidden.as_mut()?;
        let deadline = hidden.deadline();
        if now < deadline {
            return Some(deadline);
        }
        // The timer is the task running this: detached rather than dropped
        // (cancelled) from inside its own poll; its loop ends on `None`.
        if let Some(timer) = hidden.timer.take() {
            timer.detach();
        }
        hidden.hibernated = true;
        let started = Instant::now();
        let saved: usize = tab
            .panes
            .slots()
            .map(|(_, slot)| slot.view.read(cx).pane().engine().hibernate())
            .sum();
        let took = started.elapsed();
        tab.hibernate_took = Some(took);
        log::debug!("tab {}: hibernated in {took:?}, {saved} bytes saved", id.0);
        None
    }
}
