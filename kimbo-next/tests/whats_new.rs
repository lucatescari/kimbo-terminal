//! What's new: the dialog (entries newest first, its three ways to close,
//! images that load or drop out) and the launch check (which notes show
//! after an update, what is recorded, and that a channel reads only its
//! own file), against a local HTTP server on a temporary `HOME`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    point, px, Bounds, Modifiers, Pixels, RenderImage, TestAppContext, VisualTestContext,
    WindowHandle,
};
use image::{Frame, RgbaImage};
use kimbo_next::data::DataPaths;
use kimbo_next::whats_new::notes::{parse, Entry};
use kimbo_next::whats_new::view::ImageLoader;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch};

struct TempHome(std::path::PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(cx: &mut TestAppContext) -> std::path::PathBuf {
    cx.executor().allow_parking();
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-next-test-whats-new-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&home).expect("temp HOME");
    let home = home.canonicalize().expect("temp HOME resolves");
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(TempHome(home.clone()));
        kimbo_next::settings::store::install(cx, Some(DataPaths::from_home(&home)));
        let mut launch = TerminalLaunch::isolated_sh(home.clone());
        launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()]);
        cx.set_global(launch);
    });
    home
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    draw(&mut vcx);
    (handle, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
    draw(vcx);
}

fn selector(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

fn try_bounds(vcx: &mut VisualTestContext, name: &str) -> Option<Bounds<Pixels>> {
    draw(vcx);
    vcx.debug_bounds(selector(name))
}

fn bounds(vcx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
    try_bounds(vcx, name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

fn click_on(vcx: &mut VisualTestContext, name: &str) {
    let b = bounds(vcx, name);
    vcx.simulate_click(b.center(), Modifiers::none());
    settle(vcx);
}

fn entries(md: &str) -> Vec<Entry> {
    parse(md)
}

fn no_images() -> ImageLoader {
    Arc::new(|_: &str| None)
}

/// A solid red image `w` x `h` (BGRA, as gpui draws).
fn red(w: u32, h: u32) -> Arc<RenderImage> {
    let img = RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 255, 255]));
    Arc::new(RenderImage::new([Frame::new(img)]))
}

fn show(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
    md: &str,
    images: ImageLoader,
) {
    let list = entries(md);
    handle
        .update(vcx, |root, window, cx| {
            root.show_whats_new(list, images, window, cx)
        })
        .unwrap();
    settle(vcx);
}

fn shown(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Option<Vec<String>> {
    draw(vcx);
    handle
        .update(vcx, |root, _, cx| {
            root.whats_new().map(|v| v.read(cx).shown())
        })
        .unwrap()
}

const TWO: &str = "## 2.0.0-unstable.5 · 2026-12-18\nNewest.\n\n## 2.0.0-unstable.4\nOlder.\n";

#[gpui::test]
async fn dialog_lists_entries_newest_first_and_closes(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    show(&mut vcx, handle, TWO, no_images());
    assert_eq!(
        shown(&mut vcx, handle).as_deref(),
        Some(
            &[
                "2.0.0-unstable.5".to_string(),
                "2.0.0-unstable.4".to_string()
            ][..]
        )
    );
    assert_eq!(f32::from(bounds(&mut vcx, "whats-new").size.width), 560.0);
    bounds(&mut vcx, "whats-new-entry-0");
    bounds(&mut vcx, "whats-new-entry-1");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(shown(&mut vcx, handle), None, "escape closes it");
    assert!(try_bounds(&mut vcx, "whats-new").is_none());
    let terminal_has_keys = handle
        .update(&mut vcx, |root, window, cx| {
            root.tabs()
                .active_view()
                .is_some_and(|v| v.read(cx).focus_handle().contains_focused(window, cx))
        })
        .unwrap();
    assert!(terminal_has_keys, "the keys go back to the terminal");
}

#[gpui::test]
async fn got_it_and_scrim_close(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    show(&mut vcx, handle, TWO, no_images());
    click_on(&mut vcx, "button:Got it");
    assert_eq!(shown(&mut vcx, handle), None, "Got it closes it");
    show(&mut vcx, handle, TWO, no_images());
    assert!(shown(&mut vcx, handle).is_some());
    vcx.simulate_click(point(px(5.0), px(5.0)), Modifiers::none());
    settle(&mut vcx);
    assert_eq!(
        shown(&mut vcx, handle),
        None,
        "a click on the scrim closes it"
    );
}

#[gpui::test]
async fn image_loads_and_failed_image_drops(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx).await;
    let md = "## 1.0.0\n![a](images/a.png)\n\n![b](images/b.png)\n\nText.\n";
    let loader: ImageLoader = Arc::new(|src: &str| (src == "images/a.png").then(|| red(400, 200)));
    show(&mut vcx, handle, md, loader);
    let entry = bounds(&mut vcx, "whats-new-entry-0");
    let a = bounds(&mut vcx, "whats-new-image-0-0");
    let width = f32::from(a.size.width);
    assert!(
        (width - f32::from(entry.size.width)).abs() < 1.0,
        "the image fits the width: {width} vs {:?}",
        entry.size.width
    );
    assert!(
        (f32::from(a.size.height) - width / 2.0).abs() < 1.0,
        "it keeps its aspect: {:?}",
        a.size
    );
    assert!(f32::from(a.size.height) <= 320.0);
    assert!(
        try_bounds(&mut vcx, "whats-new-image-0-1").is_none(),
        "a failed image drops out"
    );
}

