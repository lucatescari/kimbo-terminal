//! Quit (⌘Q), the red light and closing the last tab save the session
//! synchronously, so a change made in the last autosave interval is not
//! lost; and a failed autosave write is retried.
//!
//! gpui dispatch order (gpui 0.3.0): `Window::dispatch_action_on_node_inner`
//! (window.rs:7524) runs window listeners in the bubble phase (7586-7608)
//! and only then the app-level `cx.on_action` ones (7611-7634); those are
//! registered for the bubble phase only (app.rs:3021-3025). A window
//! handler that calls `cx.propagate()` lets the app handler run.
//! `cx.quit()` is a no-op on the test platform, so Kimbo counts its quit
//! requests in the [`QuitRequests`] global.

use std::path::{Path, PathBuf};

use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use kimbo_next::data::DataPaths;
use kimbo_next::settings::model::Settings;
use kimbo_next::startup::Startup;
use kimbo_next::{
    open_main_window, CloseTab, CloseWindow, KimboWindow, NewTab, NewWindow, Quit, QuitRequests,
    WindowControl, WindowControls,
};

struct TempRoot(PathBuf);
impl gpui::Global for TempRoot {}
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("kimbo-next-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    root
}

/// Installs Kimbo with a `Startup` whose data lives under `root`
/// (`own` as given, today's folder `root/legacy`).
fn install(cx: &mut TestAppContext, root: &Path, own: &Path) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(WindowControls::recording());
        cx.set_global(QuitRequests::default());
        kimbo_next::init(cx);
        cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(root.join("home")));
        cx.set_global(Startup::load(
            DataPaths::new(root.join("legacy"), own.to_path_buf()),
            &Settings::defaults(),
        ));
        cx.set_global(TempRoot(root.to_path_buf()));
    });
}

async fn open(cx: &mut TestAppContext) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    let handle = cx.update(open_main_window).await.expect("window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

fn quits(cx: &TestAppContext) -> usize {
    cx.read(|cx| cx.global::<QuitRequests>().0)
}

fn writes(handle: WindowHandle<KimboWindow>, vcx: &mut VisualTestContext) -> (u64, bool) {
    handle
        .update(vcx, |root, _, _| {
            (root.session_writes_run(), root.saves_pending())
        })
        .expect("window")
}

/// One change (a new tab opens), then Quit before the queued background
/// write ran: `session.json` holds both tabs when the Quit action returns,
/// the app asked to quit once, and the write ran exactly once (Quit's; the
/// queued one is skipped as older).
#[gpui::test]
async fn quit_saves_the_session_before_quitting(cx: &mut TestAppContext) {
    let root = root("quit");
    let own = root.join("own");
    install(cx, &root, &own);
    let (handle, mut vcx) = open(cx).await;
    assert!(!own.exists(), "opening writes nothing");

    vcx.update(|window, cx| window.dispatch_action(Box::new(NewTab), cx));
    assert_eq!(
        handle.update(&mut vcx, |r, _, _| r.tabs().len()).unwrap(),
        2
    );
    // The precondition this test depends on, asserted instead of assumed:
    // the new tab's own write is queued and has not run.
    assert_eq!(writes(handle, &mut vcx), (0, true), "write queued, not run");

    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    assert_eq!(quits(&vcx), 1, "the app handler ran after the window's");
    let saved = std::fs::read_to_string(own.join("session.json"))
        .expect("Quit wrote session.json before returning");
    let session = kimbo_next::session::parse(saved.as_bytes()).expect("valid session");
    assert_eq!(session.windows[0].key, "main");
    assert_eq!(session.windows[0].tabs.len(), 2);
    assert!(
        !root.join("legacy").exists(),
        "today's folder is never created"
    );
    assert_eq!(
        writes(handle, &mut vcx),
        (1, false),
        "Quit's write ran once"
    );

    // The queued write runs now and is skipped: still one write.
    vcx.run_until_parked();
    assert_eq!(writes(handle, &mut vcx), (1, false), "queued write skipped");
}

fn saved_tabs(own: &Path) -> usize {
    let saved = std::fs::read_to_string(own.join("session.json")).expect("session.json written");
    let session = kimbo_next::session::parse(saved.as_bytes()).expect("valid session");
    // v2 drops a window with no tab, so a saved session with none has no windows.
    session.windows.iter().map(|w| w.tabs.len()).sum()
}

fn closes(handle: WindowHandle<KimboWindow>, vcx: &VisualTestContext) -> usize {
    vcx.read(|cx| {
        cx.global::<WindowControls>()
            .calls_for(handle.into())
            .into_iter()
            .filter(|c| *c == WindowControl::Close)
            .count()
    })
}

/// The red light (and Window > Close): a change whose background write has
/// not run yet is on disk when the close returns, and the window was asked
/// to close. The light dispatches `CloseWindow` (`title_bar.rs` covers the
/// click); a simulated click runs the executor until parked, which would
/// run the queued write too, so the action is dispatched directly here.
#[gpui::test]
async fn red_light_saves_the_session_before_closing(cx: &mut TestAppContext) {
    let root = root("redlight");
    let own = root.join("own");
    install(cx, &root, &own);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, cx| window.dispatch_action(Box::new(NewTab), cx));
    assert_eq!(writes(handle, &mut vcx), (0, true), "write queued, not run");

    vcx.update(|window, cx| window.dispatch_action(Box::new(CloseWindow), cx));
    assert_eq!(closes(handle, &vcx), 1, "the window was asked to close");
    assert_eq!(saved_tabs(&own), 2, "both tabs saved before the close");
    assert_eq!(
        writes(handle, &mut vcx),
        (1, false),
        "one write, the close's"
    );
    vcx.run_until_parked();
    assert_eq!(writes(handle, &mut vcx), (1, false), "queued write skipped");
    assert!(!root.join("legacy").exists());
}

