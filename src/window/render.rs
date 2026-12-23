//! Drawing the window and wiring its actions.

use gpui::prelude::*;
use gpui::{
    canvas, div, DispatchPhase, Div, Entity, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollEvent, SharedString, Window,
};

use super::{window_title, WINDOW_TITLE};
use crate::chrome::status_bar::{home, status_bar_with, status_strings};
use crate::chrome::tab_rename::RenameHandlers;
use crate::chrome::tab_row;
use crate::chrome::tab_row::TabRowHandlers;
use crate::file_drop::drop_hint;
use crate::look;
use crate::mascot::{KimboEvent, Mascot};
use crate::panes::render::{pane_area, FocusRing, PaneOverlays};
use crate::settings;
use crate::toast::toast_layer;
use crate::KimboWindow;
/// What the tab row's controls do on the window.
const TAB_ROW_HANDLERS: TabRowHandlers<KimboWindow> = TabRowHandlers {
    hover: |this, ix, hovered, cx| {
        if this.tabs_mut().set_hovered(ix, hovered) {
            cx.notify();
        }
    },
    press: |this, ix, x| this.press_tab(ix, x),
    rename: |this, ix, window, cx| this.start_rename(ix, window, cx),
    menu: |this, ix, at, cx| this.open_tab_menu(ix, at, cx),
    // The click that brought the window to the front closes nothing: the
    // button may only have shown under it then.
    close: |this, ix, window, cx| {
        if !this.activating_press() {
            this.request_close_tab_at(ix, window, cx);
        }
    },
    scroll: |this, right, cx| this.scroll_tabs(right, cx),
    wheel: |this, cx| {
        this.tab_wheel();
        cx.notify();
    },
    edit: RenameHandlers {
        commit: |this, window, cx| this.commit_rename(window, cx),
        cancel: |this, window, cx| this.cancel_rename(window, cx),
    },
};

impl Render for KimboWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overlays = self.pane_overlays(cx);
        self.sync_title(window, cx);
        let info = self.pane_info();
        let width = window.viewport_size().width;
        self.status_shown = info
            .as_ref()
            .map(|info| status_strings(info, width, home().as_deref()));
        let look = look::current(cx);
        let root = cx.entity();
        let row = tab_row(
            &self.tabs.row(cx),
            &mut self.tab_strip,
            self.tab_rename.as_ref(),
            look,
            &root,
            TAB_ROW_HANDLERS,
            window,
            cx,
        );
        let tab_menu = crate::chrome::tab_rename::menu_overlay(
            self.tab_menu.as_ref(),
            look,
            &root,
            |id| self.tabs.index_of(id),
            |this, ix, window, cx| this.start_rename(ix, window, cx),
            |this, cx| {
                this.close_tab_menu(cx);
            },
        );
        let menu_view = self.live_terminal_menu(window, cx);
        let terminal_menu = crate::term_view::menu::overlay(
            self.terminal_menu.as_ref(),
            menu_view,
            look,
            &root,
            |this, cx| {
                this.close_terminal_menu(cx);
            },
            window,
            cx,
        );
        let ring = overlays.ring;
        let panes = pane_area(
            &self.tabs,
            look,
            self.focused,
            self.pane_info_override.as_ref(),
            self.divider_drag(cx).map(|d| d.split),
            overlays,
            self.dialog_open(),
            &root,
            cx,
        );
        let panes = self.beside_reader(panes, ring, look, &root, window);
        let status = status_bar_with(self.status_shown.as_ref(), look);
        let (mascot, bubble) = self.mascot_and_bubble(cx);
        self.greet_once(cx);
        let frame = div()
            .id("kimbo-window")
            .key_context("KimboWindow")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::key_before_panes))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.drop_paths = None;
                if this.drop_target.take().is_some() {
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col();
        self.with_actions(frame, cx)
            // Title bar, tab row, the panes of the tab in front (each its
            // head over its terminal), the status bar; the badge floats
            // over them.
            .child(file_drop_catcher(root.clone()))
            .child(activation_catcher(root.clone()))
            .child(tab_drag_catcher(root.clone()))
            .child(self.title_bar.clone())
            .child(row)
            .child(panes)
            .child(status)
            .children(mascot)
            .children(bubble)
            .children(tab_menu)
            .children(terminal_menu)
            // Last, over everything; a child of the root so the window's
            // actions stay reachable while its field has the focus.
            .children(self.palette().cloned())
            // Settings: above the palette slot (and the find bar),
            // below the toasts.
            .children(self.settings_view().cloned())
            // The welcome and What's new, when Settings is not open (else
            // the dialog draws them).
            .children(
                self.welcome()
                    .filter(|_| self.overlays.settings.is_none())
                    .cloned()
                    .map(cover),
            )
            .children(
                self.whats_new()
                    .filter(|_| self.overlays.settings.is_none())
                    .cloned()
                    .map(cover),
            )
            // A confirm dialog: over Settings and the welcome.
            .children(self.confirm().cloned().map(cover))
            // Last of all, and deferred above the other deferred layers:
            // over the palette, Settings, the welcome (also when Settings
            // draws it) and an open listbox.
            .children(toast_layer(
                &mut self.toasts,
                window,
                cx,
                Self::dismiss_toast,
            ))
    }
}

