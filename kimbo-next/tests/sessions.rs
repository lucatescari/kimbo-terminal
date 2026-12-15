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

// Restore at launch (Task 13).

fn write_session(root: &Path, json: serde_json::Value) {
    let dir = root.join("own");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("session.json"), serde_json::to_vec(&json).unwrap()).unwrap();
}

fn write_scrollback(root: &Path, name: &str, raw: &[u8]) {
    scrollback_file::write(&data(root), name, raw).expect("scrollback written");
}

fn dir(root: &Path, name: &str) -> PathBuf {
    let d = root.join("dirs").join(name);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn leaf(cwd: &Path, scrollback: Option<&str>) -> serde_json::Value {
    serde_json::json!({"kind": "leaf", "cwd": cwd.to_str().unwrap(), "scrollback": scrollback})
}

fn split(
    direction: &str,
    ratio: f32,
    a: serde_json::Value,
    b: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({"kind": "split", "direction": direction, "ratio": ratio, "first": a, "second": b})
}

fn tab(tree: serde_json::Value, focused_leaf: usize) -> serde_json::Value {
    serde_json::json!({"name": "t", "focusedLeaf": focused_leaf, "tree": tree})
}

/// Opens the launch's windows as `run` does, in the order they opened.
async fn open_launch(cx: &mut TestAppContext) -> Vec<WindowHandle<KimboWindow>> {
    let handles = cx
        .update(kimbo_next::open_launch_windows)
        .await
        .expect("the launch windows open");
    cx.run_until_parked();
    handles
}

fn kimbo_windows(cx: &mut TestAppContext) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .collect()
    })
}

fn tab_views(
    cx: &mut TestAppContext,
    handle: WindowHandle<KimboWindow>,
    ix: usize,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(cx, |root, _, _| {
            let panes = root.tabs().panes(ix);
            panes
                .ids()
                .into_iter()
                .map(|id| panes.view(id).expect("pane").clone())
                .collect()
        })
        .expect("window open")
}

fn rows_of(cx: &mut TestAppContext, view: &Entity<TerminalView>) -> Vec<String> {
    cx.update(|cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        let top = -(engine.history_len() as isize);
        (top..rows as isize)
            .map(|y| {
                row_text(&**engine, y)
                    .unwrap_or_default()
                    .trim_end()
                    .to_string()
            })
            .collect()
    })
}