/// Closing the last tab closes the window and saves a session without that
/// tab, at once; no later autosave writes it back. The next start then
/// opens one fresh tab instead of the closed one.
#[gpui::test]
async fn closing_the_last_tab_saves_a_session_without_it(cx: &mut TestAppContext) {
    let root = root("lasttab");
    let own = root.join("own");
    install(cx, &root, &own);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, cx| window.dispatch_action(Box::new(NewTab), cx));
    vcx.run_until_parked();
    assert_eq!(saved_tabs(&own), 2);

    vcx.update(|window, cx| window.dispatch_action(Box::new(CloseTab), cx));
    vcx.run_until_parked();
    assert_eq!(saved_tabs(&own), 1);
    assert_eq!(closes(handle, &vcx), 0);

    vcx.update(|window, cx| window.dispatch_action(Box::new(CloseTab), cx));
    assert_eq!(closes(handle, &vcx), 1, "the last tab closes the window");
    assert_eq!(saved_tabs(&own), 0, "saved at once, without the closed tab");

    // The recording seam keeps the window alive: let the autosave tick and
    // any queued write run, and the closed tab must still not come back.
    vcx.executor().advance_clock(kimbo_next::AUTOSAVE_EVERY * 3);
    vcx.run_until_parked();
    assert_eq!(saved_tabs(&own), 0, "no autosave wrote the tab back");

    let next = Startup::load(
        DataPaths::new(root.join("legacy"), own.clone()),
        &Settings::defaults(),
    );
    assert_eq!(next.tabs, vec![None], "the next start opens one fresh tab");
    assert!(!root.join("legacy").exists());
}

/// No `KimboWindow` in the dispatch path (no window at all): Quit still
/// quits, through the app-level handler, and does not panic.
#[gpui::test]
fn quit_without_a_window_still_quits(cx: &mut TestAppContext) {
    let root = root("quit-nowin");
    install(cx, &root, &root.join("own"));
    cx.update(|cx| cx.dispatch_action(&Quit));
    assert_eq!(quits(cx), 1);
    assert!(!root.join("own").exists());
}

