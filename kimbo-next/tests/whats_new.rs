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
