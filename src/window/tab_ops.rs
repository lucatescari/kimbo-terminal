//! Opening, closing, reopening, moving and switching tabs.

use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{Entity, WeakEntity, Window};

use crate::chrome::tab_drag::{ease_scroll, Release};
use crate::controls::{perform, WindowControl};
use crate::engine::EngineEvent;
use crate::look;
use crate::mascot::KimboEvent;
use crate::panes::PaneId;
use crate::session::book::BookWindow;
use crate::session::closed::{capture_leaves, probe_claude, ClosedTab, CLAUDE_PROBE_BUDGET};
use crate::session::WindowEntry;
use crate::startup::Startup;
use crate::tabs::{Badge, Tabs, TabsHost};
use crate::term_view::{TerminalEvent, TerminalView};
use crate::KimboWindow;

impl TabsHost for KimboWindow {
    fn tabs_mut(&mut self) -> &mut Tabs {
        &mut self.tabs
    }

    fn on_pane_event(
        &mut self,
        pane: PaneId,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::ContextMenu(at) => self.open_terminal_menu(view, *at, cx),
            TerminalEvent::Typed => self.on_typed(cx),
            TerminalEvent::Document(path) => self.read_document(pane, path.clone(), window, cx),
            TerminalEvent::PasteQuestion(text) => self.ask_paste(view, text.clone(), window, cx),
            // The view forwards these only with shell integration on;
            // starts and ends need not pair up.
            TerminalEvent::Engine(EngineEvent::Command(command)) => {
                self.on_command(pane, *command, cx)
            }
            TerminalEvent::PromptJumpUnavailable => self.on_prompt_jump_unavailable(window, cx),
            TerminalEvent::Output
            | TerminalEvent::Exited(_)
            | TerminalEvent::FindUpdated
            | TerminalEvent::Engine(_) => {}
        }
    }
}

impl KimboWindow {
    /// How many closed tabs ⌘⇧T can reopen in this window.
    pub fn closed_tab_count(&self) -> usize {
        self.workspace.closed.len()
    }

    /// A closed tab of this window is still being captured.
    pub fn closed_captures_pending(&self) -> bool {
        self.workspace.closed.pending() > 0
    }

    /// Test seam: sets tab `ix`'s user name and title override.
    #[doc(hidden)]
    pub fn set_tab_names(
        &mut self,
        ix: usize,
        user_name: Option<String>,
        title_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.tabs.set_names(ix, user_name, title_override);
        cx.notify();
    }

