//! What a pane's terminal reports, as its tab takes it: titles, folders,
//! bells and clipboard writes.

use super::Tabs;
use super::TabsHost;
use crate::bell;
use crate::claude::monitor::ClaudeMonitor;
use crate::claude::title::classify_title;
use crate::engine::{ClipboardKind, EngineEvent};
use crate::host::Badge;
use crate::links::file_url::local_path;
use crate::panes::PaneId;
use crate::program_notice::{self, ProgramNotice};
use crate::program_status;
use crate::term_view::TerminalEvent;
use gpui::{AsyncApp, ClipboardItem, Context, WeakEntity};
use kimbo_core::attention::{Need, Raiser};
use kimbo_core::program_status::TurnKind;
use kimbo_core::workspace::TabId;
use kimbo_vt::osc::StatusReport;
use std::time::Duration;

/// The shortest time between two re-arms of a pane's bell flash (one
/// frame at 60 Hz).
pub(super) const FLASH_REARM: Duration = Duration::from_millis(16);

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl Tabs {
    /// `window_active`: the window is the key window (a bell in its
    /// focused pane in front badges nothing).
    pub(super) fn on_terminal_event<H: TabsHost>(
        &mut self,
        id: TabId,
        pane: PaneId,
        event: &TerminalEvent,
        window_active: bool,
        cx: &mut Context<H>,
    ) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        match event {
            TerminalEvent::Output => {
                let now = cx.background_executor().now();
                self.tabs[ix].rest.note_output(now);
                self.arm(id, cx);
            }
            // The pane stays, showing
            // "[Process exited]" (its view wrote it), until the user
            // closes it.
            TerminalEvent::Exited(code) => {
                log::debug!("tab {} pane {}: shell exited ({code:?})", id.0, pane.0);
            }
            TerminalEvent::Engine(EngineEvent::Bell) => {
                self.on_bell(id, ix, pane, window_active, cx)
            }
            TerminalEvent::Engine(EngineEvent::Notification { title, body }) => {
                if self.badge_unwatched(ix, pane, window_active, cx) {
                    let sent = ProgramNotice {
                        pane,
                        tab: self.label(ix),
                        title: title.clone(),
                        body: body.clone(),
                    };
                    // This window is being updated: show it once that is over.
                    cx.defer(move |cx| program_notice::deliver(cx, sent));
                }
            }
            TerminalEvent::Engine(EngineEvent::Clipboard { kind, data }) => match kind {
                ClipboardKind::Standard => self.on_copy(ix, pane, data, window_active, cx),
                // macOS has one clipboard; a program writing the X11
                // selection or primary buffer does not replace it.
                ClipboardKind::Selection | ClipboardKind::Primary => {
                    log::debug!("clipboard write to {kind:?} ignored");
                }
            },
            TerminalEvent::Engine(EngineEvent::ProgramStatus(report)) => {
                self.on_program_status(ix, pane, report.clone(), window_active, cx)
            }
            TerminalEvent::Engine(event) => self.on_engine_event(ix, pane, event, cx),
            // The host's or the find bar's.
            TerminalEvent::FindUpdated
            | TerminalEvent::PromptJumpUnavailable
            | TerminalEvent::ContextMenu(_)
            | TerminalEvent::PasteQuestion(_) => {}
            TerminalEvent::Typed => {
                if let Some(slot) = self.tabs[ix].panes.slot_mut(pane) {
                    slot.unseen = Default::default();
                    if let Some(saved) = &mut slot.resume {
                        saved.typed(unix_now());
                    }
                }
            }
        }
    }

    /// Pane `pane` of tab `ix` (id `id`) rang the bell: it flashes for
    /// [`bell::FLASH`] with "Flash on bell" on (another bell restarts it,
    /// at most once per [`FLASH_REARM`]),
    /// beeps with "Play sound on bell" on ([`bell::beep`]), and its tab
    /// gets [`Badge::Bell`] unless the pane is the focused one of the tab
    /// in front of the key window. A bell gives no pane badge.
    pub(super) fn on_bell<H: TabsHost>(
        &mut self,
        id: TabId,
        ix: usize,
        pane: PaneId,
        window_active: bool,
        cx: &mut Context<H>,
    ) {
        let prefs = &crate::settings::current(cx).prefs;
        let (visual, sound) = (prefs.bell_visual, prefs.bell_sound);
        let now = cx.background_executor().now();
        // A burst of bells re-arms the flash (a timer and a redraw) at
        // most once a frame.
        let armed_lately = self.tabs[ix]
            .panes
            .slot(pane)
            .and_then(|slot| slot.flash.as_ref())
            .is_some_and(|(until, _)| now < *until - bell::FLASH + FLASH_REARM);
        if visual && !armed_lately {
            let until = now + bell::FLASH;
            let timer = cx.spawn(async move |this: WeakEntity<H>, cx: &mut AsyncApp| {
                cx.background_executor().timer(bell::FLASH).await;
                this.update(cx, |this, cx| {
                    let tabs = this.tabs_mut();
                    let Some(ix) = tabs.index_of(id) else {
                        return;
                    };
                    let Some(slot) = tabs.tabs[ix].panes.slot_mut(pane) else {
                        return;
                    };
                    // Only this flash's own end: a later bell put
                    // its own deadline.
                    if slot.flash.as_ref().is_some_and(|(t, _)| *t == until) {
                        if let Some((_, timer)) = slot.flash.take() {
                            timer.detach();
                        }
                        cx.notify();
                    }
                })
                .ok();
            });
            if let Some(slot) = self.tabs[ix].panes.slot_mut(pane) {
                // Replacing the timer cancels the earlier flash's end.
                slot.flash = Some((until, timer));
            }
            cx.notify();
        }
        if sound {
            bell::beep(cx);
        }
        self.badge_unwatched(ix, pane, window_active, cx);
    }

    /// A program in `pane` of tab `ix` copies `data`, with "Let programs
    /// copy to the clipboard" on. The user is told when they are not
    /// looking at the pane: what they paste next is not what they copied.
    fn on_copy<H: TabsHost>(
        &mut self,
        ix: usize,
        pane: PaneId,
        data: &[u8],
        window_active: bool,
        cx: &mut Context<H>,
    ) {
        if !crate::settings::current(cx).prefs.programs_copy {
            return;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if !self.watched(ix, pane, window_active) {
            let tab = self.label(ix);
            // This window is being updated: show it once that is over.
            cx.defer(move |cx| program_notice::copied(cx, pane, &tab));
        }
    }

    /// Whether the user is looking at `pane` of tab `ix`: it is the focused
    /// one of the tab in front of the key window.
    pub(crate) fn watched(&self, ix: usize, pane: PaneId, window_active: bool) -> bool {
        window_active && ix == self.tabs.active() && self.tabs[ix].panes.active() == pane
    }

    /// A program in `pane` of tab `ix` reported its status. When it needs
    /// the user, finished or failed while they look elsewhere, the pane is
    /// marked and a notice names the tab. Of a pane that runs Claude only
    /// the mark comes: Claude's hooks send its notices.
    fn on_program_status<H: TabsHost>(
        &mut self,
        ix: usize,
        pane: PaneId,
        report: StatusReport,
        window_active: bool,
        cx: &mut Context<H>,
    ) {
        let Some(turn) = program_status::take(cx, pane, report) else {
            return;
        };
        if self.watched(ix, pane, window_active) {
            return;
        }
        let (need, title) = match turn.kind {
            TurnKind::Blocked => (Need::Reported, "An agent is waiting for you"),
            TurnKind::Finished => (Need::Finished, "An agent finished"),
            TurnKind::Failed => (Need::Finished, "An agent failed"),
        };
        self.mark(ix, pane, Raiser::Program, need, window_active);
        cx.notify();
        if ClaudeMonitor::global(cx).runs_claude(pane) {
            return;
        }
        let sent = ProgramNotice {
            pane,
            title: title.into(),
            tab: self.label(ix),
            body: turn.text.unwrap_or_default(),
        };
        // This window is being updated: show it once that is over.
        cx.defer(move |cx| program_notice::deliver(cx, sent));
    }

    /// Something happened in `pane` of tab `ix`: the tab gets
    /// [`Badge::Bell`] unless the user is looking at the pane
    /// ([`Self::watched`]). Gives whether they are not.
    fn badge_unwatched<H: TabsHost>(
        &mut self,
        ix: usize,
        pane: PaneId,
        window_active: bool,
        cx: &mut Context<H>,
    ) -> bool {
        let watched = self.watched(ix, pane, window_active);
        if !watched {
            let tab = &mut self.tabs[ix];
            if !tab.bell_panes.contains(&pane) {
                tab.bell_panes.push(pane);
            }
            if self.set_badge(ix, Badge::Bell) {
                cx.notify();
            }
        }
        !watched
    }

    /// The user looks at the focused pane of the tab in front, when
    /// `window_active` (the window is key): nothing it raised is unseen any
    /// more, and the tab loses its [`Badge::Bell`] when that pane rang.
    /// Gives whether the badge cleared.
    pub(crate) fn note_watched(&mut self, window_active: bool) -> bool {
        let Some(tab) = self.tabs.front_mut() else {
            return false;
        };
        if !window_active {
            return false;
        }
        let focused = tab.panes.active();
        if let Some(slot) = tab.panes.slot_mut(focused) {
            slot.unseen = Default::default();
        }
        if tab.badge != Some(Badge::Bell) || !tab.bell_panes.contains(&focused) {
            return false;
        }
        tab.badge = None;
        tab.bell_panes.clear();
        true
    }

    pub(super) fn on_engine_event<H: TabsHost>(
        &mut self,
        ix: usize,
        pane: PaneId,
        event: &EngineEvent,
        cx: &mut Context<H>,
    ) {
        let tab = &mut self.tabs[ix];
        match event {
            // Any pane's title labels the tab, the latest one winning.
            EngineEvent::Title(title) => {
                ClaudeMonitor::note_title(cx, pane, title);
                // Codex's spinner and Claude's glyphs say what the program
                // does (the dot shows it), not what the tab is.
                let title = crate::confirm::printable(&classify_title(title).title);
                let title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
                if tab.title != title {
                    tab.title = title;
                    cx.notify();
                }
            }
            // `on_terminal_event` took these.
            EngineEvent::Bell
            | EngineEvent::Notification { .. }
            | EngineEvent::Clipboard { .. }
            | EngineEvent::ProgramStatus(_) => {}
            // Where a pane split from this one starts, and what its head
            // shows.
            EngineEvent::Cwd(value) => {
                if let Some(path) = local_path(value) {
                    tab.panes.set_osc7_cwd(pane, path, cx);
                    cx.notify();
                }
            }
            // The host's ([`TabsHost::on_pane_event`]).
            EngineEvent::Command(_) => {}
            // The view keeps these.
            EngineEvent::ColorsChanged
            | EngineEvent::RenderHold(_)
            | EngineEvent::InlineImage(..)
            | EngineEvent::ImagesCleared(_) => {}
        }
    }
}
