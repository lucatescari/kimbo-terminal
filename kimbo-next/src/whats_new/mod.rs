//! What's new: after an update, the notes written for the versions the
//! user has not seen yet, read from the repository's `whats-new/` folder
//! (one Markdown file per channel), images included.
//!
//! The app installs [`WhatsNewEnv::production`] at launch; without an
//! environment nothing is fetched (tests install their own, or none). The
//! first window to open starts one check: after the launch delay it reads
//! the record and the channel's notes on the background executor, then
//! shows the entries [`pick::pick`] chooses. The record is written when the
//! dialog is dismissed, or at once when there is nothing to show. A failed
//! fetch records nothing, so the next launch tries again.

pub mod fetch;
pub mod notes;
pub mod pick;
pub mod view;

use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Global, Task};

use crate::data::DataPaths;
use crate::updater::download::Net;
use crate::updater::Channel;
use crate::window::KimboWindow;
use notes::Entry;
use view::ImageLoader;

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
        let first_run = data.load_session().is_none()
            && !data
                .read(crate::data::CONFIG_FILE)
                .is_ok_and(|c| c.is_some());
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
                    let _ = pick::write_seen(&data, &version);
                })
                .detach();
        };
        cx.update(|cx| {
            if picked.is_empty() {
                on_close(cx);
                return;
            }
            show(window, picked, env.loader(), Some(Box::new(on_close)), cx);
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

/// Called once when the dialog is dismissed.
pub type OnClose = Box<dyn FnOnce(&mut App)>;

fn show(
    window: AnyWindowHandle,
    entries: Vec<Entry>,
    images: ImageLoader,
    on_close: Option<OnClose>,
    cx: &mut App,
) {
    let Some(handle) = window.downcast::<KimboWindow>() else {
        return;
    };
    let _ = handle.update(cx, |root, window, cx| {
        root.show_whats_new_then(entries, images, on_close, window, cx)
    });
}