// ---------------------------------------------------------------------------
// The launch check and About, against a local server.

#[path = "support/update_server.rs"]
mod update_server;

use kimbo_next::updater::download::Net;
use kimbo_next::updater::Channel;
use kimbo_next::whats_new::pick::SEEN_FILE;
use kimbo_next::whats_new::WhatsNewEnv;
use update_server::{dead_base, Route, UpServer};

const U: &str = "2.0.0-unstable.";

fn notes(versions: &[u32]) -> Vec<u8> {
    let mut md = String::from("Notes for the owner.\n\n");
    for v in versions {
        md.push_str(&format!("## {U}{v}\nVersion {v}.\n\n"));
    }
    md.into_bytes()
}

fn server(file: &str, versions: &[u32]) -> UpServer {
    UpServer::start(vec![(
        Box::leak(format!("whats-new/{file}").into_boxed_str()),
        Route::Body(notes(versions)),
    )])
}

fn env(base: String, home: &std::path::Path, current: u32) -> WhatsNewEnv {
    WhatsNewEnv {
        current_version: format!("{U}{current}"),
        base: format!("{base}whats-new/"),
        net: Net {
            allow_http: true,
            extra_hosts: vec!["127.0.0.1".into()],
            path_prefix: Some("/whats-new/".into()),
            ..Net::default()
        },
        data: DataPaths::from_home(home),
        launch_delay: Duration::ZERO,
        channel: Some(Channel::Unstable),
        first_run: false,
    }
}

fn seen_file(home: &std::path::Path) -> Option<String> {
    DataPaths::from_home(home)
        .read_own(SEEN_FILE)
        .unwrap()
        .map(|b| String::from_utf8(b).unwrap())
}

fn write_seen(home: &std::path::Path, v: u32) {
    kimbo_next::whats_new::pick::write_seen(&DataPaths::from_home(home), &format!("{U}{v}"))
        .unwrap();
}

/// Waits (real time: the fetch runs on a thread) until `done`.
fn wait(
    vcx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !done(vcx) {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        settle(vcx);
    }
}

/// Lets a launch check that shows nothing run to its end.
fn quiet(vcx: &mut VisualTestContext) {
    for _ in 0..25 {
        settle(vcx);
    }
}

fn versions(vs: &[u32]) -> Vec<String> {
    vs.iter().map(|v| format!("{U}{v}")).collect()
}

#[gpui::test]
async fn update_shows_unseen_entries_and_records_on_close(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = server("unstable.md", &[5, 4, 3]);
    write_seen(&home, 3);
    let base = srv.base();
    let e = env(base, &home, 5);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    // The launch window's own open starts the check.
    let (handle, mut vcx) = open(cx).await;
    wait(&mut vcx, "the dialog", |vcx| shown(vcx, handle).is_some());
    assert_eq!(shown(&mut vcx, handle), Some(versions(&[5, 4])));
    assert!(
        seen_file(&home).unwrap().contains(&format!("{U}3")),
        "nothing recorded while it is up"
    );
    click_on(&mut vcx, "button:Got it");
    assert_eq!(shown(&mut vcx, handle), None);
    assert_eq!(seen_file(&home).unwrap(), format!("{{\"seen\":\"{U}5\"}}"));
}

