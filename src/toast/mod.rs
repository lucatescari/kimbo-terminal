//! Toasts as a window shows them: its stack, their icons and their motion.
//! [`crate::notice`] raises them.

mod stack;

use std::time::Duration;

use gpui::Task;

use crate::look::{Icon, TokenKey};

pub(crate) use crate::notice::next_id;
pub use crate::notice::{
    show, show_in, Toast, ToastAction, ToastId, ToastKind, ToastQueue, DEFAULT_DURATION,
};
pub(crate) use stack::toast_layer;

/// At most this many toasts at once; one more drops the oldest.
pub const MAX_TOASTS: usize = 4;
/// The slide and fade in (the kit's enter). A leaving toast is removed
/// once this has passed, a little after its quicker exit has finished.
pub(crate) const MOTION: Duration = crate::ui::tokens::DURATION_ENTER;

impl ToastKind {
    /// The one icon a toast of this kind shows, and the theme token it is
    /// drawn in: its meaning, in colour.
    pub fn icon(self) -> (Icon, TokenKey) {
        match self {
            ToastKind::Success => (Icon::CircleCheck, TokenKey::Accent),
            ToastKind::Info => (Icon::Info, TokenKey::Fg2),
            ToastKind::Error => (Icon::CircleAlert, TokenKey::Red),
            ToastKind::Finished => (Icon::CircleCheck, TokenKey::Green),
            ToastKind::NeedsPermission => (Icon::ShieldAlert, TokenKey::Yellow),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPosition {
    Bottom,
    Top,
}

/// A toast as a test or the accessibility tree sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastInfo {
    pub id: ToastId,
    pub kind: ToastKind,
    pub message: String,
    pub detail: Option<String>,
}

pub(crate) struct Entry {
    pub(crate) id: ToastId,
    pub(crate) toast: Toast,
    /// Dismissed, playing its exit.
    pub(crate) leaving: bool,
    /// The time-out, then (once leaving) the removal.
    pub(crate) timer: Option<Task<()>>,
    /// Its slide and fade, in and out.
    pub(crate) motion: crate::ui::motion::MotionState,
}

/// A window's toasts, oldest first.
pub(crate) struct ToastState {
    pub(crate) entries: Vec<Entry>,
    pub(crate) position: ToastPosition,
}

impl ToastState {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            position: ToastPosition::Bottom,
        }
    }

    pub(crate) fn info(&self) -> Vec<ToastInfo> {
        self.entries
            .iter()
            .filter(|e| !e.leaving)
            .map(|e| ToastInfo {
                id: e.id,
                kind: e.toast.kind,
                message: e.toast.message.to_string(),
                detail: e.toast.detail.as_ref().map(|d| d.to_string()),
            })
            .collect()
    }

    /// Adds `toast` under `id`, from [`next_id`].
    pub(crate) fn push_as(
        &mut self,
        id: ToastId,
        toast: Toast,
        timer: impl FnOnce(ToastId) -> Option<Task<()>>,
    ) {
        let timer = timer(id);
        self.entries.push(Entry {
            id,
            toast,
            leaving: false,
            timer,
            motion: Default::default(),
        });
        while self.entries.len() > MAX_TOASTS {
            self.entries.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_its_own_icon_and_token() {
        assert_eq!(
            ToastKind::Success.icon(),
            (Icon::CircleCheck, TokenKey::Accent)
        );
        assert_eq!(ToastKind::Info.icon(), (Icon::Info, TokenKey::Fg2));
        assert_eq!(ToastKind::Error.icon(), (Icon::CircleAlert, TokenKey::Red));
        assert_eq!(
            ToastKind::Finished.icon(),
            (Icon::CircleCheck, TokenKey::Green)
        );
        assert_eq!(
            ToastKind::NeedsPermission.icon(),
            (Icon::ShieldAlert, TokenKey::Yellow)
        );
        assert_eq!(Toast::finished("x").kind, ToastKind::Finished);
        assert_eq!(
            Toast::needs_permission("x").kind,
            ToastKind::NeedsPermission
        );
    }
}
