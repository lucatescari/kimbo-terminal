//! Toasts: short messages over the bottom (or top) of a window. A toast
//! belongs to one window; [`show`] picks the active one.

mod stack;

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Task, Window};

use crate::window::KimboWindow;
use gpui::SharedString;

pub(crate) use stack::toast_layer;

/// How long a toast stays unless it says otherwise (today's 2500 ms).
pub const DEFAULT_DURATION: Duration = Duration::from_millis(2500);
/// At most this many toasts at once; one more drops the oldest.
pub const MAX_TOASTS: usize = 4;
/// The slide and fade in (the kit's enter), and out (its exit): a
/// leaving toast is removed once this has passed.
pub(crate) const MOTION: Duration = crate::ui::tokens::DURATION_ENTER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToastId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPosition {
    Bottom,
    Top,
}

/// A coloured stripe at the left inside the pill, for Claude's
/// notifications: `Perm` (needs permission) `yellow`, `Stop` (finished)
/// `green`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastAccent {
    Perm,
    Stop,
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
    pub accent: Option<ToastAccent>,
}

impl Toast {
    fn new(kind: ToastKind, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            message: message.into(),
            detail: None,
            duration: Some(DEFAULT_DURATION),
            on_click: None,
            accent: None,
        }
    }

    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Success, message)
    }

    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Info, message)
    }

    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Error, message)
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Stays until clicked (today's `durationMs: 0`).
    pub fn sticky(mut self) -> Self {
        self.duration = None;
        self
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    pub fn accent(mut self, accent: ToastAccent) -> Self {
        self.accent = Some(accent);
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
    pub accent: Option<ToastAccent>,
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
    next: u64,
    pub(crate) position: ToastPosition,
}

impl ToastState {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            next: 1,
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
                accent: e.toast.accent,
            })
            .collect()
    }

    pub(crate) fn push(
        &mut self,
        toast: Toast,
        timer: impl FnOnce(ToastId) -> Option<Task<()>>,
    ) -> ToastId {
        let id = ToastId(self.next);
        self.next += 1;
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
        id
    }
}

/// Shows `toast` in the active Kimbo window, else the first one. With no
/// window it is logged and dropped.
pub fn show(cx: &mut App, toast: Toast) -> Option<ToastId> {
    let windows = cx.windows();
    let active = cx.active_window();
    let target = active
        .into_iter()
        .chain(windows)
        .find_map(|w| w.downcast::<KimboWindow>());
    let Some(handle) = target else {
        log::info!("toast without a window: {}", toast.message);
        return None;
    };
    handle
        .update(cx, |root, _, cx: &mut Context<KimboWindow>| {
            root.show_toast(toast, cx)
        })
        .ok()
}
