//! Links in the terminal on the gpui test platform: hovering a URL, an
//! OSC 8 link or a path that exists underlines it (`hovered_link`), and a
//! left click with ⌘ held opens it through the system opener (the test
//! platform records `opened_url` and `opened_path`). A click without ⌘ is
//! an ordinary click.
//!
//! Every window runs a real pane: `/bin/sh` with an empty `ENV` and a
//! temporary `HOME`, on kimbo-vt. The pane
//! prints a fixed text (a `printf` format), with its cwd set by an OSC 7
//! sequence where a test needs one. Paths resolve against a temporary home
//! installed as the `PathResolver`, never the user's.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    WindowHandle,
};
use kimbo::links::open::{
    last_link_action, LinkAction, LinkTarget, PathResolver, RecordRevealsOnly,
};
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

/// How long a pane gets to show its output.
const OUTPUT_WAIT: Duration = Duration::from_secs(10);
const ROWS: u16 = 22;

/// Prints `$0` as a format, then each line written to the pane.
const SCRIPT: &str = "stty -echo; printf \"$0\"; while IFS= read -r l; do printf \"$l\"; done";

/// Deletes a test's temporary folders when the test's app is dropped.
struct TempDirs(Vec<PathBuf>);

impl gpui::Global for TempDirs {}