/// A write that fails on Quit (the data folder is unwritable) does not stop
/// the app from quitting.
#[gpui::test]
async fn quit_with_a_failing_write_still_quits(cx: &mut TestAppContext) {
    let root = root("quit-fail");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("blocker"), "x").unwrap();
    let own = root.join("blocker/own"); // under a regular file: writes fail
    install(cx, &root, &own);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, cx| window.dispatch_action(Box::new(NewTab), cx));
    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    assert_eq!(quits(&vcx), 1, "quit requested despite the failed write");
    assert_eq!(writes(handle, &mut vcx).0, 1, "the write was attempted");
    assert!(!own.exists());
}

/// A write fails (own folder unwritable), the folder becomes writable, and
/// the next autosave with no change since writes the session: a failed
/// write is not treated as saved.
#[gpui::test]
async fn failed_autosave_is_retried_on_the_next_tick(cx: &mut TestAppContext) {
    let root = root("retry");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("blocker"), "x").unwrap();
    let own = root.join("blocker/own");
    install(cx, &root, &own);
    let (handle, mut vcx) = open(cx).await;

    // A change: the new tab's autosave runs in the background and fails.
    handle
        .update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    vcx.run_until_parked();
    assert_eq!(writes(handle, &mut vcx), (1, false), "one failed write ran");
    assert!(!own.exists());

    // The folder becomes writable; nothing changes in the window. Bringing
    // the front tab to the front again is the autosave tick (it saves
    // whenever the snapshot differs from the last saved one).
    std::fs::remove_file(root.join("blocker")).unwrap();
    handle
        .update(&mut vcx, |root, window, cx| {
            let ix = root.tabs().active();
            root.activate_tab(ix, window, cx)
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        own.join("session.json").exists(),
        "the failed snapshot was written on the next tick"
    );
}

/// A fresh window (⌘N) in front, a change in the main window whose
/// background write has not run, then Quit within the autosave interval:
/// the main window's change is on disk when Quit returns, though Quit went
/// to the fresh window, and the fresh window keeps its own entry. Quit is dispatched directly: simulated keys run
/// the executor until parked, which would run the queued write too.
#[gpui::test]
async fn quit_saves_the_main_window_with_a_fresh_window_in_front(cx: &mut TestAppContext) {
    let root = root("quit-fresh-front");
    let own = root.join("own");
    install(cx, &root, &own);
    let (main, mut vcx) = open(cx).await;
    cx.update(|cx| cx.dispatch_action(&NewWindow));
    vcx.run_until_parked();
    let fresh = cx
        .update(|cx| cx.windows())
        .into_iter()
        .filter_map(|w| w.downcast::<KimboWindow>())
        .find(|w| *w != main)
        .expect("⌘N opened a window");
    let mut fresh_vcx = VisualTestContext::from_window(fresh.into(), cx);
    fresh_vcx.update(|window, _| window.activate_window());
    fresh_vcx.run_until_parked();
    assert!(!own.exists(), "nothing saved yet");

    main.update(&mut vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    assert_eq!(writes(main, &mut vcx), (0, true), "write queued, not run");

    fresh_vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    assert_eq!(quits(&vcx), 1, "the app asked to quit");
    // Each window keeps its own entry (Task 14): main's two tabs, the
    // fresh window's one.
    let saved = std::fs::read_to_string(own.join("session.json")).expect("session.json written");
    let session = kimbo_next::session::parse(saved.as_bytes()).expect("valid session");
    let tabs: Vec<(&str, usize)> = session
        .windows
        .iter()
        .map(|w| (w.key.as_str(), w.tabs.len()))
        .collect();
    assert_eq!(
        tabs,
        vec![("main", 2), ("win-2", 1)],
        "the main window's new tab was saved before quitting"
    );
}