/// Waits until some row of `view` satisfies `pred`; returns the rows.
fn wait_rows(
    cx: &mut TestAppContext,
    view: &Entity<TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        let rows = rows_of(cx, view);
        if pred(&rows) {
            return rows;
        }
        assert!(Instant::now() < deadline, "never {what}: {rows:#?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const SEPARATOR_ROW: &str = "─── restored from last session ───";

/// The separator's row; in a narrow pane its end wraps onto the next row.
fn is_separator(row: &str) -> bool {
    row.starts_with("─── restored from last session")
}

fn strip_cwds(n: &ShapeNode) -> ShapeNode {
    match n {
        ShapeNode::Leaf { .. } => ShapeNode::leaf(None),
        ShapeNode::Split {
            direction,
            ratio,
            first,
            second,
        } => ShapeNode::Split {
            direction: *direction,
            ratio: *ratio,
            first: Box::new(strip_cwds(first)),
            second: Box::new(strip_cwds(second)),
        },
    }
}

/// The session of `restores_every_window_with_splits`: main has two
/// tabs, the second `Right(A, Down(B, C))` at 0.3 and 0.6 with C focused
/// and in front; win-2 has one tab and was in front last.
fn two_window_session(root: &Path) -> serde_json::Value {
    let (a, b, c, w) = (
        dir(root, "a"),
        dir(root, "b"),
        dir(root, "c"),
        dir(root, "w"),
    );
    write_scrollback(root, "main-7-1.ksb", b"alpha-marker\r\n");
    serde_json::json!({
        "version": 2,
        "savedAt": 1,
        "focused": "win-2",
        "windows": [
            {"key": "main", "activeTab": 1, "tabs": [
                tab(leaf(&a, None), 0),
                tab(split("right", 0.3, leaf(&a, Some("main-7-1.ksb")),
                    split("down", 0.6, leaf(&b, None), leaf(&c, None))), 2),
            ]},
            {"key": "win-2", "activeTab": 0, "tabs": [tab(leaf(&w, None), 0)]},
        ]
    })
}

#[gpui::test]
async fn restores_every_window_with_splits(cx: &mut TestAppContext) {
    let root = root("restore-splits");
    write_session(&root, two_window_session(&root));
    install(cx, &root);
    open_launch(cx).await;

    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 2, "one window per saved window");
    let key_of = |cx: &mut TestAppContext, w: WindowHandle<KimboWindow>| {
        w.update(cx, |root, _, _| root.key().to_string()).unwrap()
    };
    let main = *windows
        .iter()
        .find(|w| key_of(cx, **w) == "main")
        .expect("main");
    let win2 = *windows
        .iter()
        .find(|w| key_of(cx, **w) == "win-2")
        .expect("win-2");
    let (tabs, active, shape, focused_ix) = main
        .update(cx, |root, _, _| {
            let tabs = root.tabs();
            let panes = tabs.panes(1);
            let focused = panes.ids().iter().position(|id| *id == panes.active());
            (
                tabs.len(),
                tabs.active(),
                panes.tree().shape(|_| ShapeNode::leaf(None)),
                focused,
            )
        })
        .unwrap();
    assert_eq!(tabs, 2);
    assert_eq!(active, 1, "main's second tab is in front");
    let expected = ShapeNode::Split {
        direction: SplitDirection::Right,
        ratio: 0.3,
        first: Box::new(ShapeNode::leaf(None)),
        second: Box::new(ShapeNode::Split {
            direction: SplitDirection::Down,
            ratio: 0.6,
            first: Box::new(ShapeNode::leaf(None)),
            second: Box::new(ShapeNode::leaf(None)),
        }),
    };
    assert_eq!(strip_cwds(&shape), expected, "directions and ratios kept");
    assert_eq!(focused_ix, Some(2), "pane C is focused");
    let win2_tabs = win2.update(cx, |root, _, _| root.tabs().len()).unwrap();
    assert_eq!(win2_tabs, 1, "win-2 has its one tab");
    // Each pane starts in its saved folder.
    let views = tab_views(cx, main, 1);
    for (view, name) in views.iter().zip(["a", "b", "c"]) {
        let want = std::fs::canonicalize(root.join("dirs").join(name)).unwrap();
        let start = cx.update(|cx| view.read(cx).pane().start_cwd());
        assert_eq!(start, Some(want), "pane in {name}");
    }
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(win2.into()),
        "the window in front last is in front"
    );
    assert!(!root.join("legacy").exists(), "today's folder untouched");
}

#[gpui::test]
async fn restored_pane_shows_scrollback_then_separator_then_prompt(cx: &mut TestAppContext) {
    let root = root("restore-separator");
    write_session(&root, two_window_session(&root));
    install(cx, &root);
    let handles = open_launch(cx).await;
    let pane_a = tab_views(cx, handles[0], 1).remove(0);
    let rows = wait_rows(cx, &pane_a, "a prompt under the separator", |rows| {
        let Some(sep) = rows.iter().position(|r| is_separator(r)) else {
            return false;
        };
        rows[sep + 1..].iter().any(|r| r.ends_with('$'))
    });
    let marker = rows
        .iter()
        .position(|r| r == "alpha-marker")
        .expect("marker");
    let sep = rows.iter().position(|r| is_separator(r)).unwrap();
    assert!(
        marker < sep,
        "the scrollback is above the separator: {rows:#?}"
    );
    // A pane with no saved scrollback gets no separator.
    let pane_b = tab_views(cx, handles[0], 1).remove(1);
    let rows_b = wait_rows(cx, &pane_b, "a prompt", |rows| {
        rows.iter().any(|r| r.ends_with('$'))
    });
    assert!(
        !rows_b.iter().any(|r| r.contains("restored from")),
        "{rows_b:#?}"
    );
}