#[gpui::test]
async fn no_matching_notes_records_silently(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = server("unstable.md", &[5, 4]);
    write_seen(&home, 5);
    let e = env(srv.base(), &home, 6);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    wait(&mut vcx, "the record", |_| {
        seen_file(&home).is_some_and(|s| s.contains(&format!("{U}6")))
    });
    assert_eq!(shown(&mut vcx, handle), None);
}

#[gpui::test]
async fn offline_shows_and_records_nothing(cx: &mut TestAppContext) {
    let home = install(cx);
    write_seen(&home, 3);
    let e = env(dead_base(), &home, 5);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    quiet(&mut vcx);
    assert_eq!(shown(&mut vcx, handle), None);
    assert!(seen_file(&home).unwrap().contains(&format!("{U}3")));
}

#[gpui::test]
async fn fresh_install_records_silently(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = server("unstable.md", &[5]);
    let mut e = env(srv.base(), &home, 5);
    e.first_run = true;
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    wait(&mut vcx, "the record", |_| seen_file(&home).is_some());
    assert_eq!(shown(&mut vcx, handle), None);
    assert!(seen_file(&home).unwrap().contains(&format!("{U}5")));
}

#[gpui::test]
async fn stable_never_requests_unstable(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = UpServer::start(vec![
        ("whats-new/stable.md", Route::Body(notes(&[]))),
        ("whats-new/unstable.md", Route::Body(notes(&[5]))),
    ]);
    write_seen(&home, 3);
    let mut e = env(srv.base(), &home, 5);
    e.channel = Some(Channel::Stable);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    wait(&mut vcx, "the stable notes", |_| {
        srv.hits("whats-new/stable.md") > 0
    });
    quiet(&mut vcx);
    assert_eq!(srv.hits("whats-new/unstable.md"), 0);
    assert_eq!(shown(&mut vcx, handle), None);
}

#[gpui::test]
async fn about_reopens_the_newest_five(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = server("unstable.md", &[1, 2, 3, 4, 5, 6, 7]);
    write_seen(&home, 7);
    let e = env(srv.base(), &home, 7);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    quiet(&mut vcx);
    assert_eq!(shown(&mut vcx, handle), None, "seen: nothing at launch");
    handle
        .update(&mut vcx, |root, window, cx| {
            root.open_settings(
                Some(kimbo_next::settings_ui::SettingsPage::About),
                window,
                cx,
            )
        })
        .unwrap();
    settle(&mut vcx);
    click_on(&mut vcx, "button:What's new");
    wait(&mut vcx, "the dialog", |vcx| shown(vcx, handle).is_some());
    assert_eq!(shown(&mut vcx, handle), Some(versions(&[7, 6, 5, 4, 3])));
    click_on(&mut vcx, "button:Got it");
    assert!(seen_file(&home).unwrap().contains(&format!("{U}7")));
}

/// A folder opened from Finder (or anything else that takes the keys)
/// closes the launch dialog, but the notes were not read: nothing is
/// recorded, so they come back next launch.
#[gpui::test]
async fn losing_the_keys_closes_without_recording(cx: &mut TestAppContext) {
    let home = install(cx);
    let srv = server("unstable.md", &[5, 4]);
    write_seen(&home, 4);
    let e = env(srv.base(), &home, 5);
    cx.update(|cx| kimbo_next::whats_new::install(cx, e));
    let (handle, mut vcx) = open(cx).await;
    wait(&mut vcx, "the dialog", |vcx| shown(vcx, handle).is_some());
    handle
        .update(&mut vcx, |root, window, cx| {
            let focus = root
                .tabs()
                .active_view()
                .map(|v| v.read(cx).focus_handle().clone())
                .unwrap();
            window.focus(&focus, cx);
        })
        .unwrap();
    settle(&mut vcx);
    assert_eq!(shown(&mut vcx, handle), None, "it closes");
    quiet(&mut vcx);
    assert!(
        seen_file(&home).unwrap().contains(&format!("{U}4")),
        "not recorded: {:?}",
        seen_file(&home)
    );
}
