//! The tabs of a window, and hibernation tier 1 for the hidden ones.
//!
//! [`Tabs`] belongs to its [`KimboWindow`]: each tab is one
//! [`TerminalView`] (one pane), and only the tab in front is drawn. The
//! window renders the active tab's view under the tab row
//! ([`crate::chrome::tab_row`]), which reads the labels, activity and
//! hover state kept here.
//!
//! Hibernation tier 1, what keeps memory low with many tabs:
//!
//! - A tab that goes behind another calls the engine's
//!   `set_visible(false)`, and its view drops its shaped rows and its copy
//!   of the grid at once ([`TerminalView::set_visible`]).
//! - Once it has been hidden for [`HIBERNATE_HIDDEN_FOR`] and has had no
//!   output for [`HIBERNATE_IDLE_FOR`], it calls the engine's
//!   `hibernate()` (kimbo-vt compresses its cold history; alacritty has
//!   nothing to compress and returns 0).
//! - Its shell keeps running: output is still fed while hidden, and each
//!   output re-arms the idle timer, so a busy tab is hibernated 2 s after
//!   it goes quiet (and again after each later burst).
//! - Coming to the front calls `set_visible(true)` and draws from scratch.
//!
//! Events: the view is the only consumer of its pane's events (see
//! `term_view`); the tab handles what it re-emits. A title labels the tab
//! (else the basename of its cwd, else the shell's name), a bell in a
//! hidden tab gives it activity (a dot in the tab row) until it is shown, an OSC 52 clipboard write goes to the
//! system clipboard (reads are answered empty by the engine, ruling P6), a
//! notification is logged, and a shell that exited closes its tab (and the
//! window with its last tab, as the Tauri app does).
//!
//! A tab's working folder is read from its shell when the tab opens and
//! whenever it comes to the front, and the window's cwd poll reads the tab
//! in front every [`CWD_POLL`] (hidden tabs are not read); the folder
//! labels the tab and fills the pane head and status bar ([`PaneInfo`]).
//!
//! The timers run on gpui's executor clock, which tests advance.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::controls::{perform, WindowControl};
use crate::engine::{ClipboardKind, EngineEvent};
use crate::look::Look;
use crate::term_view::{spawn_pane, TerminalEvent, TerminalView};
use crate::KimboWindow;
use gpui::prelude::*;
use gpui::{App, AsyncApp, ClipboardItem, Context, Entity, Subscription, Task, WeakEntity, Window};

/// A hidden tab is hibernated once it has been hidden this long...
pub const HIBERNATE_HIDDEN_FOR: Duration = Duration::from_secs(5);
/// ...and has had no output for this long.
pub const HIBERNATE_IDLE_FOR: Duration = Duration::from_secs(2);
/// How often the working folder of the tab in front is read from its
/// shell (spec 9: every 2 s, parity with today's app).
pub const CWD_POLL: Duration = Duration::from_secs(2);

/// What the pane head and the status bar show about a pane.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneInfo {
    /// The tab's creation order in its window, from 1 (`pty<N>`). It
    /// stays when tabs before it close.
    pub number: u32,
    /// The basename of the program the pane started (`zsh`).
    pub shell: String,
    /// The shell's OS process id.
    pub pid: u32,
    /// The shell's working folder, once the poll has read it.
    pub cwd: Option<PathBuf>,
}

/// A tab's identity for the life of its window (indices move when a tab
/// before it closes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TabId(u64);

/// The hibernation state of a hidden tab.
struct Hidden {
    since: Instant,
    last_output: Instant,
    /// `hibernate()` ran after the last output.
    hibernated: bool,
    /// Wakes at the next deadline; `None` once hibernated (output arms it
    /// again).
    timer: Option<Task<()>>,
}

impl Hidden {
    fn deadline(&self) -> Instant {
        (self.since + HIBERNATE_HIDDEN_FOR).max(self.last_output + HIBERNATE_IDLE_FOR)
    }
}

