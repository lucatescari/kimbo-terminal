//! Sessions on the gpui test platform: what Quit and the periodic save put
//! on disk (the split tree, each pane's scrollback file), read back from
//! Kimbo Next's own folder the way the next launch reads it.
//!
//! Every pane runs a real `/bin/sh` with an empty `ENV` and a temporary
//! `HOME` ([`TerminalLaunch::isolated_sh`]); every store is under a temp
//! root, today's folder is `root/legacy` and must never appear.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use kimbo_next::data::DataPaths;
use kimbo_next::engine::conformance::row_text;
use kimbo_next::panes::SplitDirection;
use kimbo_next::session::book::SCROLLBACK_EVERY;
use kimbo_next::session::{scrollback_file, SessionFile, ShapeNode};
use kimbo_next::settings::model::Settings;
use kimbo_next::startup::Startup;
use kimbo_next::{
    open_main_window, KimboWindow, Quit, QuitRequests, SplitRight, TerminalView, WindowControls,
};

const OUTPUT_WAIT: Duration = Duration::from_secs(10);

struct TempRoot(PathBuf);
impl gpui::Global for TempRoot {}
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "kimbo-next-test-sessions-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn data(root: &Path) -> DataPaths {
    DataPaths::new(root.join("legacy"), root.join("own"))
}

fn install(cx: &mut TestAppContext, root: &Path) {
    // The panes' reader threads wake the views from outside the test
    // scheduler.
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(WindowControls::recording());
        cx.set_global(QuitRequests::default());
        kimbo_next::init(cx);
        cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(root.join("home")));
        cx.set_global(Startup::load(data(root), &Settings::defaults()));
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

fn views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(root.tabs().active());
            panes
                .ids()
                .into_iter()
                .map(|id| panes.view(id).expect("pane").clone())
                .collect()
        })
        .expect("window open")
}

fn type_line(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    let ok = vcx.update(|_, cx| view.read(cx).pane().write(format!("{line}\n").as_bytes()));
    assert!(ok, "the pane took the input");
}

