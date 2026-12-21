//! What shows over the panes: the palette, Settings, the find bar and the
//! dialogs, and where the focus goes when they close.

use gpui::prelude::*;
use gpui::{Bounds, Entity, Focusable, Pixels, Window};

use super::WhatsNewPending;
use crate::confirm::{ConfirmCopy, ConfirmDialog, ConfirmEvent, ConfirmSpec};
use crate::find_bar::{FindBar, FindBarEvent};
use crate::mascot::KimboEvent;
use crate::palette::model::PaletteMode;
use crate::palette::{CommandPalette, PaletteEvent};
use crate::settings::{self};
use crate::settings_ui::{SettingsEvent, SettingsPage, SettingsView};
use crate::welcome::{WelcomeEvent, WelcomeView};
use crate::whats_new::bubble::{BubbleEvent, WhatsNewBubble};
use crate::whats_new::notes::Entry;
use crate::whats_new::view::{ImageLoader, WhatsNewEvent, WhatsNewView};
use crate::KimboWindow;

impl KimboWindow {
    /// Settings, the welcome popup or the command palette is open: it
    /// holds the keys, and no drop or pointer goes to a pane under it.
    pub(crate) fn dialog_open(&self) -> bool {
        self.settings.is_some()
            || self.welcome.is_some()
            || self.whats_new.is_some()
            || self.palette.is_some()
            || self.confirm.is_some()
    }

