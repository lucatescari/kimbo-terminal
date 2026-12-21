//! What's new: after an update, the notes written for the versions the
//! user has not seen yet, read from the repository's `whats-new/` folder
//! (one Markdown file per channel), images included.
//!
//! The app installs [`WhatsNewEnv::production`] at launch; without an
//! environment nothing is fetched (tests install their own, or none). The
//! first window to open starts one check: after the launch delay it reads
//! the record and the channel's notes on the background executor, then
//! has the shell show the entries [`pick::pick`] chooses ([`Presenter`]):
//! in the bubble next to the badge, whose Read all notes opens the full
//! dialog ([`crate::whats_new`]). The record is written when the bubble, or the dialog it opened, is
//! dismissed, or at once when there is nothing to show. A failed
//! fetch records nothing, so the next launch tries again.

pub mod fetch;
pub mod notes;
pub mod pick;

use crate::log_err::ResultExt;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Global, RenderImage, Task};

use crate::data::DataPaths;
use crate::updater::download::Net;
use crate::updater::Channel;
use notes::Entry;

/// Given an entry's image `src`, the decoded image, or `None` when it
/// cannot be had. Blocks; called on the background executor.
pub type ImageLoader = Arc<dyn Fn(&str) -> Option<Arc<RenderImage>> + Send + Sync>;

/// How many entries About shows.
pub const ABOUT_ENTRIES: usize = 5;

/// Where What's new reads from and writes to.
#[derive(Clone)]
pub struct WhatsNewEnv {
    pub current_version: String,
    /// The notes folder, ending in `/`.
    pub base: String,
    pub net: Net,
    pub data: DataPaths,
    pub launch_delay: Duration,
    /// The channel to read; `None` follows [`crate::updater::channel`].
    pub channel: Option<Channel>,
    /// Nothing was saved before this launch: a fresh install.
    pub first_run: bool,
}

impl WhatsNewEnv {
    /// The app's: the repository's notes folder, the user's data dir.
    /// `None` for a development build or without `$HOME`.
    pub fn production() -> Option<WhatsNewEnv> {
        let current_version = crate::version::current().version;
        if current_version == crate::version::DEV_VERSION {
            return None;
        }
        let data = DataPaths::from_env()?;
        let first_run = first_run(&data);
        Some(WhatsNewEnv {
            current_version,
            base: fetch::NOTES_BASE.to_string(),
            net: fetch::net(),
            data,
            launch_delay: crate::updater::state::LAUNCH_DELAY,
            channel: None,
            first_run,
        })
    }

    fn channel(&self, cx: &App) -> Channel {
        self.channel.unwrap_or_else(|| crate::updater::channel(cx))
    }

    /// Loads an entry's image from under [`Self::base`].
    fn loader(&self) -> ImageLoader {
        let (base, net) = (self.base.clone(), self.net.clone());
        Arc::new(move |src: &str| {
            let url = fetch::image_url(&base, src)?;
            fetch::fetch_image(&url, &net).ok()
        })
    }
}

/// Nothing was saved in `data` before this launch: a fresh install. Any
/// session, config, ui-prefs or themes folder in the data folder,
/// readable or not, means Kimbo ran here before (a 1.x user may have only
/// some of them).
pub fn first_run(data: &DataPaths) -> bool {
    const SAVED: [&str; 4] = [
        crate::data::SESSION_FILE,
        crate::data::CONFIG_FILE,
        crate::data::UI_PREFS_FILE,
        "themes",
    ];
    !SAVED.iter().any(|name| data.dir().join(name).exists())
}

#[derive(Default)]
struct WhatsNewState {
    env: Option<WhatsNewEnv>,
    started: bool,
    _launch: Option<Task<()>>,
}

impl Global for WhatsNewState {}

/// Installs the environment ([`WhatsNewEnv::production`] in the app).
pub fn install(cx: &mut App, env: WhatsNewEnv) {
    cx.default_global::<WhatsNewState>().env = Some(env);
}

/// Whether What's new can be shown (an environment is installed).
pub fn available(cx: &App) -> bool {
    cx.try_global::<WhatsNewState>()
        .is_some_and(|s| s.env.is_some())
}

