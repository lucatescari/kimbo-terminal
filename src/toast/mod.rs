//! Toasts: short messages over the bottom (or top) of a window. A toast
//! belongs to one window; [`show`] picks the active one. Toasts go through
//! the [`ToastQueue`], so code running inside any window's update can raise
//! one, its own window included.

mod stack;

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Global, Task, Window};

use crate::look::{Icon, TokenKey};
use gpui::SharedString;

pub(crate) use stack::toast_layer;

/// How long a toast stays unless it says otherwise.
pub const DEFAULT_DURATION: Duration = Duration::from_millis(2500);
/// At most this many toasts at once; one more drops the oldest.
pub const MAX_TOASTS: usize = 4;
/// The slide and fade in (the kit's enter). A leaving toast is removed
/// once this has passed, a little after its quicker exit has finished.
pub(crate) const MOTION: Duration = crate::ui::tokens::DURATION_ENTER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
    /// Claude finished a turn.
    Finished,
    /// Claude waits for a permission.
    NeedsPermission,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToastId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPosition {
    Bottom,
    Top,
}

/// What a click on a toast runs.
pub type ToastAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Toast {
    pub kind: ToastKind,
    pub message: SharedString,
    pub detail: Option<SharedString>,
    /// `None`: stays until clicked.
    pub duration: Option<Duration>,
    pub on_click: Option<ToastAction>,
}

impl Toast {
    fn new(kind: ToastKind, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            message: message.into(),
            detail: None,
            duration: Some(DEFAULT_DURATION),
            on_click: None,
        }
    }

    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Success, message)
    }

    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Info, message)
    }

    /// Claude finished: a green check.
    pub fn finished(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Finished, message)
    }

    /// Claude needs a permission: a yellow shield.
    pub fn needs_permission(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::NeedsPermission, message)
    }

    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Error, message)
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Stays until clicked.
    pub fn sticky(mut self) -> Self {
        self.duration = None;
        self
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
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

/// A toast id no other toast in any window has.
pub(crate) fn next_id() -> ToastId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    ToastId(NEXT.fetch_add(1, Ordering::Relaxed))
}

/// The open windows that show toasts, and the toasts raised for them that
/// they have not taken yet. A window takes its own when the queue changes
/// (it observes this global), so raising a toast never updates a window
/// entity: it works from inside any window's update.
#[derive(Default)]
pub struct ToastQueue {
    windows: Vec<AnyWindowHandle>,
    pending: Vec<(AnyWindowHandle, ToastId, Toast)>,
}

impl Global for ToastQueue {}

impl ToastQueue {
    /// `window` shows toasts from now on, until [`Self::unregister`].
    pub fn register(cx: &mut App, window: AnyWindowHandle) {
        cx.default_global::<ToastQueue>().windows.push(window);
    }

    /// `window` closed: it is no target, and what waited for it goes.
    pub fn unregister(cx: &mut App, window: AnyWindowHandle) {
        if cx.has_global::<ToastQueue>() {
            let queue = cx.global_mut::<ToastQueue>();
            queue.windows.retain(|w| *w != window);
            queue.pending.retain(|(w, _, _)| *w != window);
        }
    }

    /// The toasts waiting for `window`, oldest first. The queue is changed
    /// only when there are some, so observers taking theirs end.
    pub fn take(cx: &mut App, window: AnyWindowHandle) -> Vec<(ToastId, Toast)> {
        let waiting = cx
            .try_global::<ToastQueue>()
            .is_some_and(|q| q.pending.iter().any(|(w, _, _)| *w == window));
        if !waiting {
            return Vec::new();
        }
        let queue = cx.global_mut::<ToastQueue>();
        let (mine, rest) = std::mem::take(&mut queue.pending)
            .into_iter()
            .partition(|(w, _, _)| *w == window);
        queue.pending = rest;
        mine.into_iter().map(|(_, id, toast)| (id, toast)).collect()
    }
}

/// Shows `toast` in the active Kimbo window, else the first one open. With
/// no window it is logged and dropped.
pub fn show(cx: &mut App, toast: Toast) -> Option<ToastId> {
    show_in(cx, None, toast)
}

/// Shows `toast` in `window` (the one an action came from) once the
/// current update ends. Without one, or when it has closed: as [`show`].
pub fn show_in(cx: &mut App, window: Option<AnyWindowHandle>, toast: Toast) -> Option<ToastId> {
    let windows = cx
        .try_global::<ToastQueue>()
        .map(|q| q.windows.clone())
        .unwrap_or_default();
    let target = window
        .filter(|w| windows.contains(w))
        .or_else(|| cx.active_window().filter(|w| windows.contains(w)))
        .or_else(|| windows.first().copied());
    let Some(window) = target else {
        log::info!("toast without a window: {}", toast.message);
        return None;
    };
    let id = next_id();
    cx.default_global::<ToastQueue>()
        .pending
        .push((window, id, toast));
    Some(id)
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
