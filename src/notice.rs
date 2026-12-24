//! Raising a toast, a short message over a window. A toast belongs to one
//! window; [`show`] picks the active one. Toasts go through the
//! [`ToastQueue`], so code running inside any window's update can raise
//! one, its own window included. [`crate::toast`] draws them.

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Global, SharedString, Window};

use crate::links::open::LinkAction;

/// How long a toast stays unless it says otherwise.
pub const DEFAULT_DURATION: Duration = Duration::from_millis(2500);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToastId(pub u64);

/// What a click on a toast runs, once the update of the view that shows it
/// is over: it may update that view.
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

/// What to say after a click that did not simply open its link.
pub fn link_toast(action: &LinkAction) -> Option<Toast> {
    match action {
        LinkAction::ShownInstead(_) => Some(
            Toast::info("Shown in Finder")
                .detail("This is a program. Open it from Finder if you want to run it."),
        ),
        LinkAction::Refused(_) => Some(Toast::info("Kimbo can't open this link")),
        LinkAction::OpenedUrl(_)
        | LinkAction::OpenedPath(_)
        | LinkAction::Revealed(_)
        | LinkAction::Document(_) => None,
    }
}