/// A window opened: the first one starts the launch check.
pub fn window_opened(window: AnyWindowHandle, cx: &mut App) {
    let Some(env) = cx
        .try_global::<WhatsNewState>()
        .filter(|s| !s.started)
        .and_then(|s| s.env.clone())
    else {
        return;
    };
    cx.global_mut::<WhatsNewState>().started = true;
    let channel = env.channel(cx);
    let task = cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        cx.background_executor().timer(env.launch_delay).await;
        let read = env.clone();
        let (seen, notes) = cx
            .background_executor()
            .spawn(async move {
                let seen = pick::read_seen(&read.data, read.first_run);
                let notes = fetch::fetch_notes(&read.base, channel, &read.net);
                (seen, notes)
            })
            .await;
        let Ok(notes) = notes else {
            return;
        };
        let picked = pick::pick(&notes::parse(&notes), &seen, &env.current_version);
        let record = env.clone();
        let on_close = move |cx: &mut App| {
            let (data, version) = (record.data.clone(), record.current_version.clone());
            cx.background_executor()
                .spawn(async move {
                    pick::write_seen(&data, &version).log_err();
                })
                .detach();
        };
        cx.update(|cx| {
            if picked.is_empty() {
                on_close(cx);
                return;
            }
            show_bubble(window, picked, env.loader(), Box::new(on_close), cx);
        });
    });
    cx.global_mut::<WhatsNewState>()._launch = Some(task);
}

/// About: the channel's newest entries, whatever the record says. It
/// records nothing.
pub fn open_latest(window: AnyWindowHandle, cx: &mut App) {
    let Some(env) = cx.try_global::<WhatsNewState>().and_then(|s| s.env.clone()) else {
        return;
    };
    let channel = env.channel(cx);
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let read = env.clone();
        let notes = cx
            .background_executor()
            .spawn(async move { fetch::fetch_notes(&read.base, channel, &read.net) })
            .await;
        let Ok(notes) = notes else {
            return;
        };
        let latest = pick::newest(&notes::parse(&notes), ABOUT_ENTRIES);
        cx.update(|cx| show(window, latest, env.loader(), None, cx));
    })
    .detach();
}

/// How the shell shows What's new in a window: the bubble next to the
/// badge, and the full dialog. Registered with [`set_presenter`].
#[derive(Clone, Copy)]
pub struct Presenter {
    pub bubble: ShowFn,
    pub dialog: ShowFn,
}

/// Shows the entries in the window; `OnClose` is called once when the
/// user dismisses them.
pub type ShowFn = fn(AnyWindowHandle, Vec<Entry>, ImageLoader, Option<OnClose>, &mut App);

impl Global for Presenter {}

/// Registers how What's new shows. Without one nothing shows.
pub fn set_presenter(cx: &mut App, presenter: Presenter) {
    cx.set_global(presenter);
}

/// After an update: the bubble next to the badge.
fn show_bubble(
    window: AnyWindowHandle,
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: OnClose,
    cx: &mut App,
) {
    if let Some(presenter) = cx.try_global::<Presenter>().copied() {
        (presenter.bubble)(window, entries, images, Some(on_close), cx);
    }
}

/// Called once when What's new is dismissed.
pub type OnClose = Box<dyn FnOnce(&mut App)>;

fn show(
    window: AnyWindowHandle,
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<OnClose>,
    cx: &mut App,
) {
    if let Some(presenter) = cx.try_global::<Presenter>().copied() {
        (presenter.dialog)(window, entries, images, on_close, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kimbo-whats-new-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A 1.x user who never changed a setting and has no session Kimbo 2
    /// accepts still has a data folder: not a fresh install.
    #[test]
    fn any_saved_file_means_not_a_first_run() {
        let dir = temp("first-run");
        let data = DataPaths::new(dir.clone());
        assert!(first_run(&data), "an empty folder is a first run");
        std::fs::write(dir.join(crate::data::UI_PREFS_FILE), b"{}").unwrap();
        assert!(!first_run(&data), "ui-prefs.json alone");
        std::fs::remove_file(dir.join(crate::data::UI_PREFS_FILE)).unwrap();
        std::fs::write(dir.join(crate::data::SESSION_FILE), b"not a session").unwrap();
        assert!(!first_run(&data), "a session Kimbo 2 cannot read");
        std::fs::remove_file(dir.join(crate::data::SESSION_FILE)).unwrap();
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        assert!(!first_run(&data), "a themes folder");
        std::fs::remove_dir_all(&dir).ok();
    }
}
