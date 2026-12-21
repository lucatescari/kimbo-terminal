//! Opening windows: the launch's saved ones, fresh ones and where they go on
//! the display.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    px, size, App, AsyncApp, Bounds, DisplayId, Pixels, Result, Task, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
};

use super::{Opening, WINDOW_TITLE};
use crate::session::restore::fit_bounds;
use crate::session::{SavedBounds, WindowEntry};
use crate::settings::{self};
use crate::startup::{Startup, MAIN_WINDOW};
use crate::KimboWindow;

/// Options for the main window: titled, with a transparent title bar so the
/// content view fills the whole frame and Kimbo draws its own bar.
pub fn main_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(900.0), px(600.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(size(px(600.0), px(400.0))),
        // macOS 27: AppKit otherwise delays every click in the title bar
        // strip to tell single from double clicks. Kimbo drags through
        // `start_window_move` instead (see `TitleBar::bar_mouse_down`).
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// Opens the main window. gpui 0.3.0 opens windows asynchronously
/// (`App::open_window` returns a `Task`), so the handle arrives through the
/// returned task once the executor runs it.
pub fn open_main_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_with(options, cx)
}

/// Opens the first window at launch ([`crate::run`]): the main window,
/// with the welcome popup while `welcome.show_on_startup` is on. Windows
/// from ⌘N never show it.
pub fn open_launch_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    // A folder or link that started the app opens in front of the
    // session; the welcome would hold the keys and keep it out.
    let welcome =
        settings::current(cx).config.welcome.show_on_startup && !crate::os::has_pending(cx);
    open_window_as(Opening::Session, welcome, options, cx)
}

/// Opens the windows the launch restores ([`crate::run`]): with saved
/// windows in the [`Startup`] global (`OpenOnLaunch::Last`), one per entry
/// in order, the first keyed `main` and showing the welcome while it is
/// on; each at its saved bounds when they still show on a display
/// ([`fit_bounds`]), else the default size centred. The window that was
/// in front last comes to the front. Without saved windows, the one
/// window of [`open_launch_window`].
pub fn open_launch_windows(cx: &mut App) -> Task<Result<Vec<WindowHandle<KimboWindow>>>> {
    let saved: Vec<WindowEntry> = cx
        .try_global::<Startup>()
        .map_or(Vec::new(), |s| s.windows.clone());
    if saved.is_empty() {
        let first = open_launch_window(cx);
        return cx.spawn(async move |_| Ok(vec![first.await?]));
    }
    let focused = cx
        .try_global::<Startup>()
        .and_then(|s| s.focused.clone())
        .and_then(|k| saved.iter().position(|w| w.key == k))
        .unwrap_or(0);
    // As in `open_launch_window`: a folder or link that started the app
    // opens in front, so no welcome holds the keys.
    let welcome =
        settings::current(cx).config.welcome.show_on_startup && !crate::os::has_pending(cx);
    let displays = display_areas(cx);
    let opening: Vec<_> = saved
        .iter()
        .enumerate()
        .map(|(n, entry)| {
            let options = restored_window_options(entry.bounds.as_ref(), &displays, cx);
            open_window_as(Opening::Restore(n), welcome && n == 0, options, cx)
        })
        .collect();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut handles = Vec::with_capacity(opening.len());
        for task in opening {
            match task.await {
                Ok(handle) => handles.push(handle),
                Err(error) => log::error!("could not open a restored window: {error:#}"),
            }
        }
        anyhow::ensure!(!handles.is_empty(), "no restored window opened");
        let front = handles.get(focused).unwrap_or(&handles[0]);
        front.update(cx, |_, window, _| window.activate_window())?;
        Ok(handles)
    })
}

/// Every display's usable area, the primary display first.
fn display_areas(cx: &App) -> Vec<(DisplayId, Bounds<Pixels>)> {
    let primary = cx.primary_display().map(|d| d.id());
    let mut areas: Vec<(DisplayId, Bounds<Pixels>)> = cx
        .displays()
        .iter()
        .map(|d| (d.id(), d.visible_bounds()))
        .collect();
    areas.sort_by_key(|(id, _)| Some(*id) != primary);
    areas
}

/// The main window's options at `saved` bounds when they fit on one of
/// `displays` (full screen again when it was), else the default ones.
fn restored_window_options(
    saved: Option<&SavedBounds>,
    displays: &[(DisplayId, Bounds<Pixels>)],
    cx: &App,
) -> WindowOptions {
    let mut options = main_window_options(cx);
    let Some(saved) = saved else {
        return options;
    };
    if let Some((id, bounds)) = fit_bounds(saved, displays) {
        options.display_id = Some(id);
        options.window_bounds = Some(if saved.fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        });
    }
    options
}

/// Opens a fresh window (File > New Window, ⌘N, the Dock menu): one tab in
/// the launch's default folder, whatever the saved session holds, keyed
/// `win-<n>` (or `main` when free) with its own session entry. Centred:
/// used when no window is in front.
pub(crate) fn open_fresh_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_as(Opening::Fresh, false, options, cx)
}

/// [`open_fresh_window`] whose one tab opens at `dir` (`crate::os`).
pub(crate) fn open_fresh_window_at(
    dir: PathBuf,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    open_window_as(Opening::FreshAt(dir), false, options, cx)
}

/// How far a new window sits right of and below the window in front.
const CASCADE: Pixels = px(22.0);

