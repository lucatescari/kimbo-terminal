//! The window's side of folders from Finder and `kimbo://` links
//! ([`crate::os`]): the tabs and windows they open, and the consent
//! question a link asks first.

use std::collections::VecDeque;
use std::path::Path;

use gpui::{App, Task, TaskExt as _, WindowHandle};

use super::{open_fresh_window, open_fresh_window_at, open_launch_windows};
use crate::confirm::{middle_truncate, printable, ConfirmButton, ConfirmSpec};
use crate::os::{
    finish_launch, may_activate, OpenRequest, Opener, ASK_CANCEL, ASK_KEY_GUARD, ASK_OPEN,
    ASK_TITLE,
};
use crate::KimboWindow;

/// The most link opens waiting for an answer; more are dropped.
const MAX_ASKS_WAITING: usize = 16;

/// The longest folder path the question shows, in characters.
const ASK_PATH_CHARS: usize = 120;

pub(crate) fn opener() -> Opener {
    Opener {
        open: dispatch,
        reopen,
    }
}

/// The body of the question for `dir`: the path middle-truncated, control
/// and format (bidi) characters removed.
pub(crate) fn ask_body(dir: &Path) -> String {
    let path = middle_truncate(&printable(&dir.display().to_string()), ASK_PATH_CHARS);
    format!("A link wants to open {} in {path}.", crate::APP_NAME)
}

/// Opens the launch windows ([`open_launch_windows`]: every saved window,
/// else one), then the requests that arrived before them, each a tab in
/// front of the window in front. Resolves to the first window, `None`
/// when none could open.
pub fn launch(cx: &mut App) -> Task<Option<WindowHandle<KimboWindow>>> {
    let opening = open_launch_windows(cx);
    cx.spawn(async move |cx| {
        let window = match opening.await {
            Ok(windows) => windows.first().copied(),
            Err(error) => {
                log::error!("the main window did not open: {error:#}");
                None
            }
        };
        let pending = cx.update(finish_launch);
        if !pending.is_empty() {
            cx.update(|cx| dispatch(pending, cx)).await;
        }
        window
    })
}

/// Folders from Finder open at once; links wait for their answer.
fn dispatch(requests: Vec<OpenRequest>, cx: &mut App) -> Task<()> {
    let (links, direct): (Vec<_>, Vec<_>) = requests.into_iter().partition(|r| r.from_link);
    let opening = (!direct.is_empty()).then(|| open_all(direct, cx));
    cx.spawn(async move |cx| {
        if let Some(opening) = opening {
            opening.await;
        }
        if !links.is_empty() {
            cx.update(|cx| {
                let asks = cx.default_global::<Asks>();
                for link in links {
                    if asks.queue.len() < MAX_ASKS_WAITING {
                        asks.queue.push_back(link);
                    } else {
                        log::warn!("ignored a link: too many questions waiting");
                    }
                }
                ask_next(cx);
            });
        }
    })
}

/// Links waiting for the consent question, and where it is asked now.
#[derive(Default)]
struct Asks {
    queue: VecDeque<OpenRequest>,
    asking: Asking,
}

#[derive(Default, Clone, Copy)]
enum Asking {
    #[default]
    Idle,
    /// A window is opening to ask in (none was open).
    Opening,
    In(WindowHandle<KimboWindow>),
}

impl gpui::Global for Asks {}

/// Asks about the next waiting link, unless a question is up: in the
/// active window (else the first; with none, a fresh window opens with its
/// default tab first). Open opens it, Cancel drops it; then the next.
fn ask_next(cx: &mut App) {
    let asking = cx.default_global::<Asks>().asking;
    match asking {
        Asking::Opening => return,
        Asking::In(window) => {
            let still = window
                .update(cx, |root, _, _| root.confirm().is_some())
                .unwrap_or(false);
            if still {
                return;
            }
        }
        Asking::Idle => {}
    }
    let asks = cx.default_global::<Asks>();
    asks.asking = Asking::Idle;
    let Some(request) = asks.queue.pop_front() else {
        return;
    };
    match target_window(cx) {
        Some(window) => ask_in(window, request, cx),
        None => {
            cx.default_global::<Asks>().asking = Asking::Opening;
            let opening = open_fresh_window(cx);
            cx.spawn(async move |cx| {
                let opened = opening.await;
                cx.update(|cx| {
                    cx.default_global::<Asks>().asking = Asking::Idle;
                    match opened {
                        Ok(window) => ask_in(window, request, cx),
                        Err(error) => {
                            log::error!("could not open a window: {error:#}");
                            ask_next(cx);
                        }
                    }
                });
            })
            .detach();
        }
    }
}