/// A shell that records every byte it is sent to `log` and prints
/// nothing.
fn recording_shell(root: &Path) -> (PathBuf, PathBuf) {
    let script = root.join("record.sh");
    let log = root.join("input.log");
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(
        &script,
        "#!/bin/sh\nstty raw -echo\nexec cat > \"$KIMBO_TEST_INPUT_LOG\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, log)
}

#[gpui::test]
async fn preload_sends_nothing_to_the_shell(cx: &mut TestAppContext) {
    let root = root("restore-hostile");
    let a = dir(&root, "a");
    write_scrollback(
        &root,
        "main-3-0.ksb",
        b"hostile-start\r\n\x1b[6n\x1b[c\x1b[>c\x1b]10;?\x07\x1b]11;?\x1b\\\x1b[?u\x1bP+q544e\x1b\\\x1b]52;c;cHduZWQ=\x07\x1b]2;owned-title\x07echo pwned\r\n",
    );
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "activeTab": 0, "tabs": [tab(leaf(&a, Some("main-3-0.ksb")), 0)]}
        ]}),
    );
    install(cx, &root);
    let (script, log) = recording_shell(&root);
    cx.update(|cx| {
        let mut launch = kimbo_next::TerminalLaunch::isolated_sh(root.join("home"));
        launch.pane.shell = Some(script.display().to_string());
        launch
            .pane
            .env
            .push(("KIMBO_TEST_INPUT_LOG".into(), log.display().to_string()));
        cx.set_global(launch);
    });
    let handles = open_launch(cx).await;
    let pane = tab_views(cx, handles[0], 0).remove(0);
    let deadline = Instant::now() + OUTPUT_WAIT;
    while !log.exists() {
        assert!(
            Instant::now() < deadline,
            "the recording shell never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    let input = std::fs::read(&log).unwrap();
    assert!(
        input.is_empty(),
        "the shell was sent {:?}",
        String::from_utf8_lossy(&input)
    );
    let rows = rows_of(cx, &pane);
    assert!(rows.iter().any(|r| r == "hostile-start"), "{rows:#?}");
    assert!(rows.iter().any(|r| r == SEPARATOR_ROW), "{rows:#?}");
    assert!(!rows.iter().any(|r| r == "pwned"), "nothing ran: {rows:#?}");
    let label = handles[0]
        .update(cx, |root, _, _| root.tabs().label(0))
        .unwrap();
    assert_ne!(label, "owned-title", "no title from the replay");
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard()),
        None,
        "no clipboard write from the replay"
    );
}

#[gpui::test]
async fn bad_scrollback_restores_the_pane_without_it(cx: &mut TestAppContext) {
    let root = root("restore-bad");
    let (a, b) = (dir(&root, "a"), dir(&root, "b"));
    write_scrollback(&root, "main-4-0.ksb", b"secret-marker\r\n");
    let path = root.join("own/sessions/main-4-0.ksb");
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "activeTab": 0, "tabs": [tab(split("right", 0.5,
                leaf(&a, Some("main-4-0.ksb")),
                leaf(&b, Some("main-4-1.ksb"))), 0)]}
        ]}),
    );
    install(cx, &root);
    let handles = open_launch(cx).await;
    let views = tab_views(cx, handles[0], 0);
    assert_eq!(
        views.len(),
        2,
        "both panes open: damaged file and missing file"
    );
    for (view, name) in views.iter().zip(["a", "b"]) {
        let rows = wait_rows(cx, view, "a prompt", |rows| {
            rows.iter().any(|r| r.ends_with('$'))
        });
        assert!(
            !rows.iter().any(|r| r.contains("restored from")),
            "{name}: {rows:#?}"
        );
        assert!(
            !rows.iter().any(|r| r.contains("secret-marker")),
            "{rows:#?}"
        );
        let want = std::fs::canonicalize(root.join("dirs").join(name)).unwrap();
        let start = cx.update(|cx| view.read(cx).pane().start_cwd());
        assert_eq!(start, Some(want), "pane {name} in its folder");
    }
}