/// Every row the engine holds, history first.
fn engine_rows(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<String> {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        let top = -(engine.history_len() as isize);
        (top..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

/// Waits until a row of `view` reads exactly `text` (program output, not
/// the echoed command line).
fn wait_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, text: &str) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        vcx.run_until_parked();
        let rows = engine_rows(vcx, view);
        if rows.iter().any(|r| r.trim_end() == text) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the engine never held a row {text:?}: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn saved(root: &Path) -> SessionFile {
    let bytes = std::fs::read(root.join("own/session.json")).expect("own session.json");
    kimbo_next::session::parse(&bytes).expect("session parses")
}

fn leaf_names(tree: &ShapeNode) -> Vec<Option<String>> {
    tree.leaves()
        .into_iter()
        .map(|l| match l {
            ShapeNode::Leaf { scrollback, .. } => scrollback.clone(),
            _ => unreachable!(),
        })
        .collect()
}

fn decoded(root: &Path, name: &str) -> String {
    let raw = scrollback_file::read(&data(root), name).expect("the scrollback file decodes");
    String::from_utf8(raw).expect("utf-8")
}

/// One window split right; the left pane printed `left-marker` in red, the
/// right `right-marker`. Quit writes a Right split with two leaves, each
/// naming a scrollback file in own `sessions/` that decodes to that pane's
/// output with its colour.
#[gpui::test]
async fn quit_writes_splits_and_scrollback(cx: &mut TestAppContext) {
    let root = root("quit-splits");
    install(cx, &root);
    let (handle, mut vcx) = open(cx).await;
    vcx.update(|window, cx| window.dispatch_action(Box::new(SplitRight), cx));
    vcx.run_until_parked();
    let panes = views(&mut vcx, handle);
    assert_eq!(panes.len(), 2, "split into two panes");
    let (left, right) = (&panes[0], &panes[1]);
    type_line(
        &mut vcx,
        left,
        "printf '\\033[31m%s\\033[0m\\n' left-marker",
    );
    type_line(&mut vcx, right, "printf '%s\\n' right-marker");
    wait_row(&mut vcx, left, "left-marker");
    wait_row(&mut vcx, right, "right-marker");

    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let session = saved(&root);
    let tab = &session.windows[0].tabs[0];
    let ShapeNode::Split {
        direction,
        first,
        second,
        ..
    } = &tab.tree
    else {
        panic!("a split tree was saved: {:#?}", tab.tree);
    };
    assert_eq!(*direction, SplitDirection::Right);
    assert!(matches!(**first, ShapeNode::Leaf { .. }));
    assert!(matches!(**second, ShapeNode::Leaf { .. }));
    let names = leaf_names(&tab.tree);
    let left_file = decoded(&root, names[0].as_deref().expect("left scrollback"));
    let right_file = decoded(&root, names[1].as_deref().expect("right scrollback"));
    // Task 10 writes palette colours as `38;5;n`: red is `\x1b[0;38;5;1m`.
    assert!(
        left_file.contains("\x1b[0;38;5;1mleft-marker"),
        "the left file has the red marker: {left_file:?}"
    );
    assert!(right_file.contains("right-marker"), "{right_file:?}");
    assert!(!left_file.contains("right-marker"));
    assert!(
        !root.join("legacy").exists(),
        "today's folder is never created"
    );
}

fn ksb_files(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join("own/sessions"))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".ksb"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Runs the periodic scrollback save (the clock passes its interval).
fn periodic_save(vcx: &mut VisualTestContext) {
    vcx.executor()
        .advance_clock(SCROLLBACK_EVERY + Duration::from_secs(1));
    vcx.run_until_parked();
}

/// After a periodic save, a pane that printed nothing since keeps its file:
/// the next periodic save writes no new `.ksb` file and the session names
/// the same files.
#[gpui::test]
async fn idle_panes_are_not_rewritten(cx: &mut TestAppContext) {
    let root = root("idle");
    install(cx, &root);
    let (handle, mut vcx) = open(cx).await;
    let pane = views(&mut vcx, handle).remove(0);
    type_line(&mut vcx, &pane, "printf '%s\\n' idle-marker");
    wait_row(&mut vcx, &pane, "idle-marker");
    // Let the shell's prompt land before the first save.
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();

    periodic_save(&mut vcx);
    let files = ksb_files(&root);
    assert_eq!(files.len(), 1, "the first periodic save wrote the pane");
    let names = leaf_names(&saved(&root).windows[0].tabs[0].tree);
    assert_eq!(names, vec![Some(files[0].clone())]);

    periodic_save(&mut vcx);
    assert_eq!(ksb_files(&root), files, "no new file for an idle pane");
    assert_eq!(leaf_names(&saved(&root).windows[0].tabs[0].tree), names);
}

/// Ruling T10-a: on the alternate screen the engine shows no main-screen
/// history, so a pane in vim or less keeps its last main-screen file. Main
/// content, a save, the alternate screen with output of its own, a save,
/// then Quit: the session still names a file holding the main content.
#[gpui::test]
async fn alt_screen_keeps_the_last_main_screen_scrollback(cx: &mut TestAppContext) {
    let root = root("alt");
    install(cx, &root);
    let (handle, mut vcx) = open(cx).await;
    let pane = views(&mut vcx, handle).remove(0);
    type_line(&mut vcx, &pane, "printf '%s\\n' main-marker");
    wait_row(&mut vcx, &pane, "main-marker");
    periodic_save(&mut vcx);
    let main_file = |root: &Path| {
        let names = leaf_names(&saved(root).windows[0].tabs[0].tree);
        decoded(root, names[0].as_deref().expect("a scrollback file"))
    };
    assert!(main_file(&root).contains("main-marker"));

    type_line(&mut vcx, &pane, "printf '\\033[?1049h%s\\n' alt-stuff");
    wait_row(&mut vcx, &pane, "alt-stuff");
    let on_alt = vcx.update(|_, cx| pane.read(cx).pane().engine().alt_screen());
    assert!(on_alt, "the pane is on the alternate screen");

    periodic_save(&mut vcx);
    let kept = main_file(&root);
    assert!(
        kept.contains("main-marker"),
        "periodic save kept it: {kept:?}"
    );
    assert!(!kept.contains("alt-stuff"));

    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let kept = main_file(&root);
    assert!(kept.contains("main-marker"), "Quit kept it: {kept:?}");
}

/// T12 review: closing one of two session windows. The close returns at
/// once (no scrollback is serialised for it), its entry leaves the
/// session (today's Kimbo keeps only windows open at quit), its engine
/// and PTY are let go, and Quit later neither names nor serialises it.
/// The window left open keeps its entry.
#[gpui::test]
async fn closing_one_of_two_windows_drops_it_without_waiting(cx: &mut TestAppContext) {
    let root = root("close-one");
    install(cx, &root);
    // Real closes: the recording seam would keep the window alive.
    cx.update(|cx| cx.set_global(WindowControls::Native));
    let (a, mut vcx_a) = open(cx).await;
    let (b, mut vcx_b) = open(cx).await;
    let pane_a = views(&mut vcx_a, a).remove(0);
    let pane_b = views(&mut vcx_b, b).remove(0);
    type_line(&mut vcx_a, &pane_a, "printf '%s\\n' window-a-marker");
    type_line(&mut vcx_b, &pane_b, "printf '%s\\n' window-b-marker");
    wait_row(&mut vcx_a, &pane_a, "window-a-marker");
    wait_row(&mut vcx_b, &pane_b, "window-b-marker");
    let probe_b = vcx_b.update(|_, cx| pane_b.read(cx).pane().handle().probe());
    drop(pane_b);
    let files_before = ksb_files(&root);

    let started = Instant::now();
    vcx_b.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::CloseWindow), cx));
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(300),
        "the close did not wait for a save: {took:?}"
    );
    assert_eq!(
        ksb_files(&root),
        files_before,
        "no scrollback serialised for the closing window"
    );
    // Let the background write and the window's teardown run.
    let deadline = Instant::now() + OUTPUT_WAIT;
    while probe_b.alive() {
        vcx_a.run_until_parked();
        assert!(Instant::now() < deadline, "window B's engine is still held");
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx_a.run_until_parked();

    vcx_a.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let session = saved(&root);
    assert_eq!(session.windows.len(), 1, "only window A: {session:#?}");
    let names = leaf_names(&session.windows[0].tabs[0].tree);
    let file = decoded(&root, names[0].as_deref().expect("A's scrollback"));
    assert!(file.contains("window-a-marker"), "{file:?}");
    for name in ksb_files(&root) {
        let raw = decoded(&root, &name);
        assert!(
            !raw.contains("window-b-marker"),
            "Quit serialised the closed window into {name}"
        );
    }
}