impl KimboWindow {
    /// What the panes draw besides themselves this frame: the focus ring,
    /// the drop target and the find bar.
    fn pane_overlays(&mut self, cx: &mut Context<Self>) -> PaneOverlays {
        // A released drag (gpui drops it on any mouse up) ends the
        // divider's live state.
        if !cx.has_active_drag() {
            self.divider_drag = None;
            self.drop_target = None;
            self.drop_paths = None;
        }
        // Only a pane of the tab in front shows the drop target.
        let drop = self.drop_target.filter(|(pane, _)| {
            !self.dialog_open()
                && !self.tabs.is_empty()
                && self.tabs.panes(self.tabs.active()).view(*pane).is_some()
        });
        self.drop_hint_shown = drop.map(|(_, n)| drop_hint(n));
        self.drop_hint_box.set(None);
        self.find_leaf_box.set(None);
        let ring = if self.tabs.is_empty() {
            FocusRing::default()
        } else {
            let always = settings::current(cx).prefs.pane_border_always;
            let ix = self.tabs.active();
            let animate = !crate::ui::motion::reduced(cx);
            let alone = self.tabs.panes(ix).len() == 1 && self.reader().is_none();
            self.focus_ring.observe(
                self.tabs.id(ix),
                self.tabs.stop(ix),
                always || !alone,
                animate,
            )
        };
        PaneOverlays {
            ring,
            drop,
            drop_hint_box: self.drop_hint_box.clone(),
            find_bar: self
                .find_bar
                .clone()
                .filter(|_| self.find_open)
                .map(|bar| bar.into_any_element()),
            find_leaf_box: self.find_leaf_box.clone(),
            hud_shown: self.hud_shown.clone(),
        }
    }