#[gpui::test]
async fn startup_home_ignores_the_saved_windows(cx: &mut TestAppContext) {
    let root = root("restore-home");
    write_session(&root, two_window_session(&root));
    let before = std::fs::read(root.join("own/session.json")).unwrap();
    install(cx, &root);
    let mut settings = Settings::defaults();
    settings.prefs.startup = kimbo_next::settings::model::OpenOnLaunch::Home;
    let home = cx.update(|cx| {
        let startup = Startup::load(data(&root), &settings);
        let home = startup.home.clone();
        cx.set_global(startup);
        home
    });
    let handles = open_launch(cx).await;
    assert_eq!(handles.len(), 1);
    assert_eq!(kimbo_windows(cx).len(), 1, "one window");
    let views = tab_views(cx, handles[0], 0);
    let tabs = handles[0]
        .update(cx, |root, _, _| root.tabs().len())
        .unwrap();
    assert_eq!((tabs, views.len()), (1, 1), "one tab, one pane");
    let start = cx.update(|cx| views[0].read(cx).pane().start_cwd());
    assert_eq!(
        start,
        home.map(|h| std::fs::canonicalize(h).unwrap()),
        "at home"
    );
    cx.executor().advance_clock(kimbo_next::AUTOSAVE_EVERY * 3);
    cx.run_until_parked();
    assert_eq!(
        std::fs::read(root.join("own/session.json")).unwrap(),
        before,
        "session.json is not rewritten before the first change"
    );
}

/// Today's Kimbo's v1 session in today's folder: both windows open, and
/// today's folder is only read.
#[gpui::test]
async fn restore_from_todays_session_is_read_only(cx: &mut TestAppContext) {
    let root = root("restore-legacy");
    let (a, w) = (dir(&root, "a"), dir(&root, "w"));
    let legacy = root.join("legacy");
    std::fs::create_dir_all(&legacy).unwrap();
    let json = format!(
        r#"{{"version":1,"windows":{{"main":{{"tabs":[{{"cwd":"{}","name":"a"}}],"activeIndex":0,"savedAt":5}},"win-2":{{"tabs":[{{"cwd":"{}","name":"w"}}],"activeIndex":0,"savedAt":4}}}}}}"#,
        a.display(),
        w.display()
    );
    std::fs::write(legacy.join("session.json"), &json).unwrap();
    let listing = |p: &Path| {
        let mut v: Vec<_> = std::fs::read_dir(p)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name(), e.metadata().unwrap().modified().unwrap())
            })
            .collect();
        v.sort();
        v
    };
    let before = listing(&legacy);
    install(cx, &root);
    open_launch(cx).await;
    assert_eq!(kimbo_windows(cx).len(), 2, "both of today's windows");
    cx.executor().advance_clock(kimbo_next::AUTOSAVE_EVERY * 3);
    cx.run_until_parked();
    assert_eq!(listing(&legacy), before, "today's folder unchanged");
    assert_eq!(
        std::fs::read_to_string(legacy.join("session.json")).unwrap(),
        json
    );
}

