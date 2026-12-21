//! Drawing the window and wiring its actions.

use gpui::prelude::*;
use gpui::{
    canvas, div, DispatchPhase, Entity, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ScrollEvent, SharedString, Window,
};

use super::opening::open_fresh_window_from;
use super::{window_title, WINDOW_TITLE};
use crate::chrome::status_bar::{home, status_bar_with, status_strings};
use crate::chrome::tab_rename::RenameHandlers;
use crate::chrome::tab_row;
use crate::chrome::tab_row::TabRowHandlers;
use crate::controls::{perform, WindowControl};
use crate::file_drop::drop_hint;
use crate::find_bar::CloseFind;
use crate::look::{self};
use crate::mascot::KimboEvent;
use crate::palette::model::PaletteMode;
use crate::panes::render::{pane_area, FocusRing, PaneOverlays};
use crate::panes::SplitDirection;
use crate::settings;
use crate::settings_ui::SettingsPage;
use crate::toast::toast_layer;
use crate::KimboWindow;
use crate::{
    ClearBuffer, ClosePane, CloseTab, CloseWindow, Find, FocusPaneDown, FocusPaneLeft,
    FocusPaneRight, FocusPaneUp, MinimizeWindow, NewTab, NewWindow, NextTab, OpenSettings,
    OpenSettingsAppearance, OpenSettingsFont, OpenSettingsKeybinds, PrevTab, Quit, ReopenClosedTab,
    SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7, SelectTab8,
    SelectTab9, SplitDown, SplitRight, ToggleCommandPalette, ToggleFullscreen, ToggleProjects,
    ZoomWindow,
};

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
        let ring_always = settings::current(cx).prefs.pane_border_always;
        let ring = if self.tabs.is_empty() {
            FocusRing::default()
        } else {
            let ix = self.tabs.active();
            let panes = self.tabs.panes(ix);
            let animate = !crate::ui::motion::reduced(cx);
            let outlined = panes.len() > 1 || ring_always;
            self.focus_ring
                .observe(self.tabs.id(ix), panes.active(), outlined, animate)
        };
        let overlays = PaneOverlays {
            ring,
            ring_always,
            drop,
            drop_hint_box: self.drop_hint_box.clone(),
            find_bar: self
                .find_bar
                .clone()
                .filter(|_| self.find_open)
                .map(|bar| bar.into_any_element()),
            find_leaf_box: self.find_leaf_box.clone(),
            hud_shown: self.hud_shown.clone(),
        };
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
        let info = self.pane_info();
        let width = window.viewport_size().width;
        self.status_shown = info
            .as_ref()
            .map(|info| status_strings(info, width, home().as_deref()));
        let look = look::current(cx);
        let root = cx.entity();
        let row = tab_row(
            &self.tabs,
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
        let terminal_menu = crate::chrome::terminal_menu::overlay(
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
        let status = status_bar_with(self.status_shown.as_ref(), look);
        // The badge hides while Settings is open It
        // also sits over the find bar's next and close buttons, so it steps
        // aside while the bar is open in this window.
        let mascot_shown = !self.find_open
            && self.overlays.settings.is_none()
            && look.mascot.enabled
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
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(bubble.clone())
            });
        let mascot = if mascot_shown {
            Some(self.mascot.clone())
        } else {
            self.mascot.update(cx, |m, _| m.not_drawn());
            None
        };
        // Every window greets once, after its first frame.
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
        div()
            .id("kimbo-window")
            .key_context("KimboWindow")
            .track_focus(&self.focus_handle)
            // Escape ends a tab drag before the terminal sees the key.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                // A key closes the What's new bubble, as read, once it has
                // been up a moment; the key still goes on to the terminal.
                if !event.keystroke.is_modifier_key() {
                    this.key_closes_whats_new_bubble(cx);
                }
                // Any key closes the terminal menu; Escape only does that.
                if !event.keystroke.is_modifier_key()
                    && this.close_terminal_menu(cx)
                    && event.keystroke.key == "escape"
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && (this.tab_strip.cancel()
                        || this.close_tab_menu(cx)
                        || this.mascot.update(cx, |m, cx| m.close_menu(cx)))
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            // While a close or quit question shows, the window's own
            // shortcuts wait: nothing changes behind the dialog. Its own
            // keys (Tab, Enter, Space, Escape) are its actions, not these.
            .when(self.overlays.confirm.is_some(), |root| {
                macro_rules! hold {
                    ($root:expr, $($action:ty),* $(,)?) => {{
                        let root = $root;
                        $(let root = root.capture_action(
                            cx.listener(|_, _: &$action, _, cx| cx.stop_propagation()),
                        );)*
                        root
                    }};
                }
                hold!(
                    root,
                    NewTab,
                    ReopenClosedTab,
                    ClearBuffer,
                    Find,
                    CloseFind,
                    ToggleCommandPalette,
                    ToggleProjects,
                    OpenSettings,
                    OpenSettingsAppearance,
                    OpenSettingsFont,
                    OpenSettingsKeybinds,
                    SplitRight,
                    SplitDown,
                    FocusPaneUp,
                    FocusPaneLeft,
                    FocusPaneDown,
                    FocusPaneRight,
                    NextTab,
                    PrevTab,
                    SelectTab1,
                    SelectTab2,
                    SelectTab3,
                    SelectTab4,
                    SelectTab5,
                    SelectTab6,
                    SelectTab7,
                    SelectTab8,
                    SelectTab9,
                )
            })
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.drop_paths = None;
                if this.drop_target.take().is_some() {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.request_close_window(window, cx)
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, cx| {
                perform(WindowControl::Minimize, window, cx)
            }))
            .on_action(
                cx.listener(|_, _: &ZoomWindow, window, cx| {
                    perform(WindowControl::Zoom, window, cx)
                }),
            )
            .on_action(cx.listener(|_, _: &ToggleFullscreen, window, cx| {
                perform(WindowControl::ToggleFullscreen, window, cx)
            }))
            // Asks first when a pane runs a program; then saves (a folder
            // changed in the last 2 s is not lost) and quits. The action
            // stops here: the app-level handler is for no window in front.
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_quit(window, cx)))
            // ⌘N with this window in front: the new one cascades from it.
            .on_action(cx.listener(|_, _: &NewWindow, window, cx| {
                let display = window.display(cx).map(|d| (d.id(), d.visible_bounds()));
                open_fresh_window_from(window.bounds(), display, cx).detach_and_log_err(cx);
            }))
            .on_action(cx.listener(|this, _: &ClearBuffer, _, cx| {
                if let Some(view) = this.tabs.active_view() {
                    view.update(cx, |view, cx| view.clear_buffer(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            // Only while this window has a closed tab or a close still
            // being captured: File > Reopen Closed Tab shows disabled
            // otherwise (gpui validates menu items with
            // `is_action_available`).
            .when(
                !self.closed.is_empty() || self.closed.pending() > 0,
                |root| {
                    root.on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
                        this.reopen_closed_tab(window, cx)
                    }))
                },
            )
            .on_action(cx.listener(|this, _: &Find, window, cx| this.toggle_find(window, cx)))
            // Only while the bar is open: otherwise Escape in the terminal
            // finds no handler and reaches the program.
            .when(self.find_open, |root| {
                root.on_action(
                    cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)),
                )
            })
            // ⌘K: closed, open on Commands; open in any mode, close.
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                if this.palette().is_some() {
                    this.close_palette(window, cx);
                } else {
                    this.open_palette(PaletteMode::Commands, window, cx);
                }
            }))
            // ⌘O: closed, open on Projects; open on Projects, close; open in
            // another mode, switch to Projects.
            .on_action(cx.listener(|this, _: &ToggleProjects, window, cx| {
                let mode = this.palette().map(|p| p.read(cx).mode());
                if mode == Some(PaletteMode::Projects) {
                    this.close_palette(window, cx);
                } else {
                    this.open_palette(PaletteMode::Projects, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)),
            )
            // Palette rows: open at the page, or switch an open dialog to it.
            .on_action(cx.listener(|this, _: &OpenSettingsAppearance, window, cx| {
                this.open_settings(Some(SettingsPage::Appearance), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsFont, window, cx| {
                this.open_settings(Some(SettingsPage::Font), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsKeybinds, window, cx| {
                this.open_settings(Some(SettingsPage::Keybinds), window, cx)
            }))
            // A held ⌘W or ⌘⇧W closes once: each repeat of the key would
            // close the next pane or tab, then the window.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if !crate::platform::key_is_held() {
                    this.request_close_pane(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if !crate::platform::key_is_held() {
                    this.close_active_tab(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(SplitDirection::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(SplitDirection::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, w, cx| this.focus_cycle(false, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, w, cx| this.focus_cycle(false, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneDown, w, cx| this.focus_cycle(true, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneRight, w, cx| this.focus_cycle(true, w, cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.activate_next(window, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| this.activate_prev(window, cx)))
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.activate_tab(0, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.activate_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.activate_tab(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.activate_tab(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.activate_tab(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.activate_tab(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.activate_tab(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.activate_tab(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.activate_tab(8, w, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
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
            // The welcome, when Settings is not open (else the dialog
            // draws it).
            .children(
                self.welcome()
                    .cloned()
                    .filter(|_| self.overlays.settings.is_none())
                    .map(|welcome| div().absolute().top_0().left_0().size_full().child(welcome)),
            )
            .children(
                self.whats_new()
                    .cloned()
                    .filter(|_| self.overlays.settings.is_none())
                    .map(|view| div().absolute().top_0().left_0().size_full().child(view)),
            )
            // A confirm dialog: over Settings and the welcome.
            .children(
                self.confirm()
                    .cloned()
                    .map(|confirm| div().absolute().top_0().left_0().size_full().child(confirm)),
            )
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

/// Owns the pointer while a tab press is held ([`crate::tab_drag`]): the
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