impl Drop for TempDirs {
    fn drop(&mut self) {
        for dir in &self.0 {
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

fn unique(prefix: &Path, tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    prefix.join(format!(
        "kimbo-links-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// A test's home: the shell's `HOME` and the `PathResolver`'s.
struct Setup {
    home: PathBuf,
}

/// Windows run `script` (`arg` as `$0`) in a `cols` x 22 pane that fits
/// the window when `fit`. Returns the temporary home (created).
fn install_with(cx: &mut TestAppContext, script: &str, arg: &str, cols: u16, fit: bool) -> Setup {
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    let home = unique(&std::env::temp_dir(), "home");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.cols = cols;
    launch.pane.rows = ROWS;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        script.into(),
        arg.into(),
    ]);
    launch.fit_to_window = fit;
    let resolver = PathResolver {
        home: Some(home.clone()),
    };
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(launch);
        cx.set_global(resolver);
        cx.set_global(RecordRevealsOnly);
        cx.set_global(TempDirs(vec![home.clone()]));
    });
    Setup { home }
}

fn install(cx: &mut TestAppContext, format: &str) -> Setup {
    install_with(cx, SCRIPT, format, 80, false)
}

/// Deletes `dir` with the test's other folders.
fn forget_later(cx: &mut TestAppContext, dir: &Path) {
    let dir = dir.to_path_buf();
    cx.update(|cx| cx.global_mut::<TempDirs>().0.push(dir));
}

/// A printf format that reports `dir` as the pane's folder (OSC 7).
fn osc7(dir: &Path) -> String {
    format!("\\033]7;file://localhost{}\\033\\\\", dir.display())
}

async fn open(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
) {
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let view = handle
        .update(&mut vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("the window has a terminal");
    (handle, vcx, view)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// Draws frames until row `row` shows `want`.
fn wait_row(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, row: usize, want: &str) {
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let rows = vcx.update(|_, cx| view.read(cx).visible_text());
        if rows.get(row).map(String::as_str) == Some(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "row {row} never showed {want:?}; the view shows: {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Draws frames until the view knows `dir` as its cwd (the OSC 7 reached
/// the tab, which pushed it to the view).
fn wait_cwd(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, dir: &Path) {
    let dir = canonical(dir);
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        draw(vcx);
        let cwd = vcx.update(|_, cx| view.read(cx).link_cwd().cloned());
        if cwd.as_deref().map(canonical).as_ref() == Some(&dir) {
            return;
        }
        assert!(Instant::now() < deadline, "the cwd stayed {cwd:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn at(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    col: u16,
    row: u16,
) -> Point<Pixels> {
    let b = vcx
        .update(|_, cx| view.read(cx).cell_bounds(col, row))
        .expect("a frame was drawn");
    point(b.origin.x + b.size.width * 0.5, b.center().y)
}

/// Moves the pointer onto cell (`col`, `row`) and lets any lookup finish.
fn hover(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, col: u16, row: u16) {
    let p = at(vcx, view, col, row);
    vcx.simulate_mouse_move(p, None, Modifiers::none());
    vcx.run_until_parked();
    draw(vcx);
}

fn hovered(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Option<LinkTarget> {
    vcx.update(|_, cx| view.read(cx).hovered_link().map(|l| l.target.clone()))
}

/// The hovered link's runs as (row, first col, last col) on screen.
fn runs(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Vec<(isize, u16, u16)> {
    vcx.update(|_, cx| {
        let view = view.read(cx);
        let engine = view.pane().engine();
        view.hovered_link()
            .map(|l| {
                l.runs
                    .iter()
                    .map(|(a, b)| {
                        let a = kimbo_core::text::locate(&**engine, *a).expect("run row");
                        let b = kimbo_core::text::locate(&**engine, *b).expect("run row");
                        assert_eq!(a.y, b.y, "one run per row");
                        (a.y, a.col, b.col)
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn click(
    vcx: &mut VisualTestContext,
    view: &Entity<TerminalView>,
    col: u16,
    row: u16,
    mods: Modifiers,
) {
    let p = at(vcx, view, col, row);
    vcx.simulate_mouse_down(p, MouseButton::Left, mods);
    vcx.simulate_mouse_up(p, MouseButton::Left, mods);
    vcx.run_until_parked();
    draw(vcx);
}

fn action(cx: &mut TestAppContext) -> Option<LinkAction> {
    cx.update(|cx| last_link_action(cx))
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().expect("exists")
}

/// A URL underlines on hover; a plain click opens nothing, ⌘-click opens
/// it (the trailing period is not part of it).
#[gpui::test]
async fn url_underlines_on_hover_and_opens_on_cmd_click(cx: &mut TestAppContext) {
    install(cx, "see https://example.com/a?b=1.");
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "see https://example.com/a?b=1.");
    // The 'x' of "example".
    hover(&mut vcx, &view, 13, 0);
    let url = LinkTarget::Url("https://example.com/a?b=1".into());
    assert_eq!(hovered(&mut vcx, &view), Some(url));
    assert_eq!(runs(&mut vcx, &view), vec![(0, 4, 28)]);

    click(&mut vcx, &view, 13, 0, Modifiers::none());
    assert_eq!(cx.opened_url(), None, "a plain click opens nothing");
    click(&mut vcx, &view, 13, 0, Modifiers::command());
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/a?b=1")
    );
    assert!(
        vcx.update(|_, cx| view.read(cx).selection().is_none()),
        "the ⌘-click selected nothing"
    );

    // Off the link: no hover.
    hover(&mut vcx, &view, 1, 0);
    assert_eq!(hovered(&mut vcx, &view), None);
}

/// An OSC 8 link underlines its label's cells and opens its URI.
#[gpui::test]
async fn osc8_link_opens_its_uri(cx: &mut TestAppContext) {
    install(
        cx,
        "\\033]8;;https://a.example/x\\033\\\\label\\033]8;;\\033\\\\ after",
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "label after");
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Url("https://a.example/x".into()))
    );
    assert_eq!(runs(&mut vcx, &view), vec![(0, 0, 4)], "the 5 label cells");
    hover(&mut vcx, &view, 7, 0);
    assert_eq!(hovered(&mut vcx, &view), None, "plain text after the link");

    hover(&mut vcx, &view, 4, 0);
    click(&mut vcx, &view, 4, 0, Modifiers::command());
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/x"));
}

/// Review Focus 4: OSC 8 links to hostile schemes, and a file URL outside
/// the opener scope, open nothing.
#[gpui::test]
async fn hostile_osc8_links_open_nothing(cx: &mut TestAppContext) {
    install(
        cx,
        "\\033]8;;javascript:alert(1)\\033\\\\one\\033]8;;\\033\\\\\\r\\n\
         \\033]8;;ms-msdt:x\\033\\\\two\\033]8;;\\033\\\\\\r\\n\
         \\033]8;;file:///etc/hosts\\033\\\\six\\033]8;;\\033\\\\",
    );
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 2, "six");
    for (row, uri) in [
        (0, "javascript:alert(1)"),
        (1, "ms-msdt:x"),
        (2, "file:///etc/hosts"),
    ] {
        hover(&mut vcx, &view, 1, row);
        assert_eq!(hovered(&mut vcx, &view), Some(LinkTarget::Url(uri.into())));
        click(&mut vcx, &view, 1, row, Modifiers::command());
        assert_eq!(cx.opened_url(), None, "{uri} opened");
        assert_eq!(cx.opened_path(), None, "{uri} opened");
        assert!(
            matches!(action(cx), Some(LinkAction::Refused(_))),
            "{uri}: {:?}",
            action(cx)
        );
    }
}

/// A path that exists links (against the pane's folder), one that does
/// not does not; ⌘-click opens it, ⌘⇧-click reveals it.
#[gpui::test]
async fn existing_paths_link_missing_paths_do_not(cx: &mut TestAppContext) {
    let probe = install(cx, "");
    let cwd = probe.home.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join("a.txt"), "a").unwrap();
    let real = canonical(&cwd.join("a.txt"));
    // A second app run, in that folder.
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(cwd.clone());
        launch.pane.command.as_mut().unwrap()[3] = "open a.txt and b.txt".into();
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "open a.txt and b.txt");
    wait_cwd(&mut vcx, &view, &cwd);

    hover(&mut vcx, &view, 5, 0);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(real.clone()))
    );
    assert_eq!(runs(&mut vcx, &view), vec![(0, 5, 9)]);
    hover(&mut vcx, &view, 15, 0);
    assert_eq!(hovered(&mut vcx, &view), None, "b.txt does not exist");

    hover(&mut vcx, &view, 6, 0);
    click(&mut vcx, &view, 6, 0, Modifiers::command());
    assert_eq!(cx.opened_path(), Some(real.clone()));
    assert_eq!(action(cx), Some(LinkAction::OpenedPath(real.clone())));

    click(&mut vcx, &view, 6, 0, Modifiers::command_shift());
    assert_eq!(action(cx), Some(LinkAction::Revealed(real)));
}

/// Output that names another folder does not decide which file a relative
/// path opens: the one in the shell's own folder does.
#[gpui::test]
async fn a_reported_folder_does_not_redirect_links(cx: &mut TestAppContext) {
    let probe = install(cx, "");
    let own = probe.home.join("own");
    let other = probe.home.join("other");
    for dir in [&own, &other] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
    }
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(own.clone());
        launch.pane.command.as_mut().unwrap()[3] = format!("{}open a.txt", osc7(&other));
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "open a.txt");
    draw(&mut vcx);
    hover(&mut vcx, &view, 5, 0);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(canonical(&own.join("a.txt"))))
    );
}

/// A bare file name not in the cwd is found in ~/Downloads.
#[gpui::test]
async fn bare_filename_found_in_downloads(cx: &mut TestAppContext) {
    let probe = install(cx, "");
    let downloads = probe.home.join("Downloads");
    let elsewhere = probe.home.join("elsewhere");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(downloads.join("shot.png"), "png").unwrap();
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(elsewhere.clone());
        launch.pane.command.as_mut().unwrap()[3] = "see shot.png".into();
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "see shot.png");
    wait_cwd(&mut vcx, &view, &elsewhere);
    hover(&mut vcx, &view, 5, 0);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(canonical(&downloads.join("shot.png"))))
    );
}