/// Window bounds: a window saved where a display still shows it opens
/// there; one saved on a display that is gone opens on screen at the
/// default size, centred. Quit saves where each window is.
#[gpui::test]
async fn window_bounds_restore_on_screen_and_save(cx: &mut TestAppContext) {
    let root = root("restore-bounds");
    let (a, w) = (dir(&root, "a"), dir(&root, "w"));
    let bounds = |x: f32, y: f32, width: f32, height: f32| serde_json::json!({"x": x, "y": y, "width": width, "height": height, "fullscreen": false});
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "bounds": bounds(100.0, 80.0, 700.0, 500.0), "activeTab": 0,
             "tabs": [tab(leaf(&a, None), 0)]},
            {"key": "win-2", "bounds": bounds(5000.0, 100.0, 800.0, 600.0), "activeTab": 0,
             "tabs": [tab(leaf(&w, None), 0)]},
        ]}),
    );
    install(cx, &root);
    let handles = open_launch(cx).await;
    let display = cx.update(|cx| cx.primary_display().expect("a display").visible_bounds());
    let at = |cx: &mut TestAppContext, h: WindowHandle<KimboWindow>| {
        h.update(cx, |_, window, _| window.bounds()).unwrap()
    };
    let main = at(cx, handles[0]);
    assert_eq!(
        (
            main.origin.x,
            main.origin.y,
            main.size.width,
            main.size.height
        ),
        (
            gpui::px(100.0),
            gpui::px(80.0),
            gpui::px(700.0),
            gpui::px(500.0)
        ),
        "main where it was"
    );
    let off = at(cx, handles[1]);
    assert!(
        display.contains(&off.origin) && display.contains(&off.bottom_right()),
        "win-2 opens on screen: {off:?} in {display:?}"
    );
    assert_eq!(
        (off.size.width, off.size.height),
        (gpui::px(900.0), gpui::px(600.0)),
        "the default size"
    );
    assert_eq!(off.center(), display.center(), "centred");

    let mut vcx = VisualTestContext::from_window(handles[0].into(), cx);
    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let session = saved(&root);
    let b = session.windows[0].bounds.expect("main's bounds saved");
    assert_eq!((b.x, b.y, b.width, b.height), (100.0, 80.0, 700.0, 500.0));
    assert!(session.windows[1].bounds.is_some(), "win-2's bounds saved");
}

/// The launch replays at most `Startup::restore_budget` bytes of
/// scrollback, all panes together: a session naming more opens the rest
/// without theirs.
#[gpui::test]
async fn restore_stops_replaying_past_the_launch_budget(cx: &mut TestAppContext) {
    let root = root("restore-budget");
    let a = dir(&root, "a");
    write_scrollback(&root, "main-5-0.ksb", b"first-mark\r\n");
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "activeTab": 0, "tabs": [tab(split("down", 0.5,
                leaf(&a, Some("main-5-0.ksb")),
                leaf(&a, Some("main-5-0.ksb"))), 0)]}
        ]}),
    );
    install(cx, &root);
    cx.update(|cx| cx.global_mut::<Startup>().restore_budget = 20);
    let handles = open_launch(cx).await;
    let views = tab_views(cx, handles[0], 0);
    let first = rows_of(cx, &views[0]);
    let second = rows_of(cx, &views[1]);
    assert!(first.iter().any(|r| r == "first-mark"), "{first:#?}");
    assert!(!second.iter().any(|r| r == "first-mark"), "{second:#?}");
    assert!(
        !second.iter().any(|r| r.contains("restored from")),
        "{second:#?}"
    );
}

// A session per window (Task 14).

/// ⌘N in `from`'s window: the window it opened.
fn cmd_n(cx: &mut TestAppContext, from: &mut VisualTestContext) -> WindowHandle<KimboWindow> {
    let before = kimbo_windows(cx);
    from.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::NewWindow), cx));
    from.run_until_parked();
    kimbo_windows(cx)
        .into_iter()
        .find(|w| !before.contains(w))
        .expect("⌘N opened a window")
}

fn key_of(cx: &mut TestAppContext, w: WindowHandle<KimboWindow>) -> String {
    w.update(cx, |root, _, _| root.key().to_string()).unwrap()
}

/// Every leaf's folder in the saved window, all tabs.
fn saved_cwds(window: &kimbo_next::session::WindowEntry) -> Vec<String> {
    window
        .tabs
        .iter()
        .flat_map(|t| t.tree.leaves())
        .filter_map(|l| match l {
            ShapeNode::Leaf { cwd, .. } => cwd.clone(),
            _ => None,
        })
        .collect()
}

fn holds(cwds: &[String], name: &str) -> bool {
    let tail = format!("/dirs/{name}");
    cwds.iter().any(|c| c.ends_with(&tail))
}