struct Tab {
    id: TabId,
    view: Entity<TerminalView>,
    /// The folder the tab was opened in (`None`: the launch's default).
    opened_in: Option<PathBuf>,
    /// Set by the program (OSC 0, 2); `None` until then or when cleared.
    title: Option<String>,
    /// The shell's working folder, once known ([`Tabs::set_cwd`]).
    cwd: Option<PathBuf>,
    /// A bell rang while the tab was hidden.
    bell: bool,
    /// The basename of the program the pane started.
    shell: String,
    /// The shell's OS process id.
    pid: u32,
    /// `Some` while the tab is behind another.
    hidden: Option<Hidden>,
    /// Wall time of the last `hibernate()` call, which runs on the UI
    /// thread holding the engine lock (the bench harness reports it).
    hibernate_took: Option<Duration>,
    _events: Subscription,
}

/// The tabs of one window. Always at least one while the window is open,
/// unless the first shell could not start.
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    /// The label of a tab whose program set no title and whose cwd is
    /// not known.
    shell_name: String,
    /// The tab under the pointer in the tab row.
    hovered: Option<TabId>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

impl Tabs {
    pub fn new() -> Self {
        Tabs {
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            shell_name: String::from("shell"),
            hovered: None,
        }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The index of the tab in front.
    pub fn active(&self) -> usize {
        self.active
    }

    /// The view of tab `ix`. Panics when there is no such tab.
    pub fn view(&self, ix: usize) -> &Entity<TerminalView> {
        &self.tabs[ix].view
    }

    /// The view of the tab in front.
    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.get(self.active).map(|tab| &tab.view)
    }