/// Review Focus 3: a 60 char path the terminal wrapped over three rows
/// links whole from its last row, underlined on all three; the same path
/// a TUI broke over its own indented rows links whole from a middle row.
#[gpui::test]
async fn wrapped_path_and_tui_chain_link_the_whole_path(cx: &mut TestAppContext) {
    let dir = unique(Path::new("/tmp"), "wrap");
    std::fs::create_dir_all(&dir).unwrap();
    let dir_len = dir.display().to_string().len();
    let name = format!("{}.txt", "n".repeat(60 - dir_len - 1 - 4));
    let file = dir.join(&name);
    std::fs::write(&file, "x").unwrap();
    let path = file.display().to_string();
    assert_eq!(path.chars().count(), 60);
    // TUI rows: "[image]" and 16 chars, then 20, 20 and 4, each indented
    // by two, every row shorter than the 24 columns (no soft wrap).
    let (a, rest) = path.split_at(16);
    let (b, rest) = rest.split_at(20);
    let (c, d) = rest.split_at(20);
    let format = format!("{path}\\r\\n[image]{a}\\r\\n  {b}\\r\\n  {c}\\r\\n  {d}");
    install_with(cx, SCRIPT, &format, 24, false);
    forget_later(cx, &dir);
    let real = canonical(&file);

    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 6, &format!("  {d}"));
    hover(&mut vcx, &view, 3, 2);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(real.clone()))
    );
    assert_eq!(
        runs(&mut vcx, &view),
        vec![(0, 0, 23), (1, 0, 23), (2, 0, 11)],
        "underlined on every row of the wrap"
    );

    // Row 4 holds the second TUI fragment.
    hover(&mut vcx, &view, 5, 4);
    assert_eq!(hovered(&mut vcx, &view), Some(LinkTarget::Path(real)));
    assert_eq!(
        runs(&mut vcx, &view),
        vec![(3, 7, 22), (4, 2, 21), (5, 2, 21), (6, 2, 5)]
    );
}