    /// Gives the title bar and the OS the name of the tab in front.
    fn sync_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The title shows the active tab's name. The bar is rendered after
        // this view in the same frame, so storing the name is enough.
        let name: SharedString = if self.tabs.is_empty() {
            SharedString::default()
        } else {
            self.tabs.label(self.tabs.active()).into()
        };
        // The OS title (Window menu, Mission Control, Dock) follows it.
        // `set_window_title` also renames the window's Window menu item.
        let os_title = if name.is_empty() {
            WINDOW_TITLE.to_string()
        } else {
            window_title(&name)
        };
        if os_title != self.os_title {
            window.set_window_title(&os_title);
            self.os_title = os_title;
        }
        self.title_bar.update(cx, |bar, _| bar.store_title(name));
    }

    /// The badge and the What's new bubble next to it, as far as they show.
    fn mascot_and_bubble(&self, cx: &mut Context<Self>) -> (Option<Entity<Mascot>>, Option<Div>) {
        // The badge hides while Settings is open. It
        // also sits over the find bar's next and close buttons, so it steps
        // aside while the bar is open in this window.
        let mascot_shown = !self.find_open
            && self.overlays.settings.is_none()
            && look::current(cx).mascot.enabled
            && !self.mascot.read(cx).hidden();
        // The What's new bubble speaks for the badge (or takes its place
        // when it is off); it hides with Settings, as the badge does.
        let quiet = self.whats_new_bubble.is_some();
        self.mascot.update(cx, |m, _| m.set_quiet(quiet));
        let bubble = self
            .whats_new_bubble()
            .filter(|_| self.overlays.settings.is_none())
            .map(|bubble| {
                bubble.update(cx, |b, _| b.set_mascot(mascot_shown));
                cover(bubble.clone())
            });
        let mascot = if mascot_shown {
            Some(self.mascot.clone())
        } else {
            self.mascot.update(cx, |m, _| m.not_drawn());
            None
        };
        (mascot, bubble)
    }

    /// Every window greets once, after its first frame.
    fn greet_once(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.asked_app_start, true)
            && crate::mascot::view::window_greets(cx)
        {
            let greeter = self.mascot.downgrade();
            cx.defer(move |cx| {
                greeter
                    .update(cx, |m, cx| m.event(KimboEvent::AppStart, cx))
                    .ok();
            });
        }
    }

    /// A key, before the focused pane sees it.
    fn key_before_panes(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // A key closes the What's new bubble, as read, once it has
        // been up a moment; the key still goes on to the terminal.
        if !event.keystroke.is_modifier_key() {
            self.key_closes_whats_new_bubble(cx);
        }
        // Any key closes the terminal menu; Escape only does that.
        if !event.keystroke.is_modifier_key()
            && self.close_terminal_menu(cx)
            && event.keystroke.key == "escape"
        {
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "escape"
            && (self.tab_strip.cancel()
                || self.close_tab_menu(cx)
                || self.mascot.update(cx, |m, cx| m.close_menu(cx)))
        {
            cx.stop_propagation();
            cx.notify();
        }
    }
}

/// `view` over the whole window.
fn cover(view: impl IntoElement) -> Div {
    div().absolute().top_0().left_0().size_full().child(view)
}

/// Notes, for every press, whether it is the click that brought the
/// window to the front ([`KimboWindow::activating_press`]), before
/// any element sees it: an empty element whose paint registers a
/// capture-phase mouse-down listener. Painted before the panes and the tab
/// row, so it runs first.
fn activation_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let first_mouse = event.first_mouse;
                root.update(cx, |root, _| root.note_press(first_mouse));
            });
        },
    )
    .absolute()
    .size_0()
}

/// Owns the pointer while a tab press is held ([`crate::chrome::tab_drag`]): the
/// motion, the presses and releases of every button and the wheel (unless
/// over the strip, which it scrolls) are caught in the capture phase,
/// before any terminal (or other element) sees them, wherever the pointer
/// is. A new primary press means the held one's release was lost: the
/// held press is forgotten and the new one goes on as usual.
fn tab_drag_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let moves = root.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !moves.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                let held = event.pressed_button == Some(MouseButton::Left);
                let x = f32::from(event.position.x);
                if moves.update(cx, |root, cx| root.tab_motion(x, held, cx)) {
                    cx.stop_propagation();
                }
            });
            let downs = root.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !downs.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if event.button == MouseButton::Left {
                    downs.update(cx, |root, cx| {
                        root.tab_strip.forget();
                        cx.notify();
                    });
                } else {
                    cx.stop_propagation();
                }
            });
            let ups = root.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || !ups.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if event.button == MouseButton::Left {
                    let y = f32::from(event.position.y);
                    ups.update(cx, |root, cx| root.tab_release(y, window, cx));
                }
                cx.stop_propagation();
            });
            let wheels = root.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture
                    || !wheels.update(cx, |root, cx| root.tab_press_live(cx))
                {
                    return;
                }
                if !wheels.read(cx).tab_strip.contains(event.position) {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Ends a file drag on the button's release, wherever it is, before any
/// other handler sees it ([`KimboWindow::finish_file_drop`]): an empty
/// element whose paint registers a capture-phase mouse-up listener.
fn file_drop_catcher(root: Entity<KimboWindow>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !cx.has_active_drag() {
                    return;
                }
                if root.update(cx, |root, cx| root.finish_file_drop(window, cx)) {
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}