/// Shows the question for `request` in `window`. Under another dialog the
/// link is dropped (as a drop there is), and the next is asked.
fn ask_in(window: WindowHandle<KimboWindow>, request: OpenRequest, cx: &mut App) {
    if may_activate() {
        cx.activate(true);
    }
    // Cancel is the default (Enter and Space mean Cancel), and keys wait
    // out the guard: a page's link is never approved by a stray Return.
    let spec = ConfirmSpec {
        default_button: ConfirmButton::Cancel,
        key_guard: ASK_KEY_GUARD,
        ..ConfirmSpec::new(ASK_TITLE, ask_body(&request.dir), ASK_OPEN, ASK_CANCEL)
    };
    let dir = request.dir.clone();
    let asked = window.update(cx, |root, win, cx| {
        if may_activate() {
            win.activate_window();
        }
        // The launch welcome alone gives way to the question.
        root.close_lone_welcome(win, cx);
        root.ask(
            spec,
            move |yes, root, win, cx| {
                if yes {
                    if request.new_window {
                        let opening = open_fresh_window_at(request.dir, cx);
                        cx.spawn(async move |_, cx| match opening.await {
                            Ok(window) if may_activate() => {
                                window
                                    .update(cx, |_, window, _| window.activate_window())
                                    .ok();
                            }
                            Ok(_) => {}
                            Err(error) => log::error!("could not open a window: {error:#}"),
                        })
                        .detach();
                    } else if !root.open_folder_tab(request.dir, win, cx) {
                        log::warn!("a link's tab did not open");
                    }
                }
                cx.defer(ask_next);
            },
            win,
            cx,
        )
    });
    match asked {
        Ok(true) => {
            cx.default_global::<Asks>().asking = Asking::In(window);
            // The dialog going away without an answer (its window closed)
            // moves on to the next link instead of stalling the queue. After
            // an answer this finds the next question already up, or none.
            let dialog = window
                .update(cx, |root, _, _| root.confirm().cloned())
                .ok()
                .flatten();
            if let Some(dialog) = dialog {
                cx.observe_release(&dialog, |_, cx| cx.defer(ask_next))
                    .detach();
            }
        }
        Ok(false) => {
            log::warn!("ignored a link under a dialog: {}", dir.display());
            ask_next(cx);
        }
        Err(error) => {
            log::warn!("the window closed: {error}");
            ask_next(cx);
        }
    }
}

/// Opens `requests` one after the other, so a window the first opens takes
/// the next.
fn open_all(requests: Vec<OpenRequest>, cx: &mut App) -> Task<()> {
    if may_activate() {
        cx.activate(true);
    }
    cx.spawn(async move |cx| {
        for request in requests {
            let target = if request.new_window {
                None
            } else {
                cx.update(target_window)
            };
            match target {
                Some(window) => {
                    let opened = window.update(cx, |root, window, cx| {
                        // The launch welcome alone gives way to the folder.
                        root.close_lone_welcome(window, cx);
                        let opened = root.open_folder_tab(request.dir.clone(), window, cx);
                        if may_activate() {
                            window.activate_window();
                        }
                        opened
                    });
                    match opened {
                        Ok(true) => {}
                        Ok(false) => log::warn!(
                            "ignored a folder open under a dialog: {}",
                            request.dir.display()
                        ),
                        Err(error) => log::warn!("the window closed: {error}"),
                    }
                }
                None => {
                    let opening = cx.update(|cx| open_fresh_window_at(request.dir, cx));
                    match opening.await {
                        Ok(window) if may_activate() => {
                            window
                                .update(cx, |_, window, _| window.activate_window())
                                .ok();
                        }
                        Ok(_) => {}
                        Err(error) => log::error!("could not open a window: {error:#}"),
                    }
                }
            }
        }
    })
}

/// The active Kimbo window, else the first one. Only open windows: the
/// active one may be the window that just closed.
fn target_window(cx: &mut App) -> Option<WindowHandle<KimboWindow>> {
    let open = cx.windows();
    cx.active_window()
        .filter(|w| open.contains(w))
        .and_then(|w| w.downcast::<KimboWindow>())
        .or_else(|| open.into_iter().find_map(|w| w.downcast::<KimboWindow>()))
}

/// The Dock icon was clicked: with no window open, a fresh one.
fn reopen(cx: &mut App) {
    if target_window(cx).is_none() {
        open_fresh_window(cx).detach_and_log_err(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_body_strips_and_truncates() {
        assert_eq!(
            ask_body(Path::new("/tmp/a\u{202E}b\u{1B}c")),
            format!("A link wants to open {} in /tmp/abc.", crate::APP_NAME)
        );
        let long = format!("/tmp/{}/end", "x".repeat(300));
        let body = ask_body(Path::new(&long));
        assert!(body.ends_with("x/end."), "{body}");
        assert!(body.contains('…'), "{body}");
        assert!(body.chars().count() < 200, "{body}");
    }
}