/// [`open_fresh_window`] cascaded from `front` (the bounds of the window in
/// front) on its display, whose usable area (less the menu bar and the
/// Dock) is `visible`: see [`cascade_bounds`].
pub(crate) fn open_fresh_window_from(
    front: Bounds<Pixels>,
    display: Option<(DisplayId, Bounds<Pixels>)>,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    let mut options = main_window_options(cx);
    let bounds = match display {
        Some((id, visible)) => {
            options.display_id = Some(id);
            cascade_bounds(front, visible)
        }
        None => Bounds::new(front.origin + gpui::point(CASCADE, CASCADE), front.size),
    };
    options.window_bounds = Some(WindowBounds::Windowed(bounds));
    open_window_as(Opening::Fresh, false, options, cx)
}

/// Where a window cascaded from `front` goes: [`CASCADE`] right and down,
/// the same size, so the user sees the new window appear. It stays inside
/// `visible` (the display's usable area): its size is cut to fit, and once
/// the cascaded window would leave the area it starts again at the area's
/// top left.
pub(crate) fn cascade_bounds(front: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(
        front.size.width.min(visible.size.width),
        front.size.height.min(visible.size.height),
    );
    let mut origin = front.origin + gpui::point(CASCADE, CASCADE);
    origin.x = origin.x.max(visible.origin.x);
    origin.y = origin.y.max(visible.origin.y);
    if origin.x + size.width > visible.right() || origin.y + size.height > visible.bottom() {
        origin = visible.origin;
    }
    Bounds::new(origin, size)
}

/// `win-<n>` with `n` from 2 (what a later window is keyed), written as
/// [`free_window_key`] writes it: ASCII digits, no sign, no leading zero.
pub(super) fn is_later_window_key(key: &str) -> bool {
    key.strip_prefix("win-")
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0'))
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n >= 2)
}

/// `main` when no open or saved window has it, else `win-<n>`, the lowest
/// `n` from 2 not in `taken` (Kimbo 1's window labels, kept for its
/// sessions).
pub(crate) fn free_window_key(taken: &[String]) -> String {
    if !taken.iter().any(|k| k == MAIN_WINDOW) {
        return MAIN_WINDOW.to_string();
    }
    (2..)
        .map(|n| format!("win-{n}"))
        .find(|k| !taken.contains(k))
        .expect("a free number")
}

/// Window > Bring All to Front: activates the app and brings every window
/// forward, back to front, so the window in front stays in front. Deferred:
/// the window the menu dispatched to is out for the dispatch until then.
pub(crate) fn bring_all_to_front(cx: &mut App) {
    cx.activate(true);
    cx.defer(|cx| {
        let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
        for window in windows.into_iter().rev() {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
    });
}

/// Opens a main window with `options` (the bench opens one that does not
/// take focus).
pub(crate) fn open_window_with(
    options: WindowOptions,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    open_window_as(Opening::Session, false, options, cx)
}

fn open_window_as(
    opening: Opening,
    welcome: bool,
    options: WindowOptions,
    cx: &mut App,
) -> Task<Result<WindowHandle<KimboWindow>>> {
    cx.open_window(options, move |window, cx| {
        // The platform window exists by now; hide AppKit's own traffic
        // lights so only Kimbo's are visible.
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(false);
        let root = cx.new(|cx| KimboWindow::new(opening, window, cx));
        crate::whats_new::window_opened(window.window_handle(), cx);
        if welcome {
            root.update(cx, |root, cx| root.show_welcome(window, cx));
        }
        root
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn later_window_keys_are_plain_decimal_from_two() {
        for ok in ["win-2", "win-9", "win-10", "win-4294967295"] {
            assert!(is_later_window_key(ok), "{ok}");
        }
        for bad in [
            "win-+2",
            "win-02",
            "win-0",
            "win-1",
            "win-",
            "win-2a",
            "win- 2",
            "win-٢",
            "main",
            "win-4294967296",
        ] {
            assert!(!is_later_window_key(bad), "{bad}");
        }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// A 1440 x 900 display less a 25 px menu bar and a 70 px Dock.
    const VISIBLE: (f32, f32, f32, f32) = (0.0, 25.0, 1440.0, 805.0);

    fn visible() -> Bounds<Pixels> {
        let (x, y, w, h) = VISIBLE;
        rect(x, y, w, h)
    }

    #[test]
    fn cascade_moves_right_and_down_inside_the_display() {
        let front = rect(100.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(122.0, 122.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_wraps_to_the_top_left_before_leaving_the_display() {
        // Right edge: 530 + 22 + 900 = 1452 > 1440.
        let front = rect(530.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
        // Bottom edge: 220 + 22 + 600 = 842 > 830.
        let front = rect(100.0, 220.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
        // Exactly touching the bottom right still fits.
        let front = rect(518.0, 208.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(540.0, 230.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_cuts_a_window_larger_than_the_display() {
        // A window as large as the whole display (menu bar included).
        let front = rect(0.0, 0.0, 1440.0, 900.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 1440.0, 805.0)
        );
    }

    #[test]
    fn cascade_from_a_window_partly_off_the_display() {
        // Dragged above and left of the usable area: the new one starts
        // inside it.
        let front = rect(-200.0, 0.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible()),
            rect(0.0, 25.0, 900.0, 600.0)
        );
    }

    #[test]
    fn cascade_on_a_display_left_of_the_main_one() {
        let visible = rect(-1920.0, 0.0, 1920.0, 1080.0);
        let front = rect(-1800.0, 100.0, 900.0, 600.0);
        assert_eq!(
            cascade_bounds(front, visible),
            rect(-1778.0, 122.0, 900.0, 600.0)
        );
    }
}