/// Waits until own session.json satisfies `pred`.
fn wait_saved(
    cx: &mut TestAppContext,
    root: &Path,
    what: &str,
    pred: impl Fn(&SessionFile) -> bool,
) -> SessionFile {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        cx.run_until_parked();
        if root.join("own/session.json").exists() {
            let session = saved(root);
            if pred(&session) {
                return session;
            }
            assert!(Instant::now() < deadline, "never {what}: {session:#?}");
        } else {
            assert!(Instant::now() < deadline, "never {what}: no session.json");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// main and a ⌘N window (win-2) each open a tab in a folder of its own in
/// the same tick; after the 2 s autosave session.json holds both windows,
/// each with its own folder and not the other's.
#[gpui::test]
async fn two_windows_save_both_entries(cx: &mut TestAppContext) {
    let root = root("two-windows");
    install(cx, &root);
    let (main, mut vcx) = open(cx).await;
    let win2 = cmd_n(cx, &mut vcx);
    assert_eq!(key_of(cx, main), "main");
    assert_eq!(key_of(cx, win2), "win-2");
    let (a, b) = (dir(&root, "a"), dir(&root, "b"));
    cx.update(|cx| {
        main.update(cx, |root, window, cx| root.new_tab_in(Some(a), window, cx))
            .unwrap();
        win2.update(cx, |root, window, cx| root.new_tab_in(Some(b), window, cx))
            .unwrap();
    });
    cx.executor()
        .advance_clock(kimbo_next::AUTOSAVE_EVERY + Duration::from_millis(100));
    let session = wait_saved(cx, &root, "two windows saved", |s| s.windows.len() == 2);
    let keys: Vec<&str> = session.windows.iter().map(|w| w.key.as_str()).collect();
    assert_eq!(keys, vec!["main", "win-2"]);
    let (m, w) = (
        saved_cwds(&session.windows[0]),
        saved_cwds(&session.windows[1]),
    );
    assert_eq!(session.windows[0].tabs.len(), 2, "main: {m:?}");
    assert_eq!(session.windows[1].tabs.len(), 2, "win-2: {w:?}");
    assert!(holds(&m, "a") && !holds(&m, "b"), "main's folders: {m:?}");
    assert!(holds(&w, "b") && !holds(&w, "a"), "win-2's folders: {w:?}");
    assert!(!root.join("legacy").exists(), "today's folder untouched");
}

/// Closing win-2 (CloseWindow) while main stays open drops win-2 from
/// session.json and leaves main's tabs as they were; Quit then still saves
/// main.
#[gpui::test]
async fn closing_one_window_keeps_the_other(cx: &mut TestAppContext) {
    let root = root("close-keeps-other");
    install(cx, &root);
    cx.update(|cx| cx.set_global(WindowControls::Native));
    let (main, mut vcx) = open(cx).await;
    let win2 = cmd_n(cx, &mut vcx);
    let mut vcx2 = VisualTestContext::from_window(win2.into(), cx);
    let (a, b) = (dir(&root, "a"), dir(&root, "b"));
    cx.update(|cx| {
        main.update(cx, |root, window, cx| root.new_tab_in(Some(a), window, cx))
            .unwrap();
        win2.update(cx, |root, window, cx| root.new_tab_in(Some(b), window, cx))
            .unwrap();
    });
    let before = wait_saved(cx, &root, "both windows saved", |s| s.windows.len() == 2);
    let main_before = before.windows[0].clone();
    assert_eq!(main_before.key, "main");

    vcx2.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::CloseWindow), cx));
    let after = wait_saved(cx, &root, "win-2 dropped", |s| s.windows.len() == 1);
    assert_eq!(after.windows[0].key, "main");
    assert_eq!(
        after.windows[0].tabs, main_before.tabs,
        "main's tabs unchanged"
    );
    assert_eq!(kimbo_windows(cx), vec![main], "win-2 closed, main open");

    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let quit = saved(&root);
    let keys: Vec<&str> = quit.windows.iter().map(|w| w.key.as_str()).collect();
    assert_eq!(keys, vec!["main"], "Quit keeps main: {quit:#?}");
    let m = saved_cwds(&quit.windows[0]);
    assert!(holds(&m, "a") && !holds(&m, "b"), "main's folders: {m:?}");
}