    /// The name tab `ix` shows: the program's title, else the basename of
    /// its cwd, else the shell's name. (User names come in phase 2.)
    pub fn label(&self, ix: usize) -> String {
        let tab = &self.tabs[ix];
        if let Some(title) = &tab.title {
            return title.clone();
        }
        if let Some(cwd) = &tab.cwd {
            return match cwd.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => cwd.display().to_string(),
            };
        }
        self.shell_name.clone()
    }

    /// Tab `ix` rang the bell while hidden and has not been shown since.
    pub fn has_activity(&self, ix: usize) -> bool {
        self.tabs[ix].bell
    }

    /// Records tab `ix`'s working folder, which labels it when its program
    /// set no title. The caller redraws.
    pub fn set_cwd(&mut self, ix: usize, cwd: PathBuf) {
        if let Some(tab) = self.tabs.get_mut(ix) {
            tab.cwd = Some(cwd);
        }
    }

    /// What the pane head and status bar show for tab `ix`. Panics when
    /// there is no such tab.
    pub fn pane_info(&self, ix: usize) -> PaneInfo {
        let tab = &self.tabs[ix];
        PaneInfo {
            number: u32::try_from(tab.id.0 + 1).unwrap_or(u32::MAX),
            shell: tab.shell.clone(),
            pid: tab.pid,
            cwd: tab.cwd.clone(),
        }
    }

    /// Reads the working folder of the tab in front from its shell and
    /// stores it. Hidden tabs are not read. Returns whether it changed.
    pub(crate) fn poll_cwd(&mut self, cx: &App) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        let Some(cwd) = tab.view.read(cx).pane().cwd() else {
            return false;
        };
        if tab.cwd.as_ref() == Some(&cwd) {
            return false;
        }
        tab.cwd = Some(cwd);
        true
    }

    /// The window's cwd poll: every [`CWD_POLL`] on the executor's clock,
    /// [`Self::poll_cwd`], redrawing only on a change. Ends with the
    /// window.
    pub(crate) fn start_cwd_poll(cx: &mut Context<KimboWindow>) -> Task<()> {
        cx.spawn(
            async move |this: WeakEntity<KimboWindow>, cx: &mut AsyncApp| loop {
                cx.background_executor().timer(CWD_POLL).await;
                let polled = this.update(cx, |this, cx| {
                    if this.tabs_mut().poll_cwd(cx) {
                        cx.notify();
                    }
                });
                if polled.is_err() {
                    break;
                }
            },
        )
    }

    /// Whether the pointer is over tab `ix` in the tab row.
    pub fn is_hovered(&self, ix: usize) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|tab| self.hovered == Some(tab.id))
    }

    /// The pointer entered (`true`) or left tab `ix` in the tab row.
    pub(crate) fn set_hovered(&mut self, ix: usize, hovered: bool) -> bool {
        let Some(id) = self.tabs.get(ix).map(|tab| tab.id) else {
            return false;
        };
        let before = self.hovered;
        if hovered {
            self.hovered = Some(id);
        } else if self.hovered == Some(id) {
            self.hovered = None;
        }
        before != self.hovered
    }

    /// No tab is hovered (the window lost focus).
    pub(crate) fn clear_hover(&mut self) {
        self.hovered = None;
    }

    /// Tab `ix` is hidden and was hibernated after its last output.
    pub fn is_hibernated(&self, ix: usize) -> bool {
        self.tabs[ix].hidden.as_ref().is_some_and(|h| h.hibernated)
    }

    /// How long the last `hibernate()` of tab `ix` took (wall time, on the
    /// UI thread); `None` before its first.
    pub fn hibernate_took(&self, ix: usize) -> Option<Duration> {
        self.tabs[ix].hibernate_took
    }

    /// The folder each tab was opened in, in tab order.
    pub fn cwds(&self) -> Vec<Option<PathBuf>> {
        self.tabs.iter().map(|tab| tab.opened_in.clone()).collect()
    }

    /// Tab `ix`'s shell's live folder (from the OS), `None` when it cannot
    /// be read.
    pub fn live_cwd(&self, ix: usize, cx: &gpui::App) -> Option<PathBuf> {
        self.tabs.get(ix)?.view.read(cx).pane().cwd()
    }

    /// The folder each tab's session entry saves, in tab order: the
    /// shell's live folder, else the folder the tab was opened in.
    pub fn session_cwds(&self, cx: &gpui::App) -> Vec<Option<PathBuf>> {
        (0..self.tabs.len())
            .map(|ix| {
                self.live_cwd(ix, cx)
                    .or_else(|| self.tabs[ix].opened_in.clone())
            })
            .collect()
    }

    /// Opens a tab after the others, in front, running the window's
    /// [`crate::TerminalLaunch`], coloured by `look`. On error (the shell
    /// could not start) nothing changes.
    pub fn new_tab(
        &mut self,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        self.new_tab_at(None, look, window, cx)
    }

    /// [`Tabs::new_tab`] in `cwd` (`None`: the launch's default folder).
    pub fn new_tab_at(
        &mut self,
        cwd: Option<PathBuf>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) -> anyhow::Result<()> {
        let (pane, font, shell) = spawn_pane(window, look, cwd.clone(), cx)?;
        self.shell_name = shell_name(shell.as_deref());
        let pid = pane.pid();
        // The launch folder at once, as today's app shows it; the poll
        // follows later changes.
        let start_cwd = pane.start_cwd();
        let view = cx.new(|cx| TerminalView::new(pane, look, &font, window, cx));
        let id = TabId(self.next_id);
        self.next_id += 1;
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            let before = this.tabs().len();
            this.tabs_mut().on_terminal_event(id, event, window, cx);
            // A shell that exited closed its tab: save at once (not when it
            // was the last tab, which closes the window instead).
            if this.tabs().len() < before {
                this.autosave_now(cx);
            }
        });
        self.tabs.push(Tab {
            id,
            view,
            opened_in: cwd,
            title: None,
            cwd: start_cwd,
            bell: false,
            shell: self.shell_name.clone(),
            pid,
            hidden: None,
            hibernate_took: None,
            _events: events,
        });
        let ix = self.tabs.len() - 1;
        if ix == 0 {
            self.active = 0;
            self.focus_active(window, cx);
            cx.notify();
        } else {
            self.activate(ix, window, cx);
        }
        Ok(())
    }

    /// Closes tab `ix` (its shell ends). The last tab closes the window
    /// instead, through the same route as the red light.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if ix >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            perform(WindowControl::Close, window, cx);
            return;
        }
        // Dropping the tab drops its view and so its pane, which ends the
        // shell's process tree.
        self.tabs.remove(ix);
        if ix < self.active {
            self.active -= 1;
        } else if ix == self.active {
            self.active = ix.min(self.tabs.len() - 1);
            self.show(self.active, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Brings tab `ix` to the front and hides the one that was there.
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if ix >= self.tabs.len() {
            return;
        }
        if ix != self.active {
            let old = self.active;
            if old < self.tabs.len() {
                self.hide(old, cx);
            }
            self.active = ix;
        }
        self.show(ix, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The tab after the one in front, wrapping.
    pub fn activate_next(&mut self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len(), window, cx);
        }
    }

    /// The tab before the one in front, wrapping.
    pub fn activate_prev(&mut self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if !self.tabs.is_empty() {
            let len = self.tabs.len();
            self.activate((self.active + len - 1) % len, window, cx);
        }
    }

    /// Applies `f` to every tab's view (theme and opacity changes reach
    /// hidden tabs too).
    pub fn for_each_view(
        &self,
        cx: &mut Context<KimboWindow>,
        mut f: impl FnMut(&mut TerminalView, &mut Context<TerminalView>),
    ) {
        for tab in &self.tabs {
            tab.view.update(cx, |view, cx| f(view, cx));
        }
    }

    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Brings tab `ix`'s view back. A tab that was hidden has its cwd read
    /// at once: hidden tabs are not polled, so the folder may have changed
    /// meanwhile. A tab just opened keeps the folder `new_tab` gave it
    /// (its shell may not have changed to its launch folder yet).
    fn show(&mut self, ix: usize, cx: &mut Context<KimboWindow>) {
        let tab = &mut self.tabs[ix];
        let was_hidden = tab.hidden.take().is_some();
        tab.bell = false;
        tab.view.update(cx, |view, cx| view.set_visible(true, cx));
        if was_hidden {
            if let Some(cwd) = tab.view.read(cx).pane().cwd() {
                tab.cwd = Some(cwd);
            }
        }
    }

    fn hide(&mut self, ix: usize, cx: &mut Context<KimboWindow>) {
        let now = cx.background_executor().now();
        let tab = &mut self.tabs[ix];
        tab.view.update(cx, |view, cx| view.set_visible(false, cx));
        tab.hidden = Some(Hidden {
            since: now,
            last_output: now,
            hibernated: false,
            timer: None,
        });
        let id = tab.id;
        self.arm(id, cx);
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<KimboWindow>) {
        if let Some(view) = self.active_view() {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
        }
    }

    /// Starts the hibernation timer of hidden tab `id` if it has none. The
    /// timer sleeps until the deadline, which output may move later while
    /// it sleeps, so it checks again when it wakes.
    fn arm(&mut self, id: TabId, cx: &mut Context<KimboWindow>) {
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
        hidden.timer = Some(cx.spawn(
            async move |this: WeakEntity<KimboWindow>, cx: &mut AsyncApp| {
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
            },
        ));
    }

    /// Hibernates hidden tab `id` if its deadline has passed. Returns the
    /// new deadline when output moved it.
    fn hibernate_if_due(&mut self, id: TabId, cx: &mut Context<KimboWindow>) -> Option<Instant> {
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
        let saved = tab.view.read(cx).pane().engine().hibernate();
        let took = started.elapsed();
        tab.hibernate_took = Some(took);
        log::debug!("tab {}: hibernated in {took:?}, {saved} bytes saved", id.0);
        None
    }

    fn on_terminal_event(
        &mut self,
        id: TabId,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<KimboWindow>,
    ) {
        let Some(ix) = self.index_of(id) else {
            return;
        };
        match event {
            TerminalEvent::Output => {
                let now = cx.background_executor().now();
                if let Some(hidden) = self.tabs[ix].hidden.as_mut() {
                    hidden.last_output = now;
                    hidden.hibernated = false;
                    self.arm(id, cx);
                }
            }
            TerminalEvent::Exited(code) => {
                log::debug!("tab {}: shell exited ({code:?})", id.0);
                self.close_tab(ix, window, cx);
            }
            TerminalEvent::Engine(event) => self.on_engine_event(ix, event, cx),
        }
    }

    fn on_engine_event(&mut self, ix: usize, event: &EngineEvent, cx: &mut Context<KimboWindow>) {
        let tab = &mut self.tabs[ix];
        match event {
            EngineEvent::Title(title) => {
                tab.title = (!title.is_empty()).then(|| title.clone());
                cx.notify();
            }
            EngineEvent::Bell => {
                if tab.hidden.is_some() && !tab.bell {
                    tab.bell = true;
                    cx.notify();
                }
            }
            EngineEvent::Clipboard { kind, data } => match kind {
                ClipboardKind::Standard => {
                    let text = String::from_utf8_lossy(data).into_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                // macOS has one clipboard; a program writing the X11
                // selection or primary buffer does not replace it.
                ClipboardKind::Selection | ClipboardKind::Primary => {
                    log::debug!("clipboard write to {kind:?} ignored");
                }
            },
            EngineEvent::Notification { title, body } => {
                log::info!("notification from tab {}: {title}: {body}", tab.id.0);
            }
            // Not used: the cwd that labels a tab is polled from the
            // shell's process ([`Tabs::set_cwd`]).
            EngineEvent::Cwd(_) => {}
            // The view keeps these.
            EngineEvent::ColorsChanged | EngineEvent::RenderHold(_) => {}
        }
    }
}

/// The last path component of the shell (`/bin/zsh` is `zsh`), from
/// `$SHELL` when the launch names none.
fn shell_name(shell: Option<&str>) -> String {
    let shell = shell
        .map(str::to_owned)
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/zsh".into());
    std::path::Path::new(&shell)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(shell)
}

#[cfg(test)]
mod tests {
    use crate::{open_main_window, TerminalLaunch};
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::PathBuf;

    /// F12: the label is the program's title, else the basename of the
    /// cwd (read when the tab opens, then by the poll through `set_cwd`),
    /// else the shell's name.
    #[gpui::test]
    async fn label_prefers_title_then_cwd_basename_then_shell(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let home =
            std::env::temp_dir().join(format!("kimbo-next-unit-tabs-label-{}", std::process::id()));
        cx.update(|cx| {
            crate::init(cx);
            cx.set_global(TerminalLaunch::isolated_sh(home.clone()));
        });
        let handle = cx
            .update(open_main_window)
            .await
            .expect("main window opens");
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();

        let label = |vcx: &mut VisualTestContext| {
            handle
                .update(vcx, |root, _, _| root.tabs().label(0))
                .expect("window open")
        };
        // The cwd is read when the tab opens: the shell's launch folder,
        // this test process's own (no launch folder is set).
        let launch_folder = std::env::current_dir().unwrap();
        let launch_name = launch_folder.file_name().unwrap().to_string_lossy();
        assert_eq!(label(&mut vcx), launch_name, "the launch folder, at once");

        handle
            .update(&mut vcx, |root, _, _| root.tabs_mut().tabs[0].cwd = None)
            .unwrap();
        assert_eq!(label(&mut vcx), "sh", "no title, no cwd: the shell");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut()
                    .set_cwd(0, PathBuf::from("/Users/someone/demo-app"))
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "demo-app", "the cwd's basename");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().set_cwd(0, PathBuf::from("/"))
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "/", "the root folder has no basename");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().tabs[0].title = Some("vim".into());
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "vim", "a title wins over the cwd");

        handle
            .update(&mut vcx, |root, _, _| {
                root.tabs_mut().tabs[0].title = None;
                root.tabs_mut().set_cwd(0, PathBuf::from("/tmp/project"));
            })
            .unwrap();
        assert_eq!(label(&mut vcx), "project", "the cwd again once cleared");
        let _ = std::fs::remove_dir_all(&home);
    }
}