/// Review Focus 4: a file deleted between the hover and the ⌘-click is
/// not opened.
#[gpui::test]
async fn deleted_file_is_not_opened(cx: &mut TestAppContext) {
    let probe = install(cx, "");
    let cwd = probe.home.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join("x.txt"), "x").unwrap();
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(cwd.clone());
        launch.pane.command.as_mut().unwrap()[3] = "x.txt here".into();
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "x.txt here");
    wait_cwd(&mut vcx, &view, &cwd);
    hover(&mut vcx, &view, 1, 0);
    assert!(matches!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(_))
    ));
    std::fs::remove_file(cwd.join("x.txt")).unwrap();
    click(&mut vcx, &view, 1, 0, Modifiers::command());
    assert_eq!(cx.opened_path(), None);
    assert!(matches!(action(cx), Some(LinkAction::Refused(_))));
}

/// In a program that tracks the mouse, ⌘-click on a URL opens it and
/// reports nothing; a plain click is still reported.
#[gpui::test]
async fn cmd_click_in_mouse_programs_opens_unreported(cx: &mut TestAppContext) {
    let probe = install_with(cx, "true", "", 80, false);
    let recorded = probe.home.join("in");
    let script = format!(
        "stty raw -echo; printf '\\033[?1000hsee https://example.com/a\\r\\n'; exec cat > '{}'",
        recorded.display()
    );
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.command.as_mut().unwrap()[2] = script;
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "see https://example.com/a");
    hover(&mut vcx, &view, 10, 0);
    assert!(
        hovered(&mut vcx, &view).is_some(),
        "hover works in mouse programs"
    );
    click(&mut vcx, &view, 10, 0, Modifiers::command());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/a"));
    let settle = Instant::now() + Duration::from_millis(300);
    while Instant::now() < settle {
        draw(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let bytes = std::fs::read(&recorded).unwrap_or_default();
    assert!(bytes.is_empty(), "the ⌘-click was reported: {bytes:?}");

    // The recorder works: a plain click is a press and a release.
    click(&mut vcx, &view, 2, 2, Modifiers::none());
    let deadline = Instant::now() + OUTPUT_WAIT;
    loop {
        let bytes = std::fs::read(&recorded).unwrap_or_default();
        if bytes.len() >= 12 {
            assert_eq!(&bytes[..3], b"\x1b[M", "a mouse report: {bytes:?}");
            assert_eq!(bytes.len(), 12, "one press and one release: {bytes:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the plain click never arrived: {bytes:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pane_views(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<Entity<TerminalView>> {
    handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(0);
            panes
                .ids()
                .into_iter()
                .map(|id| panes.view(id).expect("pane exists").clone())
                .collect()
        })
        .expect("window open")
}

/// A hover in one pane of a split leaves the other pane and a
/// second window without one.
#[gpui::test]
async fn hover_in_one_pane_leaves_the_other(cx: &mut TestAppContext) {
    install_with(cx, SCRIPT, "https://example.com", 80, true);
    let (handle, mut vcx, _) = open(cx).await;
    vcx.simulate_keystrokes("cmd-d");
    vcx.run_until_parked();
    let views = pane_views(&mut vcx, handle);
    assert_eq!(views.len(), 2, "the split made two panes");
    let (p, q) = (views[0].clone(), views[1].clone());
    wait_row(&mut vcx, &p, 0, "https://example.com");
    wait_row(&mut vcx, &q, 0, "https://example.com");
    let (_handle_b, mut vcx_b, b) = open(cx).await;
    wait_row(&mut vcx_b, &b, 0, "https://example.com");

    hover(&mut vcx, &p, 3, 0);
    draw(&mut vcx_b);
    assert_eq!(
        hovered(&mut vcx, &p),
        Some(LinkTarget::Url("https://example.com".into()))
    );
    assert_eq!(hovered(&mut vcx, &q), None);
    assert_eq!(hovered(&mut vcx_b, &b), None);
}

/// A ⌘ press whose release was lost (the pointer moves with no button
/// held) is dropped: the later release opens nothing and hovering works.
#[gpui::test]
async fn lost_release_drops_the_pending_press(cx: &mut TestAppContext) {
    install(cx, "see https://example.com/a?b=1.");
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "see https://example.com/a?b=1.");
    hover(&mut vcx, &view, 13, 0);
    assert!(hovered(&mut vcx, &view).is_some());
    let p = at(&mut vcx, &view, 13, 0);
    vcx.simulate_mouse_down(p, MouseButton::Left, Modifiers::command());
    // The release never arrives; the pointer moves with no button held.
    hover(&mut vcx, &view, 0, 0);
    assert_eq!(hovered(&mut vcx, &view), None, "the move was not swallowed");
    hover(&mut vcx, &view, 13, 0);
    vcx.simulate_mouse_up(p, MouseButton::Left, Modifiers::command());
    vcx.run_until_parked();
    assert_eq!(cx.opened_url(), None, "a stale press opened a link");
}

/// A 4 x 4 red PNG.
const RED_PNG: [u8; 73] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x02, 0x00, 0x00, 0x00, 0x26, 0x93, 0x09,
    0x29, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x47, 0x0c, 0xc4, 0x71, 0x00, 0xae, 0x93, 0x0f, 0xf1, 0xd0, 0x5f, 0x23, 0x9e, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// A pane whose cwd is `<home>/work` holding `name` with `bytes`, printing
/// `name` then " here" on row 0. Returns the file's canonical path.
async fn image_pane(
    cx: &mut TestAppContext,
    name: &str,
    bytes: &[u8],
) -> (
    WindowHandle<KimboWindow>,
    VisualTestContext,
    Entity<TerminalView>,
    PathBuf,
) {
    let probe = install(cx, "");
    let cwd = probe.home.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join(name), bytes).unwrap();
    let real = canonical(&cwd.join(name));
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(cwd.clone());
        launch.pane.command.as_mut().unwrap()[3] = format!("{name} here");
        cx.set_global(launch);
    });
    let (handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, &format!("{name} here"));
    wait_cwd(&mut vcx, &view, &cwd);
    (handle, vcx, view, real)
}