/// The red light on the only window (the app quits next): its entry stays
/// in session.json, as Quit leaves it.
#[gpui::test]
async fn last_window_close_keeps_its_entry(cx: &mut TestAppContext) {
    let root = root("last-close");
    install(cx, &root);
    cx.update(|cx| cx.set_global(WindowControls::Native));
    let (main, mut vcx) = open(cx).await;
    let a = dir(&root, "a");
    main.update(&mut vcx, |root, window, cx| {
        root.new_tab_in(Some(a), window, cx)
    })
    .unwrap();
    vcx.update(|window, cx| window.dispatch_action(Box::new(kimbo_next::CloseWindow), cx));
    let session = saved(&root);
    assert_eq!(session.windows.len(), 1, "{session:#?}");
    assert_eq!(session.windows[0].key, "main");
    assert_eq!(session.windows[0].tabs.len(), 2);
    assert!(holds(&saved_cwds(&session.windows[0]), "a"));
}

/// After restoring main and win-2, ⌘N opens win-3, and a second ⌘N win-4;
/// each saves under its own key, and the restored windows keep theirs.
#[gpui::test]
async fn new_window_after_restore_gets_a_free_key(cx: &mut TestAppContext) {
    let root = root("free-key");
    write_session(&root, two_window_session(&root));
    install(cx, &root);
    let restored = open_launch(cx).await;
    let main = restored[0];
    let mut vcx = VisualTestContext::from_window(main.into(), cx);
    let win3 = cmd_n(cx, &mut vcx);
    assert_eq!(key_of(cx, win3), "win-3");
    let win4 = cmd_n(cx, &mut vcx);
    assert_eq!(key_of(cx, win4), "win-4");
    let (c, d) = (dir(&root, "w3"), dir(&root, "w4"));
    cx.update(|cx| {
        win3.update(cx, |root, window, cx| root.new_tab_in(Some(c), window, cx))
            .unwrap();
        win4.update(cx, |root, window, cx| root.new_tab_in(Some(d), window, cx))
            .unwrap();
    });
    let session = wait_saved(cx, &root, "four windows saved", |s| s.windows.len() == 4);
    let keys: Vec<&str> = session.windows.iter().map(|w| w.key.as_str()).collect();
    assert_eq!(keys, vec!["main", "win-2", "win-3", "win-4"]);
    assert_eq!(session.windows[0].tabs.len(), 2, "main keeps its two tabs");
    assert!(
        holds(&saved_cwds(&session.windows[1]), "w"),
        "win-2's folder"
    );
    assert!(holds(&saved_cwds(&session.windows[2]), "w3"));
    assert!(!holds(&saved_cwds(&session.windows[2]), "w4"));
    assert!(holds(&saved_cwds(&session.windows[3]), "w4"));
}

// T13 follow-ups.

/// Once the launch budget is spent, later leaves read no scrollback file:
/// only the first file (12 bytes, budget 20) is read and decoded; five
/// leaves naming a 102-byte file read nothing.
#[gpui::test]
async fn restore_reads_no_files_past_the_launch_budget(cx: &mut TestAppContext) {
    let root = root("restore-no-reads");
    let a = dir(&root, "a");
    write_scrollback(&root, "main-5-0.ksb", b"first-mark\r\n");
    let mut big = vec![b'x'; 100];
    big.extend_from_slice(b"\r\n");
    write_scrollback(&root, "main-5-1.ksb", &big);
    let mut tabs = vec![tab(leaf(&a, Some("main-5-0.ksb")), 0)];
    tabs.extend((0..5).map(|_| tab(leaf(&a, Some("main-5-1.ksb")), 0)));
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "activeTab": 0, "tabs": tabs}
        ]}),
    );
    install(cx, &root);
    cx.update(|cx| cx.global_mut::<Startup>().restore_budget = 20);
    let before = scrollback_file::file_reads_on_this_thread();
    let handles = open_launch(cx).await;
    let reads = scrollback_file::file_reads_on_this_thread() - before;
    assert_eq!(reads, 1, "only the file within the budget was read");
    let tab_count = handles[0]
        .update(cx, |root, _, _| root.tabs().len())
        .unwrap();
    assert_eq!(tab_count, 6, "every tab still opens");
    let first_view = tab_views(cx, handles[0], 0).remove(0);
    let first = wait_rows(cx, &first_view, "first-mark shown", |rows| {
        rows.iter().any(|r| r == "first-mark")
    });
    assert!(!first.is_empty());
}