    /// The window became key with a dialog open but the keys elsewhere (a
    /// click while the window was not key focused a pane, and the dialog
    /// did not close then): the dialog takes the keys back, so they never
    /// sit in a shell hidden under it.
    pub(super) fn refocus_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = &self.confirm {
            if !confirm.focus_handle(cx).contains_focused(window, cx) {
                confirm.update(cx, |c, cx| c.take_keys(window, cx));
            }
        } else if let Some(palette) = &self.palette {
            let focus = palette.focus_handle(cx);
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        } else if let Some(whats_new) = &self.whats_new {
            if !whats_new.focus_handle(cx).contains_focused(window, cx) {
                whats_new.update(cx, |w, cx| w.take_keys(window, cx));
            }
        } else if let Some(welcome) = &self.welcome {
            if !welcome.focus_handle(cx).contains_focused(window, cx) {
                welcome.update(cx, |w, cx| w.take_keys(window, cx));
            }
        } else if let Some(dialog) = &self.settings {
            let focus = dialog.focus_handle(cx);
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
        }
    }

    pub fn palette(&self) -> Option<&Entity<CommandPalette>> {
        self.palette.as_ref()
    }

    /// Opens the command palette in `mode` (an open one switches to it).
    /// Commands run in the focused pane of the tab in front, or on the
    /// window when it has no terminal.
    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.palette {
            palette.update(cx, |p, cx| p.set_mode(mode, window, cx));
            return;
        }
        // Settings (and a welcome) close first, so their focus leaving
        // does not close the palette in turn.
        self.close_settings(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.mascot_event(KimboEvent::PaletteOpened, cx);
        let target = self
            .tabs
            .active_view()
            .map(|view| view.read(cx).focus_handle().clone())
            .unwrap_or_else(|| self.focus_handle.clone());
        let tabs = (0..self.tabs.len())
            .map(|ix| (self.tabs.id(ix), self.tabs.label(ix)))
            .collect();
        let palette = cx.new(|cx| CommandPalette::new(mode, Some(target), tabs, window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, event, window, cx| match event {
            PaletteEvent::Dismiss => this.close_palette(window, cx),
            PaletteEvent::Run(action) => {
                // Close first, so the action runs on the pane with the
                // focus back on it. gpui defers the dispatch until after
                // this handler, so it never re-enters this view.
                let action = action.boxed_clone();
                this.close_palette(window, cx);
                window.dispatch_action(action, cx);
            }
            PaletteEvent::OpenProject(path) => {
                let path = path.clone();
                this.close_palette(window, cx);
                let before = this.tabs.len();
                this.new_tab_in(Some(path.clone()), window, cx);
                if this.tabs.len() > before {
                    this.mascot_event(KimboEvent::ProjectOpened, cx);
                }
                settings::update(cx, |s| s.prefs.last_workspace = Some(path));
            }
            PaletteEvent::ApplyTheme(slug) => {
                let slug = slug.clone();
                this.close_palette(window, cx);
                settings::update(cx, |s| s.config.theme.name = slug);
            }
            PaletteEvent::ActivateTab(id) => {
                // By identity: a tab may have closed since the palette
                // opened, moving the ones after it. A closed tab's row only
                // closes the palette.
                let ix = this.tabs.index_of(*id);
                this.close_palette(window, cx);
                if let Some(ix) = ix {
                    this.activate_tab(ix, window, cx);
                }
            }
        });
        self.palette = Some(palette);
        self.palette_events = Some(events);
        cx.notify();
    }

    /// Closes the command palette and gives the keys back to the focused
    /// pane of the tab in front (its cursor is solid again), or to the
    /// window when it has no terminal.
    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_none() {
            return;
        }
        self.palette_events = None;
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// The Settings dialog, while it is open.
    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings.as_ref()
    }

    /// Opens Settings at `page` (`None`: the page shown last in this
    /// window), or switches an open dialog to `page`. The palette closes
    /// first; the dialog takes the keys.
    pub fn open_settings(
        &mut self,
        page: Option<SettingsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = page.unwrap_or(self.settings_page);
        self.settings_page = page;
        if let Some(view) = &self.settings {
            view.update(cx, |v, cx| v.set_page(page, window, cx));
            return;
        }
        self.close_palette(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.settings_from_find = self.find_open
            && self.find_bar.as_ref().is_some_and(|bar| {
                gpui::Focusable::focus_handle(bar.read(cx), cx).contains_focused(window, cx)
            });
        self.mascot_event(KimboEvent::SettingsOpened, cx);
        let view = cx.new(|cx| SettingsView::new(page, window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            SettingsEvent::Dismiss => this.close_settings(window, cx),
            SettingsEvent::ShowWelcome => this.show_welcome(window, cx),
        });
        self.settings = Some(view);
        self.settings_events = Some(events);
        cx.notify();
    }

    /// Closes Settings and gives the keys back to the find field when it
    /// had them before Settings opened (and the bar is still open), else
    /// to the focused pane of the tab in front, or to the window when it
    /// has no terminal.
    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_none() {
            return;
        }
        // A welcome or What's new over the dialog goes with it.
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        let Some(view) = self.settings.take() else {
            return;
        };
        view.update(cx, |v, cx| v.leave(cx));
        self.settings_page = view.read(cx).page();
        self.settings_events = None;
        let from_find = std::mem::take(&mut self.settings_from_find);
        let find = self
            .find_bar
            .as_ref()
            .filter(|_| from_find && self.find_open)
            .map(|bar| gpui::Focusable::focus_handle(bar.read(cx), cx));
        if let Some(focus) = find {
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// ⌘,: closed, open at the page shown last; open, close.
    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            self.close_settings(window, cx);
        } else {
            self.open_settings(None, window, cx);
        }
    }

    /// The find bar, if it was ever opened (it is kept while closed).
    pub fn find_bar(&self) -> Option<&Entity<FindBar>> {
        self.find_bar.as_ref()
    }

    pub fn find_open(&self) -> bool {
        self.find_open
    }

    /// Where the find bar's leaf was laid out in the last frame, while the
    /// bar is open (test seam: the headless renderer has no debug bounds).
    pub fn find_leaf_bounds(&self) -> Option<Bounds<Pixels>> {
        self.find_open.then(|| self.find_leaf_box.get()).flatten()
    }

    /// ⌘F: opens the find bar on the focused pane of the tab in front,
    /// with the keys in its field and its text selected (a kept query
    /// searches again at once), or closes it. From an open Settings it
    /// closes Settings and puts the keys in the field (one overlay holds
    /// the keys at a time, as the palette does).
    pub fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            self.close_settings(window, cx);
            if self.find_open {
                if let Some(bar) = self.find_bar.clone() {
                    bar.update(cx, |bar, cx| {
                        bar.field()
                            .update(cx, |field, cx| field.select_all_text(cx));
                    });
                    let focus = gpui::Focusable::focus_handle(bar.read(cx), cx);
                    window.focus(&focus, cx);
                    cx.notify();
                }
                return;
            }
        }
        if self.find_open {
            self.close_find(window, cx);
            return;
        }
        let Some(view) = self.tabs.active_view().cloned() else {
            return;
        };
        let bar = match &self.find_bar {
            Some(bar) => bar.clone(),
            None => {
                let bar = cx.new(|cx| FindBar::new(window, cx));
                self._find_events =
                    Some(
                        cx.subscribe_in(&bar, window, |this, _, event, window, cx| match event {
                            FindBarEvent::Close => this.close_find(window, cx),
                        }),
                    );
                self.find_bar = Some(bar.clone());
                bar
            }
        };
        self.find_open = true;
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(view.downgrade()), window, cx);
            bar.field()
                .update(cx, |field, cx| field.select_all_text(cx));
        });
        let focus = gpui::Focusable::focus_handle(bar.read(cx), cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Closes the find bar: its target's highlights go, and the focused
    /// pane of the tab in front gets the keys.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        if let Some(bar) = &self.find_bar {
            bar.update(cx, |bar, cx| bar.set_target(None, window, cx));
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    pub fn confirm(&self) -> Option<&Entity<ConfirmDialog>> {
        self.confirm.as_ref()
    }

    /// Asks `spec` in a confirm dialog over the window, which takes the
    /// keys. `answer` runs once, after the dialog closed, with whether the
    /// user confirmed. Returns false (and drops `answer`) when another
    /// dialog is up.
    pub(crate) fn ask(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(bool, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ask_with(
            spec,
            move |event, this, window, cx| {
                let ConfirmEvent::Decided { confirmed, .. } = event;
                answer(confirmed, this, window, cx)
            },
            window,
            cx,
        )
    }

    /// Asks a close or quit question (`copy`, Cancel the default, with
    /// `Don't ask again`) over the window. `answer` runs once, after the
    /// dialog closed, with the decision. Returns false (and drops
    /// `answer`) when another dialog is up.
    pub fn confirm_close(
        &mut self,
        copy: ConfirmCopy,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Over Settings, the welcome or the palette too: a quit must not
        // be lost because Settings is open. Only another question blocks.
        if self.confirm.is_some() {
            return false;
        }
        // They close first (as `open_palette` closes Settings): their
        // focus leaving would close them under the question and give the
        // keys to the terminal, and the question would then answer Cancel
        // as its own focus left.
        self.close_settings(window, cx);
        self.close_welcome(window, cx);
        self.close_whats_new(window, cx);
        self.close_palette(window, cx);
        self.show_confirm(ConfirmSpec::close(copy), answer, window, cx);
        true
    }

    /// [`Self::ask`], `answer` getting the whole decision.
    fn ask_with(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog_open() {
            return false;
        }
        self.show_confirm(spec, answer, window, cx);
        true
    }

    /// Puts up the confirm dialog for `spec`.
    fn show_confirm(
        &mut self,
        spec: ConfirmSpec,
        answer: impl FnOnce(ConfirmEvent, &mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The mascot menu and the tab menu would paint over the dialog's
        // scrim.
        self.mascot.update(cx, |m, cx| {
            m.close_menu(cx);
        });
        self.close_tab_menu(cx);
        self.close_terminal_menu(cx);
        let view = cx.new(|cx| ConfirmDialog::new(spec, window, cx));
        let mut answer = Some(answer);
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            let event = *event;
            this.close_confirm(window, cx);
            if let Some(answer) = answer.take() {
                answer(event, this, window, cx);
            }
        });
        self.confirm = Some(view);
        self._confirm_events = Some(events);
        cx.notify();
    }

    /// Closes the confirm dialog; the keys go back to the focused pane of
    /// the tab in front (or the window).
    fn close_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.take().is_none() {
            return;
        }
        self._confirm_events = None;
        // A dialog still up under the question (one that opened while it
        // showed) takes the keys back.
        if self.dialog_open() {
            self.refocus_dialog(window, cx);
            cx.notify();
            return;
        }
        match self.tabs.active_view() {
            Some(view) => {
                let focus = view.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// The What's new dialog, while it is up.
    pub fn whats_new(&self) -> Option<&Entity<WhatsNewView>> {
        self.whats_new.as_ref()
    }

    /// Shows What's new with `entries`, newest first (one already up
    /// stays). While the welcome is up it waits for it to close. Over an
    /// open Settings it sits inside the dialog's focus tree.
    pub fn show_whats_new(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_whats_new_then(entries, images, None, window, cx);
    }

    /// As [`Self::show_whats_new`], `on_close` called when the user
    /// dismisses it (not when another dialog or a quit closes it).
    pub fn show_whats_new_then(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        on_close: Option<crate::whats_new::OnClose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.whats_new.is_some() || entries.is_empty() {
            return;
        }
        if self.welcome.is_some() {
            self.whats_new_pending = Some(WhatsNewPending {
                entries,
                images,
                on_close,
                bubble: false,
            });
            return;
        }
        let missed = on_close.is_some();
        let view = cx.new(|cx| WhatsNewView::new(entries, images, missed, window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            WhatsNewEvent::Dismiss => {
                if let Some(on_close) = this.whats_new_on_close.take() {
                    on_close(cx);
                }
                this.close_whats_new(window, cx);
            }
            // Not read: closed without its `on_close`.
            WhatsNewEvent::FocusLost => this.close_whats_new(window, cx),
        });
        self.whats_new_on_close = on_close;
        if let Some(dialog) = &self.settings {
            let overlay = view.clone().into();
            dialog.update(cx, |d, cx| d.set_overlay(Some(overlay), cx));
        }
        self.whats_new = Some(view);
        self.whats_new_events = Some(events);
        cx.notify();
    }

    /// Closes What's new. When it had the keys they go back to Settings if
    /// that is open, else to the focused pane of the tab in front.
    pub fn close_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.whats_new.take() else {
            return;
        };
        self.whats_new_events = None;
        self.whats_new_on_close = None;
        let had_keys = view.read(cx).focus_handle(cx).contains_focused(window, cx);
        match &self.settings {
            Some(dialog) => {
                dialog.update(cx, |d, cx| d.set_overlay(None, cx));
                if had_keys {
                    let focus = dialog.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            None if had_keys => match self.tabs.active_view() {
                Some(view) => {
                    let focus = view.read(cx).focus_handle().clone();
                    window.focus(&focus, cx);
                }
                None => window.focus(&self.focus_handle, cx),
            },
            None => {}
        }
        cx.notify();
    }

    /// The What's new bubble, while it is up.
    pub fn whats_new_bubble(&self) -> Option<&Entity<WhatsNewBubble>> {
        self.whats_new_bubble.as_ref().map(|(b, _, _)| b)
    }

    /// Shows the What's new bubble next to the badge for `entries`,
    /// newest first (nothing when it or the dialog is up already). While
    /// the welcome is up it waits for it to close. `on_close` is called
    /// when the user dismisses it, or the dialog Read all notes opens.
    pub fn show_whats_new_bubble(
        &mut self,
        entries: Vec<Entry>,
        images: ImageLoader,
        on_close: Option<crate::whats_new::OnClose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.whats_new_bubble.is_some() || self.whats_new.is_some() || entries.is_empty() {
            return;
        }
        if self.welcome.is_some() {
            self.whats_new_pending = Some(WhatsNewPending {
                entries,
                images,
                on_close,
                bubble: true,
            });
            return;
        }
        let bubble = cx.new(|_| WhatsNewBubble::new(&entries));
        let events = cx.subscribe_in(&bubble, window, |this, _, event, window, cx| match event {
            BubbleEvent::Dismiss => this.dismiss_whats_new_bubble(cx),
            // The dialog takes over, and the record waits for it.
            BubbleEvent::ReadAll => {
                let Some((_, entries, images)) = this.close_whats_new_bubble(cx) else {
                    return;
                };
                let on_close = this.whats_new_on_close.take();
                this.show_whats_new_then(entries, images, on_close, window, cx);
            }
        });
        self.whats_new_on_close = on_close;
        self.whats_new_bubble = Some((bubble, entries, images));
        self.whats_new_bubble_events = Some(events);
        cx.notify();
    }

    /// The user closed the bubble (its OK button, a key): read.
    pub fn dismiss_whats_new_bubble(&mut self, cx: &mut Context<Self>) {
        if self.close_whats_new_bubble(cx).is_some() {
            if let Some(on_close) = self.whats_new_on_close.take() {
                on_close(cx);
            }
        }
    }

    /// A key was pressed: the bubble closes, as read, once it has been up
    /// for [`crate::whats_new::bubble::KEY_GRACE`].
    pub(super) fn key_closes_whats_new_bubble(&mut self, cx: &mut Context<Self>) {
        let ready = self
            .whats_new_bubble()
            .is_some_and(|b| b.read(cx).keys_close());
        if ready {
            self.dismiss_whats_new_bubble(cx);
        }
    }

    /// Takes the bubble down, giving back its entries and images. The
    /// toasts it held show now.
    fn close_whats_new_bubble(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<WhatsNewBubble>, Vec<Entry>, ImageLoader)> {
        let up = self.whats_new_bubble.take()?;
        self.whats_new_bubble_events = None;
        for (id, toast) in std::mem::take(&mut self.held_toasts) {
            self.place_toast(id, toast, cx);
        }
        cx.notify();
        Some(up)
    }

    /// The welcome popup, while it is up.
    pub fn welcome(&self) -> Option<&Entity<WelcomeView>> {
        self.welcome.as_ref()
    }

    /// Shows the welcome popup (one already up stays). Over an open
    /// Settings it sits inside the dialog's focus tree, so Settings stays
    /// open under it.
    pub fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.is_some() {
            return;
        }
        let view = cx.new(|cx| WelcomeView::new(window, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            WelcomeEvent::Dismiss { never_again } => {
                if *never_again {
                    settings::update(cx, |s| s.config.welcome.show_on_startup = false);
                }
                this.close_welcome(window, cx);
                // What's new that waited for the welcome shows now.
                if let Some(p) = this.whats_new_pending.take() {
                    if p.bubble {
                        this.show_whats_new_bubble(p.entries, p.images, p.on_close, window, cx);
                    } else {
                        this.show_whats_new_then(p.entries, p.images, p.on_close, window, cx);
                    }
                }
            }
        });
        if let Some(dialog) = &self.settings {
            let overlay = view.clone().into();
            dialog.update(cx, |d, cx| d.set_overlay(Some(overlay), cx));
        }
        self.welcome = Some(view);
        self.welcome_events = Some(events);
        cx.notify();
    }

    /// Closes the welcome popup when it is the only dialog up (the launch
    /// welcome): a folder or link that arrives then opens instead of
    /// being dropped under it. Under Settings, the palette or a question
    /// nothing changes.
    pub(crate) fn close_lone_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome.is_some()
            && self.settings.is_none()
            && self.palette.is_none()
            && self.confirm.is_none()
        {
            self.close_welcome(window, cx);
        }
    }

    /// Closes the welcome popup. When it had the keys they go back to
    /// Settings if that is open, else to the focused pane of the tab in
    /// front (or the window). When the focus already left it, it stays
    /// where it went.
    pub fn close_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.welcome.take() else {
            return;
        };
        self.welcome_events = None;
        let had_keys = view.read(cx).focus_handle(cx).contains_focused(window, cx);
        match &self.settings {
            Some(dialog) => {
                dialog.update(cx, |d, cx| d.set_overlay(None, cx));
                if had_keys {
                    let focus = dialog.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            None if had_keys => match self.tabs.active_view() {
                Some(view) => {
                    let focus = view.read(cx).focus_handle().clone();
                    window.focus(&focus, cx);
                }
                None => window.focus(&self.focus_handle, cx),
            },
            None => {}
        }
        cx.notify();
    }
}