fn preview(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> Option<PathBuf> {
    vcx.update(|_, cx| view.read(cx).preview().map(Path::to_path_buf))
}

fn loads(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> u64 {
    vcx.update(|_, cx| view.read(cx).preview_loads())
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    draw(vcx);
}

/// Hovering a path to a PNG shows its thumbnail; a text file's path does
/// not; a second window shows none.
#[gpui::test]
async fn hovering_an_image_path_shows_its_thumbnail(cx: &mut TestAppContext) {
    let (_handle, mut vcx, view, real) = image_pane(cx, "shot.png", &RED_PNG).await;
    assert_eq!(preview(&mut vcx, &view), None);
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(
        hovered(&mut vcx, &view),
        Some(LinkTarget::Path(real.clone()))
    );
    assert_eq!(preview(&mut vcx, &view), Some(real));
    assert_eq!(loads(&mut vcx, &view), 1);

    let (_handle_b, mut vcx_b, b) = open(cx).await;
    draw(&mut vcx_b);
    assert_eq!(preview(&mut vcx_b, &b), None, "the other window shows none");
}

/// A thumbnail shown when its tab goes behind another is dropped from the
/// atlas at once: a hidden view draws no frame that could drop it later.
#[gpui::test]
async fn hidden_tab_drops_its_thumbnail_at_once(cx: &mut TestAppContext) {
    let (handle, mut vcx, view, real) = image_pane(cx, "shot.png", &RED_PNG).await;
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(preview(&mut vcx, &view), Some(real));
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).preview_images_dropped()),
        0
    );
    vcx.simulate_keystrokes("cmd-t");
    vcx.run_until_parked();
    let tabs = handle
        .update(&mut vcx, |root, _, _| root.tabs().len())
        .expect("window open");
    assert_eq!(tabs, 2, "a second tab is in front");
    assert_eq!(preview(&mut vcx, &view), None);
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).preview_images_dropped()),
        1,
        "the image left the atlas without another frame of its view"
    );
}

