//! The window's toasts and the prompt-jump hint.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{AsyncApp, WeakEntity, Window};

use crate::settings_ui::SettingsPage;
use crate::toast::{self, Toast, ToastId, ToastInfo, ToastPosition};
use crate::KimboWindow;

/// Set once the prompt-jump hint was shown in this app run.
struct PromptHintShown;

impl gpui::Global for PromptHintShown {}

impl KimboWindow {
    /// A pane could not jump to a prompt: the first time in the app run
    /// shows the hint, later ones do nothing.
    pub(crate) fn on_prompt_jump_unavailable(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.has_global::<PromptHintShown>() {
            return;
        }
        cx.set_global(PromptHintShown);
        self.prompt_hint(window, cx);
    }

    /// The hint for a prompt jump without shell integration (a toast); a
    /// click opens Settings at the Kimbo page.
    fn prompt_hint(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let toast = Toast::info("Jump-to-prompt needs shell integration")
            .detail("Enable Kimbo shell integration in Settings to use prompt jumps.")
            .duration(Duration::from_secs(4))
            .on_click(move |window, cx| {
                // The click runs inside this window's own listener: open
                // Settings once that update ends.
                let this = this.clone();
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| {
                        this.open_settings(Some(SettingsPage::Kimbo), window, cx)
                    })
                    .ok();
                });
            });
        self.show_toast(toast, cx);
    }

    /// Shows `toast` in this window. A fifth live toast drops the oldest.
    pub fn show_toast(&mut self, toast: Toast, cx: &mut Context<Self>) -> ToastId {
        let id = toast::next_id();
        self.show_toast_as(id, toast, cx);
        id
    }

    /// Shows `toast` under `id`, from [`toast::next_id`].
    pub(super) fn show_toast_as(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        if self.whats_new_bubble.is_some()
            && self.toasts.position == ToastPosition::Bottom
            && crate::whats_new::placement::is_bottom(crate::look::current(cx).mascot.corner)
        {
            // It would show over the bubble: it waits for it to close.
            self.held_toasts.push((id, toast));
            return;
        }
        self.place_toast(id, toast, cx);
    }

    /// Shows `toast` under the id it was given.
    pub(super) fn place_toast(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        let duration = toast.duration;
        self.toasts.push_as(id, toast, |id| {
            duration.map(|duration| {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    this.update(cx, |this, cx| this.dismiss_toast(id, cx)).ok();
                })
            })
        });
        cx.notify();
    }

    /// Dismisses a toast: it plays its exit (none with reduce motion), then
    /// goes. An unknown or already leaving id does nothing; a held one is
    /// dropped before it shows.
    pub fn dismiss_toast(&mut self, id: ToastId, cx: &mut Context<Self>) {
        self.held_toasts.retain(|(held, _)| *held != id);
        let reduce = crate::ui::motion::reduced(cx);
        let Some(ix) = self
            .toasts
            .entries
            .iter()
            .position(|e| e.id == id && !e.leaving)
        else {
            return;
        };
        if reduce {
            self.toasts.entries.remove(ix);
        } else {
            let entry = &mut self.toasts.entries[ix];
            entry.leaving = true;
            entry.timer = Some(
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(toast::MOTION).await;
                    this.update(cx, |this, cx| {
                        this.toasts.entries.retain(|e| e.id != id);
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        cx.notify();
    }

    /// The toasts that are up (not leaving), oldest first.
    pub fn toasts(&self) -> Vec<ToastInfo> {
        self.toasts.info()
    }

    /// How long each of [`Self::toasts`] shows (`None`: until clicked).
    pub fn toast_durations(&self) -> Vec<Option<std::time::Duration>> {
        self.toasts
            .entries
            .iter()
            .map(|e| e.toast.duration)
            .collect()
    }

    pub fn toast_position(&self) -> ToastPosition {
        self.toasts.position
    }

    /// Where toasts sit; those showing move at once.
    pub fn set_toast_position(&mut self, position: ToastPosition, cx: &mut Context<Self>) {
        if self.toasts.position != position {
            self.toasts.position = position;
            cx.notify();
        }
    }
}
