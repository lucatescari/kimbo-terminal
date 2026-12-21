//! Splitting, closing, focusing and resizing panes, and files dropped on
//! them.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Bounds, Pixels, Point, Window};

use crate::look::{self};
use crate::mascot::KimboEvent;
use crate::panes::render::DraggedDivider;
use crate::panes::{dragged_ratio, PaneId, SplitDirection, SplitId};
use crate::settings::model::SplitTarget;
use crate::tabs::Badge;
use crate::KimboWindow;

impl KimboWindow {
    /// Closes pane `pane` of tab `tab` ([`Tabs::close_pane`]). A tab's
    /// last pane closes the tab through [`KimboWindow::close_tab`], so the
    /// last tab saves the session without it before the window closes.
    pub fn close_pane(
        &mut self,
        tab: usize,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.close_pane(tab, pane, window, cx) {
            self.close_tab(tab, window, cx);
            return;
        }
        self.after_focus_change(window, cx);
        // The tab's saved folder follows its focused pane, which may have
        // changed.
        self.autosave_now(cx);
    }

    /// Focuses pane `pane` of the tab in front ([`Tabs::focus_pane`]): a
    /// click in the pane. The saved folder follows the focused pane.
    /// A press on the pane that is already focused, with its view
    /// holding the keys, changes nothing: no re-render, no autosave.
    pub fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            let panes = self.tabs.panes(self.tabs.active());
            if panes.active() == pane
                && panes
                    .active_view()
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            {
                return;
            }
        }
        self.tabs.focus_pane(pane, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A primary press on `split`'s divider: where a drag would start
    /// from ([`crate::panes::render`]).
    pub(crate) fn press_divider(&mut self, press: DraggedDivider) {
        self.divider_press = Some(press);
    }

    /// gpui started the drag of the divider last pressed: it is live
    /// until the button is released (anywhere, also outside the window).
    pub(crate) fn start_divider_drag(&mut self, cx: &mut Context<Self>) {
        self.divider_drag = self.divider_press.take();
        cx.notify();
    }

    /// The divider drag in progress, if any.
    pub(crate) fn divider_drag(&self, cx: &App) -> Option<&DraggedDivider> {
        self.divider_drag.as_ref().filter(|_| cx.has_active_drag())
    }

    /// The pointer moved to `pointer` in a drag of `split`'s divider, in
    /// a split `container_len` long: the split's first child takes the
    /// pointer's travel since the press, each side at least `MIN_PANE`.
    pub(crate) fn drag_divider(
        &mut self,
        split: SplitId,
        container_len: f32,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.divider_drag.as_ref().filter(|d| d.split == split) else {
            return;
        };
        let delta = match drag.direction {
            SplitDirection::Right => pointer.x - drag.start.x,
            SplitDirection::Down => pointer.y - drag.start.y,
        };
        let ratio = dragged_ratio(drag.start_ratio, container_len, f32::from(delta));
        self.tabs.set_split_ratio(split, ratio, cx);
    }

    /// The pane under a file drag and the drag's path count, if any.
    pub fn drop_target(&self) -> Option<(PaneId, usize)> {
        self.drop_target
    }

    /// The drop hint's text as last drawn, if shown.
    pub fn drop_hint_shown(&self) -> Option<&str> {
        self.drop_hint_shown.as_deref()
    }

    /// Sets the badge of pane `pane` of tab `ix` (`None` clears it) and
    /// redraws. Nothing for an unknown tab.
    pub fn set_pane_badge(
        &mut self,
        ix: usize,
        pane: PaneId,
        badge: Option<Badge>,
        cx: &mut Context<Self>,
    ) {
        if ix < self.tabs.len() {
            self.tabs.panes_mut(ix).set_pane_badge(pane, badge);
            cx.notify();
        }
    }

    /// The texts pane `pane`'s HUD strip showed in the last frame; `None`
    /// when it drew no strip.
    pub fn hud_shown(&self, pane: PaneId) -> Option<Vec<String>> {
        self.hud_shown.borrow().get(&pane).cloned()
    }

    /// Where the drop hint's pill was laid out in the last frame, if shown.
    pub fn drop_hint_bounds(&self) -> Option<Bounds<Pixels>> {
        self.drop_hint_shown.as_ref()?;
        self.drop_hint_box.get()
    }

    /// A file drag of `paths` moved: the pointer is (`inside`) or is not
    /// over pane `pane`. Re-renders only when the target changes.
    pub(crate) fn drag_files_over(
        &mut self,
        pane: PaneId,
        inside: bool,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if self.drop_paths.is_none() {
            self.drop_paths = Some(paths.to_vec());
        }
        // Under a dialog no pane is a target (the drop ends there unused).
        if self.dialog_open() {
            if self.drop_target.take().is_some() {
                cx.notify();
            }
            return;
        }
        let next = if inside {
            Some((pane, paths.len()))
        } else if self.drop_target.is_some_and(|(p, _)| p == pane) {
            None
        } else {
            return;
        };
        if next != self.drop_target {
            self.drop_target = next;
            cx.notify();
        }
    }

    /// The button went up during a file drag: the files are dropped on the
    /// pane under the pointer, or the focused pane when the pointer is
    /// under none (tab row, status bar). Under an open dialog (Settings,
    /// the welcome, the palette) the drop goes nowhere: those hold the
    /// keys, and the pane under them is hidden. Returns whether a file
    /// drag ended here.
    ///
    /// Not through gpui's `on_drop`: it hit-tests with hover, and gpui
    /// keeps a window in keyboard mode, where nothing is hovered, until a
    /// real mouse move; a file drag sends none, so after any key press the
    /// drop would be lost.
    pub(crate) fn finish_file_drop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(paths) = self.drop_paths.take() else {
            return false;
        };
        let pane = self.drop_target.take().map(|(pane, _)| pane);
        cx.notify();
        if self.dialog_open() || self.tabs.is_empty() || paths.is_empty() {
            return true;
        }
        // A tab switched mid-drag: the target is no longer in front, so
        // the drop goes to the focused pane, as render shows it.
        let front = self.tabs.panes(self.tabs.active());
        let pane = pane.filter(|pane| front.view(*pane).is_some());
        let pane = pane.unwrap_or_else(|| self.tabs.panes(self.tabs.active()).active());
        self.tabs.drop_paths(pane, &paths, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
        true
    }

    /// The next (`forward`) or previous pane of the tab in front
    /// ([`Tabs::focus_cycle`]): ⌘↓ and ⌘→, ⌘↑ and ⌘←.
    pub(super) fn focus_cycle(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs.focus_cycle(forward, window, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// Splits the focused pane of the tab in front (⌘D right, ⌘⇧D down).
    /// A shell that cannot start is logged, the bell rings, and nothing
    /// changes.
    pub fn split(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.tabs.split_active(direction, window, cx) {
            log::error!("could not split the pane: {error:#}");
            window.play_system_bell();
            return;
        }
        self.mascot_event(KimboEvent::PaneSplit, cx);
        self.after_focus_change(window, cx);
        self.autosave_now(cx);
    }

    /// A Claude branch or fork of pane `pane` (`crate::claude::lineage`):
    /// `command` runs in a split beside it (right or down, the focus
    /// staying where it was) or in a new tab in front, at the pane's
    /// folder. Under a dialog a tab does not open (it would take the keys
    /// the dialog holds). Gives whether it opened.
    pub fn open_lineage(
        &mut self,
        pane: PaneId,
        command: Vec<String>,
        target: SplitTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = self.tabs.tab_of_pane(pane) else {
            return false;
        };
        let cwd = self.tabs.panes(ix).cwd(pane, cx);
        let direction = match target {
            SplitTarget::Vertical => SplitDirection::Right,
            SplitTarget::Horizontal => SplitDirection::Down,
            SplitTarget::Tab => {
                if self.dialog_open() {
                    return false;
                }
                let look = look::current(cx).clone();
                if let Err(error) =
                    self.tabs
                        .new_tab_with_command(cwd, Some(command), &look, window, cx)
                {
                    log::error!("could not open the Claude tab: {error:#}");
                    return false;
                }
                self.after_focus_change(window, cx);
                self.autosave_now(cx);
                self.mascot_event(KimboEvent::TabCreated, cx);
                return true;
            }
        };
        if let Err(error) =
            self.tabs
                .split_leaf_with_command(pane, direction, cwd, Some(command), window, cx)
        {
            log::error!("could not open the Claude split: {error:#}");
            return false;
        }
        self.autosave_now(cx);
        true
    }
}