    /// Opens a tab in front (⌘T, the + button, the palette) in the focused
    /// pane's folder: its shell's, else the last one read, else its OSC 7
    /// value ([`crate::panes::PaneGroup::cwd`]). With none, HOME with `Startup`
    /// (the app), else the launch's default (tests, the bench). A
    /// shell that cannot start is logged and no tab opens.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = (!self.tabs.is_empty()).then(|| {
            let panes = self.tabs.panes(self.tabs.active());
            panes.cwd(panes.active(), cx)
        });
        let focused = focused.flatten();
        let cwd = match cx.try_global::<Startup>() {
            Some(s) => s.launch_dir(focused),
            None => focused,
        };
        let before = self.tabs.len();
        self.new_tab_in(cwd, window, cx);
        if self.tabs.len() > before {
            self.mascot_event(KimboEvent::TabCreated, cx);
        }
    }

    /// Opens a tab in front in `cwd` (`None`: the launch's default
    /// folder). A shell that cannot start is logged, the bell rings and no
    /// tab opens.
    pub fn new_tab_in(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let look = look::current(cx).clone();
        if let Err(error) = self.tabs.new_tab_at(cwd, &look, window, cx) {
            self.shell_did_not_start("open a tab", &error, window, cx);
            return;
        }
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A folder from Finder or a link (`crate::os`): a tab in front at
    /// `dir`. Under a dialog nothing opens, as a file drop there does not:
    /// the tab would take the keys the dialog holds. Returns whether a tab
    /// opened.
    pub(crate) fn open_folder_tab(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog_open() {
            return false;
        }
        let before = self.tabs.len();
        self.new_tab_in(Some(dir), window, cx);
        let opened = self.tabs.len() > before;
        if opened {
            self.mascot_event(KimboEvent::TabCreated, cx);
        }
        opened
    }

    /// Closes tab `ix`; the last tab closes the window, and the session is
    /// saved first without that tab (the next start opens a fresh one).
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let closes_window = self.tabs.len() == 1;
        if closes_window {
            let empty = BookWindow {
                entry: WindowEntry {
                    key: self.key.clone(),
                    bounds: None,
                    active_tab: 0,
                    tabs: Vec::new(),
                },
                panes: Vec::new(),
            };
            self.save_final_session(Some(empty), cx);
        }
        if closes_window {
            perform(WindowControl::Close, window, cx);
            return;
        }
        if let Some(taken) = self.tabs.take_tab(ix, window, cx) {
            self.capture_closed(taken, window, cx);
        }
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A user closed a tab (not the window's last): its panes are captured
    /// off the UI thread ([`capture_leaves`]: scrollback and the Claude
    /// probe, within [`CLAUDE_PROBE_BUDGET`]), then dropped, which ends
    /// their shells; the entry goes on the window's closed stack.
    /// A ⌘⇧T pressed meanwhile waits for it ([`ClosedTabs::request_reopen`]).
    fn capture_closed(
        &mut self,
        mut taken: crate::tabs::TakenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.workspace.closed.begin();
        let sources = std::mem::take(&mut taken.sources);
        let capture = cx
            .background_executor()
            .spawn(async move { capture_leaves(sources, CLAUDE_PROBE_BUDGET, probe_claude) });
        cx.spawn_in(
            window,
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                let leaves = capture.await;
                let entry = ClosedTab {
                    shape: taken.shape.clone(),
                    leaves,
                    name: taken.name.clone(),
                    user_name: taken.user_name.clone(),
                    title_override: taken.title_override.clone(),
                    original_index: taken.index,
                    focused_leaf: taken.focused_leaf,
                };
                // The panes end here (their views drop on the UI thread).
                drop(taken);
                this.update_in(cx, |this, window, cx| {
                    this.workspace.closed.finish(seq, entry);
                    this.run_reopens(window, cx);
                    // The menu item and the key follow the stack.
                    cx.notify();
                })
                .ok();
            },
        )
        .detach();
    }

    /// ⌘⇧T: reopens the tab closed last in this window ([`Tabs::insert_tab_at`])
    /// where it was, in front. While a close is still being captured the
    /// press waits for it, so the tab closed a moment ago comes back;
    /// presses queue in order, at most one per entry. Nothing when the
    /// stack is empty and no capture runs. A tab that cannot be rebuilt
    /// goes back on the stack and the bell rings.
    pub fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.closed.request_reopen() {
            self.run_reopens(window, cx);
        }
    }

    /// Serves the reopens whose captures have ended.
    fn run_reopens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut reopened = false;
        while let Some(entry) = self.workspace.closed.next_reopen() {
            let look = look::current(cx).clone();
            let home = cx.try_global::<Startup>().and_then(|s| s.home.clone());
            let result = self.tabs.insert_tab_at(
                &entry,
                entry.original_index,
                home.as_deref(),
                &look,
                window,
                cx,
            );
            if let Err(error) = result {
                self.workspace.closed.push_back(entry);
                self.shell_did_not_start("reopen the tab", &error, window, cx);
                break;
            }
            reopened = true;
        }
        if reopened {
            self.after_focus_change(window, cx);
            self.autosave_now(cx);
        }
        cx.notify();
    }

    /// Gives tab `ix` `badge` (the more urgent one stays) and redraws.
    pub fn set_tab_badge(&mut self, ix: usize, badge: Badge, cx: &mut Context<Self>) {
        if self.tabs.set_badge(ix, badge) {
            cx.notify();
        }
    }

    /// Moves tab `from` to `to` ([`Tabs::move_tab`]) and saves the
    /// session.
    pub fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if self.tabs.move_tab(from, to) {
            self.autosave_now(cx);
            cx.notify();
        }
    }

    /// A primary press on tab `ix` at `x`: a click or the start of a drag
    /// ([`crate::chrome::tab_drag`]). Under an open dialog no tab press starts:
    /// its scrim covers the tab row.
    pub(crate) fn press_tab(&mut self, ix: usize, x: f32) {
        if self.dialog_open() {
            return;
        }
        if ix < self.tabs.len() {
            let id = self.tabs.id(ix);
            self.tab_strip.press(id, x);
        }
    }

    /// Whether a tab press is held and the strip owns the pointer
    /// ([`tab_drag_catcher`]). A press still held when a dialog opened is
    /// forgotten: under Settings, the welcome or the palette the catcher
    /// never acts.
    pub(super) fn tab_press_live(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.tab_strip.pressed() {
            return false;
        }
        if self.dialog_open() {
            self.tab_strip.forget();
            cx.notify();
            return false;
        }
        true
    }

    /// The pointer moved to `x` while a tab press is held (`held`: the
    /// primary button is still down). Returns whether the motion is the
    /// strip's (no element under the pointer sees it). A motion with no
    /// button held means the release was lost: the press is forgotten.
    pub(super) fn tab_motion(&mut self, x: f32, held: bool, cx: &mut Context<Self>) -> bool {
        if !held {
            self.tab_strip.forget();
            cx.notify();
            return false;
        }
        if self.tab_strip.motion(x) {
            cx.notify();
        }
        if self.tab_strip.auto_scroll_speed() != 0.0 && !self.tab_strip.auto_scrolling() {
            let task = cx.spawn(async move |this: WeakEntity<KimboWindow>, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let going = this.update(cx, |this, cx| {
                    let speed = this.tab_strip.auto_scroll_speed();
                    let at = this.tab_strip.scrolled();
                    // Nothing to scroll (no overflow, or at the end): the
                    // next motion in the zone starts it again.
                    if speed == 0.0 || !this.tab_strip.set_scrolled(at + speed) {
                        this.tab_strip.auto_scroll_stopped();
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            });
            self.tab_strip.set_auto_scroll(task);
        }
        true
    }

    /// The primary button came up at height `y` while a tab press was
    /// held: a click (within the row) activates the tab, a drag moves it,
    /// a cancelled drag does nothing.
    pub(super) fn tab_release(&mut self, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_strip.release(&self.tabs.ids(), y) {
            Some(Release::Click(ix)) => self.activate_tab(ix, window, cx),
            Some(Release::Move { from, to }) => self.move_tab(from, to, cx),
            Some(Release::Nothing) | None => {}
        }
        cx.notify();
    }

    /// An overflow arrow: scrolls the tab row by one tab, over
    /// [`crate::chrome::tab_drag::ARROW_SCROLL_DURATION`] (at once with reduce
    /// motion).
    pub(crate) fn scroll_tabs(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(to) = self.tab_strip.arrow_target(right) else {
            return;
        };
        if crate::ui::motion::forced(cx) {
            self.tab_strip.set_anim(None);
            if self.tab_strip.set_scrolled(to) {
                cx.notify();
            }
            return;
        }
        let from = self.tab_strip.scrolled();
        let start = cx.background_executor().now();
        let task = cx.spawn(async move |this: WeakEntity<KimboWindow>, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(8))
                .await;
            let now = cx.background_executor().now();
            let done = this.update(cx, |this, cx| {
                let (x, done) = ease_scroll(from, to, start, now);
                this.tab_strip.set_scrolled(x);
                cx.notify();
                done
            });
            if !matches!(done, Ok(false)) {
                break;
            }
        });
        self.tab_strip.set_anim(Some(task));
    }

    /// A wheel turn over the tab strip: stops an arrow's eased scroll.
    pub(crate) fn tab_wheel(&mut self) {
        self.tab_strip.wheel();
    }

    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// The next tab, wrapping (⌘]).
    pub(super) fn activate_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_next(window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// The previous tab, wrapping (⌘[).
    pub(super) fn activate_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_prev(window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// Closes the tab in front with all its panes (⌘⇧W); the last tab
    /// closes the window, as does a window with no terminal.
    pub(super) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close_tab(window, cx);
    }
}