/// A session with more panes than the launch cap (4 here; 256 in the app)
/// spawns exactly the cap: the first tab's three panes, the second tab cut
/// to its first pane, the third tab dropped.
#[gpui::test]
async fn restore_spawns_at_most_the_pane_cap(cx: &mut TestAppContext) {
    let root = root("restore-pane-cap");
    let (a, b, c) = (dir(&root, "a"), dir(&root, "b"), dir(&root, "c"));
    let three = |x: &Path, y: &Path, z: &Path| {
        tab(
            split(
                "right",
                0.5,
                leaf(x, None),
                split("down", 0.5, leaf(y, None), leaf(z, None)),
            ),
            0,
        )
    };
    write_session(
        &root,
        serde_json::json!({"version": 2, "savedAt": 1, "windows": [
            {"key": "main", "activeTab": 0, "tabs": [
                three(&a, &b, &c), three(&b, &c, &a), tab(leaf(&c, None), 0)
            ]}
        ]}),
    );
    install(cx, &root);
    cx.update(|cx| cx.global_mut::<Startup>().restore_panes_left = 4);
    let handles = open_launch(cx).await;
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 1);
    let panes: Vec<usize> = handles[0]
        .update(cx, |root, _, _| {
            let tabs = root.tabs();
            (0..tabs.len()).map(|ix| tabs.panes(ix).len()).collect()
        })
        .unwrap();
    assert_eq!(panes, vec![3, 1], "exactly the cap of 4 panes");
    let second = tab_views(cx, handles[0], 1);
    let start = cx.update(|cx| second[0].read(cx).pane().start_cwd());
    assert_eq!(
        start,
        Some(std::fs::canonicalize(&b).unwrap()),
        "the second tab keeps its first pane"
    );
}

#[test]
fn launch_pane_cap_is_256() {
    assert_eq!(kimbo_next::session::restore::MAX_RESTORED_PANES, 256);
}

/// Two tabs that save the same entry (same folder, no names) swap places
/// by a drag: the session follows, so each one's scrollback stays with
/// its own tab after a crash.
#[gpui::test]
async fn moving_identical_tabs_saves_the_new_order(cx: &mut TestAppContext) {
    let root = root("move-identical");
    install(cx, &root);
    let (handle, mut vcx) = open(cx).await;
    for (k, marker) in ["tab-a", "tab-b"].into_iter().enumerate() {
        if k > 0 {
            vcx.simulate_keystrokes("cmd-t");
            vcx.run_until_parked();
        }
        let pane = views(&mut vcx, handle).remove(0);
        type_line(&mut vcx, &pane, &format!("printf '%s\\n' {marker}"));
        wait_row(&mut vcx, &pane, marker);
    }
    // A third tab stays in front, so the move changes no active index.
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    std::thread::sleep(Duration::from_millis(200));
    periodic_save(&mut vcx);
    let first = &saved(&root).windows[0].tabs;
    assert_eq!(first.len(), 3);
    let name = |tab: &kimbo_next::session::TabEntry| {
        leaf_names(&tab.tree)[0].clone().expect("scrollback named")
    };
    assert!(decoded(&root, &name(&first[0])).contains("tab-a"));

    handle
        .update(&mut vcx, |root, _, cx| root.move_tab(1, 0, cx))
        .expect("window open");
    vcx.run_until_parked();
    periodic_save(&mut vcx);
    let tabs = &saved(&root).windows[0].tabs;
    let front = decoded(&root, &name(&tabs[0]));
    assert!(
        front.contains("tab-b") && !front.contains("tab-a"),
        "the first saved tab is the one now first: {front:?}"
    );
}