/// The thumbnail hides 150 ms after the pointer leaves the link, at once on
/// a key press (and stays away while the pointer is still), back after a
/// 3 px move, and at once on a wheel scroll.
#[gpui::test]
async fn thumbnail_hides_on_leave_key_and_scroll(cx: &mut TestAppContext) {
    let (_handle, mut vcx, view, real) = image_pane(cx, "shot.png", &RED_PNG).await;
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(preview(&mut vcx, &view), Some(real.clone()));

    // Leave: kept for the grace, gone after it.
    hover(&mut vcx, &view, 12, 0);
    assert_eq!(hovered(&mut vcx, &view), None);
    advance(&mut vcx, Duration::from_millis(100));
    assert_eq!(preview(&mut vcx, &view), Some(real.clone()), "+100 ms");
    advance(&mut vcx, Duration::from_millis(100));
    assert_eq!(preview(&mut vcx, &view), None, "+200 ms");

    // A key: gone at once, and stays gone while the pointer is still.
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(preview(&mut vcx, &view), Some(real.clone()));
    vcx.simulate_keystrokes("x");
    vcx.run_until_parked();
    assert_eq!(preview(&mut vcx, &view), None, "a key hides it at once");
    advance(&mut vcx, Duration::from_secs(1));
    assert_eq!(preview(&mut vcx, &view), None, "the still pointer");
    let p = at(&mut vcx, &view, 2, 0);
    vcx.simulate_mouse_move(p, None, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(preview(&mut vcx, &view), None, "a move of 0 px");
    vcx.simulate_mouse_move(point(p.x + gpui::px(3.0), p.y), None, Modifiers::none());
    vcx.run_until_parked();
    draw(&mut vcx);
    assert_eq!(preview(&mut vcx, &view), Some(real), "a 3 px move");

    // A wheel: gone at once.
    vcx.simulate_event(gpui::ScrollEvent {
        position: p,
        delta: gpui::ScrollDelta::Lines(point(0.0, 1.0)),
        ..Default::default()
    });
    vcx.run_until_parked();
    assert_eq!(preview(&mut vcx, &view), None, "a wheel hides it");
}

/// A file named .png holding text shows nothing and is not read again
/// within 5 s; after that a hover reads it again.
#[gpui::test]
async fn broken_image_is_not_read_again_soon(cx: &mut TestAppContext) {
    let (_handle, mut vcx, view, real) = image_pane(cx, "fake.png", b"this is not an image").await;
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(hovered(&mut vcx, &view), Some(LinkTarget::Path(real)));
    assert_eq!(preview(&mut vcx, &view), None);
    assert_eq!(loads(&mut vcx, &view), 1);

    hover(&mut vcx, &view, 12, 0);
    advance(&mut vcx, Duration::from_secs(4));
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(loads(&mut vcx, &view), 1, "re-read within 5 s");

    hover(&mut vcx, &view, 12, 0);
    advance(&mut vcx, Duration::from_millis(1100));
    hover(&mut vcx, &view, 2, 0);
    assert_eq!(loads(&mut vcx, &view), 2, "read again after 5 s");
    assert_eq!(preview(&mut vcx, &view), None);
}

/// Claude Code's tool row: the path inside it links, and only the path is
/// underlined.
#[gpui::test]
async fn path_in_a_claude_code_row_links(cx: &mut TestAppContext) {
    let probe = install(cx, "");
    let cwd = probe.home.join("work");
    std::fs::create_dir_all(cwd.join("src")).unwrap();
    std::fs::write(cwd.join("src/main.rs"), "fn main() {}").unwrap();
    let real = canonical(&cwd.join("src/main.rs"));
    cx.update(|cx| {
        let mut launch = cx.global::<TerminalLaunch>().clone();
        launch.pane.cwd = Some(cwd.clone());
        launch.pane.command.as_mut().unwrap()[3] = "* Update(src/main.rs)".into();
        cx.set_global(launch);
    });
    let (_handle, mut vcx, view) = open(cx).await;
    wait_row(&mut vcx, &view, 0, "* Update(src/main.rs)");
    wait_cwd(&mut vcx, &view, &cwd);

    hover(&mut vcx, &view, 12, 0);
    assert_eq!(hovered(&mut vcx, &view), Some(LinkTarget::Path(real)));
    assert_eq!(runs(&mut vcx, &view), vec![(0, 9, 19)], "src/main.rs");
    hover(&mut vcx, &view, 4, 0);
    assert_eq!(hovered(&mut vcx, &view), None, "Update is no link");
}
