//! The URL scheme and folders from Finder (plan 6 Task 25, decision D).
//!
//! `parse_open_url` is the one gate between an untrusted URL (any web page
//! can trigger `kimbo-next://`) and a new tab: hostile shapes must each be
//! refused with their own error and open nothing. The gpui tests open real
//! windows on the test platform; every pane runs a real `/bin/sh` with an
//! empty `ENV` and a temporary `HOME`, and the folder a tab opened in is the
//! shell process's own working folder, read from the OS.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, Modifiers, TestAppContext, VisualTestContext, WindowHandle};
use kimbo_next::os::{
    self, handle_open_urls, open_requests, parse_open_url, OpenError, OpenRequest,
    MAX_OPENS_PER_EVENT, URL_SCHEME,
};
use kimbo_next::palette::model::PaletteMode;
use kimbo_next::{open_main_window, KimboWindow, TerminalLaunch};

const WAIT: Duration = Duration::from_secs(10);

/// A fresh temporary folder, deleted when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Temp {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kimbo-next-test-os-open-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Temp(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl gpui::Global for Temp {}

/// Percent-encodes every byte but unreserved ASCII.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).expect("canonical path")
}

fn open_url(path: &Path) -> String {
    format!("{URL_SCHEME}://open?path={}", enc(path.to_str().unwrap()))
}

fn file_url(path: &Path) -> String {
    format!(
        "file://{}/",
        enc(path.to_str().unwrap()).replace("%2F", "/")
    )
}

#[test]
fn parses_open_urls() {
    #[cfg(feature = "crossover")]
    assert_eq!(URL_SCHEME, "kimbo");
    #[cfg(not(feature = "crossover"))]
    assert_eq!(URL_SCHEME, "kimbo-next");

    let tmp = Temp::new("parse");
    let ab = tmp.path().join("a b");
    std::fs::create_dir_all(&ab).unwrap();
    let want = canonical(&ab);

    assert_eq!(
        parse_open_url(&open_url(&ab)),
        Ok(OpenRequest {
            dir: want.clone(),
            new_window: false,
            from_link: true
        })
    );
    // The literal shape from the brief, with the space as %20.
    let literal = format!(
        "{URL_SCHEME}://open?path={}%2Fa%20b",
        tmp.path().to_str().unwrap().replace('/', "%2F")
    );
    assert_eq!(parse_open_url(&literal).map(|r| r.dir), Ok(want.clone()));
    assert_eq!(
        parse_open_url(&format!("{}&window=new", open_url(&ab))),
        Ok(OpenRequest {
            dir: want.clone(),
            new_window: true,
            from_link: true
        })
    );
    // A Finder or Dock drop: a file URL with a trailing slash.
    assert_eq!(
        parse_open_url(&file_url(&ab)),
        Ok(OpenRequest {
            dir: want.clone(),
            new_window: false,
            from_link: false
        })
    );
    assert_eq!(
        parse_open_url(&format!(
            "file://localhost{}",
            enc(ab.to_str().unwrap()).replace("%2F", "/")
        ))
        .map(|r| r.dir),
        Ok(want.clone())
    );
    // A file from Finder opens the folder it is in.
    let file = ab.join("notes.txt");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(
        parse_open_url(&format!(
            "file://{}",
            enc(file.to_str().unwrap()).replace("%2F", "/")
        ))
        .map(|r| r.dir),
        Ok(want)
    );
}

/// Review Focus 4: every hostile URL is refused with its own error, and
/// none of them touches anything.
#[test]
fn hostile_open_urls_open_nothing_bad() {
    let tmp = Temp::new("hostile");
    let dir = tmp.path().join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("f.txt");
    std::fs::write(&file, "x").unwrap();
    let d = dir.to_str().unwrap();
    let s = URL_SCHEME;
    let cases: Vec<(String, OpenError)> = vec![
        // Relative paths.
        (format!("{s}://open?path=tmp%2Fx"), OpenError::NotAbsolute),
        (format!("{s}://open?path=~%2Fx"), OpenError::NotAbsolute),
        // `..` in any spelling, even when it would land on a real folder.
        (
            format!("{s}://open?path={}", enc(&format!("{d}/../d"))),
            OpenError::NotAbsolute,
        ),
        (
            format!("{s}://open?path={}%2F%2E%2E%2Fd", enc(d)),
            OpenError::NotAbsolute,
        ),
        (
            format!("file://{d}/../d/").replace(' ', "%20"),
            OpenError::NotAbsolute,
        ),
        (
            format!("{s}://open?path={}", enc(&format!("{d}/./"))),
            OpenError::NotAbsolute,
        ),
        // Missing.
        (
            format!("{s}://open?path={}", enc(&format!("{d}/nope"))),
            OpenError::Missing,
        ),
        // A file is not a folder through the scheme.
        (
            format!("{s}://open?path={}", enc(file.to_str().unwrap())),
            OpenError::NotADirectory,
        ),
        // Control characters: an encoded newline, CR, NUL, ESC, raw ones.
        (
            format!("{s}://open?path={}%0Arm%20-rf%20~", enc(d)),
            OpenError::BadEncoding,
        ),
        (
            format!("{s}://open?path={}%0D", enc(d)),
            OpenError::BadEncoding,
        ),
        (
            format!("{s}://open?path={}%00", enc(d)),
            OpenError::BadEncoding,
        ),
        (
            format!("{s}://open?path={}%1B%5B201~", enc(d)),
            OpenError::BadEncoding,
        ),
        (format!("{s}://open?path=/tmp\n"), OpenError::BadEncoding),
        (format!("{s}://open?path=/tmp\0"), OpenError::BadEncoding),
        (format!("file://{d}%0A/"), OpenError::BadEncoding),
        // Broken escapes and bytes that are not UTF-8.
        (format!("{s}://open?path=%2Ftmp%2"), OpenError::BadEncoding),
        (format!("{s}://open?path=%2Ftmp%ZZ"), OpenError::BadEncoding),
        (format!("{s}://open?path=%2Ftmp%FF"), OpenError::BadEncoding),
        // Very long input, before any file system work.
        (
            format!("{s}://open?path=%2F{}", "a".repeat(100_000)),
            OpenError::BadEncoding,
        ),
        (
            format!("{s}://open?path=%2F{}", "a%2F".repeat(1_000)),
            OpenError::BadEncoding,
        ),
        // No path, a path twice, a fragment, a remote file host.
        (format!("{s}://open"), OpenError::BadEncoding),
        (format!("{s}://open?window=new"), OpenError::BadEncoding),
        (
            format!("{s}://open?path={}&path=%2Ftmp", enc(d)),
            OpenError::BadEncoding,
        ),
        (
            format!("{s}://open?path={}#x", enc(d)),
            OpenError::BadEncoding,
        ),
        (format!("file://evil.example{d}/"), OpenError::BadEncoding),
        // Unknown actions and parameters.
        (
            format!("{s}://run?cmd=touch%20%2Ftmp%2Fpwned"),
            OpenError::UnknownAction,
        ),
        (
            format!("{s}://open?path={}&cmd=ls", enc(d)),
            OpenError::UnknownAction,
        ),
        (
            format!("{s}://open?path={}&window=old", enc(d)),
            OpenError::UnknownAction,
        ),
        (format!("{s}://?path={}", enc(d)), OpenError::UnknownAction),
        // Other schemes.
        (
            format!("https://example.com/?path={}", enc(d)),
            OpenError::WrongScheme,
        ),
        (
            format!("{}://open?path={}", other_scheme(), enc(d)),
            OpenError::WrongScheme,
        ),
        (d.to_string(), OpenError::WrongScheme),
        (String::new(), OpenError::WrongScheme),
    ];
    for (url, want) in &cases {
        let shown: String = url.chars().take(120).collect();
        assert_eq!(parse_open_url(url), Err(want.clone()), "{shown:?}");
    }
    // Nothing above created anything.
    let made: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(made, vec![std::ffi::OsString::from("f.txt")]);
    assert!(!Path::new("/tmp/pwned").exists());

    // A flood: 500 valid file URLs give at most MAX_OPENS_PER_EVENT
    // requests, and rejected URLs in between count for nothing.
    let mut urls: Vec<String> = (0..500).map(|_| file_url(&dir)).collect();
    urls.insert(3, format!("{s}://run?x=1"));
    assert_eq!(open_requests(&urls).len(), MAX_OPENS_PER_EVENT);
    assert_eq!(MAX_OPENS_PER_EVENT, 16);
}

/// The scheme of the other build: a crossover URL is not this build's.
fn other_scheme() -> &'static str {
    if URL_SCHEME == "kimbo" {
        "kimbo-next"
    } else {
        "kimbo"
    }
}

// ---- gpui ----

/// Panes run an interactive `/bin/sh` in a temporary `HOME`. Returns it.
fn install(cx: &mut TestAppContext) -> PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    let home = Temp::new("home");
    let path = home.path().to_path_buf();
    let mut launch = TerminalLaunch::isolated_sh(path.clone());
    launch.fit_to_window = false;
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(home);
    });
    path
}

async fn open(cx: &mut TestAppContext) -> WindowHandle<KimboWindow> {
    cx.update(open_main_window)
        .await
        .expect("main window opens")
}

fn activate(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) {
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
}

fn kimbo_windows(cx: &mut TestAppContext) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| cx.windows())
        .into_iter()
        .filter_map(|w: AnyWindowHandle| w.downcast::<KimboWindow>())
        .collect()
}

fn tab_count(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(cx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn active_tab(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(cx, |root, _, _| root.tabs().active())
        .expect("window open")
}

/// The working folder of tab `ix`'s shell process, read from the OS,
/// waiting until the shell is up.
fn shell_cwd(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>, ix: usize) -> PathBuf {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        let cwd = handle
            .update(cx, |root, _, cx| {
                let panes = root.tabs().panes(ix);
                let view = panes.view(panes.active()).expect("pane").clone();
                view.read(cx).pane().cwd()
            })
            .expect("window open");
        if let Some(cwd) = cwd {
            return cwd;
        }
        assert!(Instant::now() < deadline, "tab {ix}'s shell has no folder");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The consent dialog `handle` shows, if any: its title and body.
fn consent(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> Option<(String, String)> {
    cx.run_until_parked();
    handle
        .update(cx, |root, _, cx| {
            root.confirm().map(|c| {
                let spec = c.read(cx).spec();
                (spec.title.to_string(), spec.body.to_string())
            })
        })
        .expect("window open")
}

/// The welcome shows at launch (the default, set so the test never
/// depends on it).
fn welcome_on(cx: &mut TestAppContext) {
    cx.update(|cx| kimbo_next::settings::update(cx, |s| s.config.welcome.show_on_startup = true));
}

fn no_welcome(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> bool {
    handle
        .update(cx, |root, _, _| root.welcome().is_none())
        .expect("window open")
}

/// Clicks the dialog's `Open` (`yes`) or `Cancel` button where it is
/// drawn.
fn answer(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>, yes: bool) {
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    let name = if yes { "confirm-ok" } else { "confirm-cancel" };
    let bounds = vcx
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} was not drawn"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

/// Answers every consent dialog that comes up in `handle` with Open.
fn open_all_asked(cx: &mut TestAppContext, handle: WindowHandle<KimboWindow>) -> usize {
    let mut n = 0;
    while consent(cx, handle).is_some() {
        answer(cx, handle, true);
        n += 1;
        assert!(n < 100, "the dialogs never end");
    }
    n
}

/// Two windows, B in front: the URL opens one tab in B, in front, whose
/// shell runs in the folder. A keeps its one tab.
#[gpui::test]
async fn url_opens_a_tab_in_the_active_window(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("proj x");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    let b = open(cx).await;
    activate(cx, b);
    assert_eq!((tab_count(cx, a), tab_count(cx, b)), (1, 1));

    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    cx.run_until_parked();
    assert_eq!(tab_count(cx, b), 1, "nothing opens before the answer");
    assert!(consent(cx, a).is_none(), "A asks nothing");
    assert!(consent(cx, b).is_some(), "B asks");
    answer(cx, b, true);

    assert_eq!(kimbo_windows(cx).len(), 2, "no new window");
    assert_eq!(tab_count(cx, a), 1, "A unchanged");
    assert_eq!(tab_count(cx, b), 2, "one new tab in B");
    assert_eq!(active_tab(cx, b), 1, "the new tab is in front");
    assert_eq!(shell_cwd(cx, b, 1), canonical(&dir));
    assert_ne!(shell_cwd(cx, a, 0), canonical(&dir));

    // `window=new`: a new window whose one tab is at the folder.
    cx.update(|cx| handle_open_urls(vec![format!("{}&window=new", open_url(&dir))], cx));
    cx.run_until_parked();
    assert_eq!(kimbo_windows(cx).len(), 2, "no window before the answer");
    answer(cx, b, true);
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 3, "a new window");
    let c = *windows.iter().find(|w| **w != a && **w != b).unwrap();
    assert_eq!(tab_count(cx, c), 1);
    assert_eq!(shell_cwd(cx, c, 0), canonical(&dir));
    assert_eq!((tab_count(cx, a), tab_count(cx, b)), (1, 2));
}

/// Rejected URLs in a batch open nothing; a flood opens at most
/// MAX_OPENS_PER_EVENT tabs.
#[gpui::test]
async fn a_flood_opens_at_most_the_cap(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let mut urls = vec![
        format!("{URL_SCHEME}://run?cmd=ls"),
        format!("{URL_SCHEME}://open?path=%2Fnope%2Fnope"),
    ];
    urls.extend((0..40).map(|_| file_url(&dir)));
    cx.update(|cx| handle_open_urls(urls, cx));
    cx.run_until_parked();
    assert_eq!(tab_count(cx, a), 1 + MAX_OPENS_PER_EVENT);
    assert_eq!(kimbo_windows(cx).len(), 1);
}

/// A folder named like a command substitution: the tab opens there, and
/// nothing ever runs it.
#[gpui::test]
async fn path_is_never_a_command(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("$(touch pwned)`touch pwned2`;touch pwned3");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    cx.update(|cx| handle_open_urls(vec![file_url(&dir), open_url(&dir)], cx));
    cx.run_until_parked();
    assert_eq!(open_all_asked(cx, a), 1, "the link asks, Finder does not");
    assert_eq!(tab_count(cx, a), 3);
    assert_eq!(shell_cwd(cx, a, 1), canonical(&dir));
    assert_eq!(shell_cwd(cx, a, 2), canonical(&dir));
    // Give a shell that would run it time to do so.
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    let found = walk(&home)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pwned"))
        })
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "a command ran: {found:?}");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            }
            out.push(path);
        }
    }
    out
}

/// Under a dialog (the command palette) the URL opens nothing: a tab
/// behind it would take the keys the dialog holds.
#[gpui::test]
async fn no_tab_under_a_dialog(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    a.update(cx, |root, window, cx| {
        root.open_palette(PaletteMode::Commands, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| handle_open_urls(vec![open_url(&dir), file_url(&dir)], cx));
    cx.run_until_parked();
    assert_eq!(tab_count(cx, a), 1, "no tab under the palette");
    assert!(consent(cx, a).is_none(), "no question under the palette");
    assert_eq!(kimbo_windows(cx).len(), 1);
}

/// A link or a Finder open that starts the app arrives before the first
/// window: it waits, the saved session's two tabs open, and then the
/// folder tab, in front.
#[gpui::test]
async fn cold_launch_url_is_replayed(cx: &mut TestAppContext) {
    let home = install(cx);
    let one = home.join("one");
    let two = home.join("two");
    let dir = home.join("from finder");
    for d in [&one, &two, &dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let own = home.join("own");
    std::fs::create_dir_all(&own).unwrap();
    let session = serde_json::json!({
        "version": 1,
        "windows": { "main": {
            "tabs": [
                { "cwd": one.to_str().unwrap(), "name": "one" },
                { "cwd": two.to_str().unwrap(), "name": "two" }
            ],
            "activeIndex": 0,
            "savedAt": 1
        }}
    });
    std::fs::write(own.join("session.json"), session.to_string()).unwrap();

    cx.update(|cx| {
        cx.set_global(kimbo_next::startup::Startup::load(
            kimbo_next::data::DataPaths::new(home.join("legacy"), own.clone()),
            &kimbo_next::settings::model::Settings::defaults(),
        ));
    });
    welcome_on(cx);
    // As `run` does: the URLs AppKit handed over before launch go in, and
    // the launch follows at once, while their parse is still running.
    cx.update(os::begin_launch);
    cx.update(|cx| handle_open_urls(vec![file_url(&dir)], cx));
    assert!(kimbo_windows(cx).is_empty(), "nothing opens before startup");
    let launched = cx.update(os::launch);
    let window = launched.await.expect("the launch window opened");
    cx.run_until_parked();

    assert_eq!(kimbo_windows(cx), vec![window]);
    assert_eq!(
        tab_count(cx, window),
        3,
        "the session's two tabs and the folder"
    );
    assert_eq!(active_tab(cx, window), 2, "the folder tab is in front");
    assert!(no_welcome(cx, window), "no welcome over the folder tab");
    assert_eq!(shell_cwd(cx, window, 0), canonical(&one));
    assert_eq!(shell_cwd(cx, window, 1), canonical(&two));
    assert_eq!(shell_cwd(cx, window, 2), canonical(&dir));

    // After startup a URL goes straight to the window.
    cx.update(|cx| handle_open_urls(vec![open_url(&one)], cx));
    cx.run_until_parked();
    assert_eq!(open_all_asked(cx, window), 1);
    assert_eq!(tab_count(cx, window), 4);
}

/// A click on the Dock icon with no window open opens a fresh one.
#[gpui::test]
async fn reopen_with_no_window_opens_one(cx: &mut TestAppContext) {
    install(cx);
    assert!(kimbo_windows(cx).is_empty());
    cx.update(os::reopen);
    cx.run_until_parked();
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 1, "one fresh window");
    assert_eq!(tab_count(cx, windows[0]), 1);
    // With a window open it opens no other.
    cx.update(os::reopen);
    cx.run_until_parked();
    assert_eq!(kimbo_windows(cx).len(), 1);
}

// ---- ruling P6C-5: rate limit and consent for links ----

/// A page that loops `location = "kimbo-next://..."` sends one URL per
/// event: at most 16 link opens in 10 s, even when each is answered.
/// Folders from Finder are user gestures and are not limited.
#[gpui::test]
async fn links_are_rate_limited_across_events(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let mut asked = 0;
    for _ in 0..40 {
        cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
        cx.run_until_parked();
        asked += open_all_asked(cx, a);
    }
    assert_eq!(asked, os::MAX_LINK_OPENS);
    assert_eq!(tab_count(cx, a), 1 + os::MAX_LINK_OPENS);
    for _ in 0..40 {
        cx.update(|cx| handle_open_urls(vec![file_url(&dir)], cx));
        cx.run_until_parked();
    }
    assert!(consent(cx, a).is_none(), "Finder opens never ask");
    assert_eq!(tab_count(cx, a), 1 + os::MAX_LINK_OPENS + 40);
}

/// Cancel (a click, or Escape) opens nothing; Open opens the tab. The
/// body names the folder with format and bidi characters removed.
#[gpui::test]
async fn link_asks_before_opening(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("pro\u{202E}j\u{200B}x");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);

    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    let (title, body) = consent(cx, a).expect("asks");
    assert_eq!(title, "Open a new tab here?");
    let shown = canonical(&home).join("projx");
    assert_eq!(
        body,
        format!("A link wants to open Kimbo Next in {}.", shown.display())
    );
    answer(cx, a, false);
    assert!(consent(cx, a).is_none(), "closed");
    assert_eq!(tab_count(cx, a), 1, "Cancel opens nothing");
    assert_eq!(kimbo_windows(cx).len(), 1);

    cx.update(|cx| handle_open_urls(vec![format!("{}&window=new", open_url(&dir))], cx));
    assert!(consent(cx, a).is_some());
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(consent(cx, a).is_none(), "Escape closes it");
    assert_eq!(tab_count(cx, a), 1, "Escape opens nothing");
    assert_eq!(kimbo_windows(cx).len(), 1, "Escape opens no window");

    // Enter is Cancel, the default: a stray Return never approves a link.
    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    assert!(consent(cx, a).is_some());
    cx.executor().advance_clock(os::ASK_KEY_GUARD);
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(consent(cx, a).is_none(), "Enter closes it");
    assert_eq!(tab_count(cx, a), 1, "Enter is Cancel, the default");

    // Open takes Tab then Enter (or a click, as above).
    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    assert!(consent(cx, a).is_some());
    cx.executor().advance_clock(os::ASK_KEY_GUARD);
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("tab enter");
    vcx.run_until_parked();
    assert!(consent(cx, a).is_none());
    assert_eq!(tab_count(cx, a), 2, "Tab then Enter is Open");
    assert_eq!(shell_cwd(cx, a, 1), canonical(&dir));
    // The tab's name has no format characters either.
    let label = a
        .update(cx, |root, _, _| root.tabs().label(1))
        .expect("window open");
    assert_eq!(label, "projx");
}

/// Keys that arrive within ASK_KEY_GUARD of the question showing do
/// nothing (a Return meant for the terminal); an Enter after that cancels.
#[gpui::test]
async fn link_question_ignores_keys_at_first(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    assert!(consent(cx, a).is_some());
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("enter space tab enter");
    vcx.run_until_parked();
    assert!(
        consent(cx, a).is_some(),
        "keys in the first 500 ms do nothing"
    );
    assert_eq!(tab_count(cx, a), 1);
    cx.executor()
        .advance_clock(os::ASK_KEY_GUARD - Duration::from_millis(1));
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(consent(cx, a).is_some(), "still within the guard");
    cx.executor().advance_clock(Duration::from_millis(1));
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(consent(cx, a).is_none(), "Enter after the guard answers");
    assert_eq!(tab_count(cx, a), 1, "and it is Cancel");
}

/// The window asking closes without an answer: the next link is asked in
/// another window instead of the queue stalling.
#[gpui::test]
async fn a_closed_asking_window_moves_to_the_next_link(cx: &mut TestAppContext) {
    let home = install(cx);
    let one = home.join("one");
    let two = home.join("two");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let b = open(cx).await;
    let a = open(cx).await;
    activate(cx, a);
    cx.update(|cx| handle_open_urls(vec![open_url(&one), open_url(&two)], cx));
    let (_, body) = consent(cx, a).expect("the first, in a");
    assert!(body.ends_with("one."), "{body}");
    let _ = a.update(cx, |_, window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(kimbo_windows(cx), [b]);
    let (_, body) = consent(cx, b).expect("the second, in b");
    assert!(body.ends_with("two."), "{body}");
    answer(cx, b, true);
    assert_eq!(tab_count(cx, b), 2);
    assert_eq!(shell_cwd(cx, b, 1), canonical(&two));
}

/// Several links at once: one question at a time, each answered alone.
#[gpui::test]
async fn queued_links_ask_one_at_a_time(cx: &mut TestAppContext) {
    let home = install(cx);
    let one = home.join("one");
    let two = home.join("two");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    cx.update(|cx| handle_open_urls(vec![open_url(&one), open_url(&two)], cx));
    let (_, body) = consent(cx, a).expect("the first");
    assert!(body.ends_with("one."), "{body}");
    answer(cx, a, false);
    let (_, body) = consent(cx, a).expect("then the second");
    assert!(body.ends_with("two."), "{body}");
    answer(cx, a, true);
    assert!(consent(cx, a).is_none());
    assert_eq!(tab_count(cx, a), 2);
    assert_eq!(shell_cwd(cx, a, 1), canonical(&two));
}

/// While the question is up, typing never reaches the terminal under it.
#[gpui::test]
async fn keys_do_not_reach_the_terminal_under_the_question(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let home = Temp::new("home");
    let path = home.path().to_path_buf();
    let record = path.join("typed");
    let mut launch = TerminalLaunch::isolated_sh(path.clone());
    launch.fit_to_window = false;
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("stty raw -echo; cat > '{}'", record.display()),
    ]);
    cx.update(|cx| {
        kimbo_next::init(cx);
        cx.set_global(launch);
        cx.set_global(home);
    });
    let dir = path.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let deadline = Instant::now() + WAIT;
    while !record.exists() {
        assert!(Instant::now() < deadline, "cat never started");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }

    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    assert!(consent(cx, a).is_some());
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    // Not Space or Enter: those press the focused button.
    vcx.simulate_keystrokes("x y z 1 ctrl-c");
    vcx.run_until_parked();
    std::thread::sleep(Duration::from_millis(200));
    vcx.run_until_parked();
    assert!(consent(cx, a).is_some(), "still asking");
    let got = std::fs::read(&record).unwrap();
    assert!(got.is_empty(), "keys leaked: {got:?}");

    // After Cancel the keys go to the terminal again.
    answer(cx, a, false);
    let mut vcx = VisualTestContext::from_window(a.into(), cx);
    vcx.simulate_keystrokes("q");
    let deadline = Instant::now() + WAIT;
    loop {
        vcx.run_until_parked();
        if std::fs::read(&record).unwrap() == b"q" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the terminal never got the key back"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A link that starts the app: the window opens with its session tab,
/// then the question shows; Open adds the folder tab.
#[gpui::test]
async fn cold_launch_link_asks_after_the_window(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("from link");
    std::fs::create_dir_all(&dir).unwrap();
    welcome_on(cx);
    cx.update(os::begin_launch);
    cx.update(|cx| handle_open_urls(vec![open_url(&dir)], cx));
    assert!(kimbo_windows(cx).is_empty(), "nothing before startup");
    let window = cx.update(os::launch).await.expect("launch window");
    cx.run_until_parked();
    assert_eq!(kimbo_windows(cx), vec![window]);
    assert!(
        no_welcome(cx, window),
        "no welcome over the link's question"
    );
    assert_eq!(tab_count(cx, window), 1, "the default tab first");
    assert!(consent(cx, window).is_some(), "then the question");
    answer(cx, window, true);
    assert_eq!(tab_count(cx, window), 2);
    assert_eq!(shell_cwd(cx, window, 1), canonical(&dir));
}

/// Backstop: a folder or link that arrives while the launch welcome is
/// the only dialog closes the welcome instead of being dropped under it.
#[gpui::test]
async fn an_open_closes_a_lone_welcome(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    welcome_on(cx);
    let a = cx
        .update(kimbo_next::open_launch_window)
        .await
        .expect("launch window");
    activate(cx, a);
    assert!(!no_welcome(cx, a), "the welcome is up");
    cx.update(|cx| handle_open_urls(vec![file_url(&dir)], cx));
    cx.run_until_parked();
    assert!(no_welcome(cx, a), "the folder closed the welcome");
    assert_eq!(tab_count(cx, a), 2);
    assert_eq!(shell_cwd(cx, a, 1), canonical(&dir));

    let link = home.join("l");
    std::fs::create_dir_all(&link).unwrap();
    a.update(cx, |root, window, cx| root.show_welcome(window, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| handle_open_urls(vec![open_url(&link)], cx));
    assert!(consent(cx, a).is_some(), "the link asks over no welcome");
    assert!(no_welcome(cx, a));
    answer(cx, a, true);
    assert_eq!(tab_count(cx, a), 3);
    assert_eq!(shell_cwd(cx, a, 2), canonical(&link));
}

/// The file system checks of an open (canonicalize, metadata) run in a
/// background task, never inside the call that hands the URLs over.
#[gpui::test]
async fn path_checks_run_off_the_calling_task(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let before = os::path_checks_on_this_thread();
    cx.update(|cx| handle_open_urls(vec![file_url(&dir)], cx));
    assert_eq!(
        os::path_checks_on_this_thread(),
        before,
        "a path was checked inside handle_open_urls"
    );
    cx.run_until_parked();
    assert_eq!(tab_count(cx, a), 2);
}

// ---- Task 26: the command line tool ----

/// Runs the tool in `cwd` and returns what macOS hands the app for each
/// target: a folder as the `file://` URL `open -a` delivers through
/// `application:openURLs:`, a link as itself.
fn cli_urls(args: &[&str], cwd: &Path) -> Vec<String> {
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let mut urls = Vec::new();
    let code = kimbo_next::cli::run_cli_to(
        &args,
        cwd,
        &mut |target| {
            urls.push(match target {
                kimbo_next::cli::CliOpen::Folder(dir) => file_url(dir),
                kimbo_next::cli::CliOpen::Link(url) => url.clone(),
            });
            Ok(())
        },
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(code, 0);
    urls
}

/// Ruling P6C-6: the tool opens folders like Finder, a local user action,
/// so there is no question and no link rate limit: more runs than the
/// limit all open their tab.
#[gpui::test]
async fn cli_folders_open_like_finder(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("from cli %x");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let runs = os::MAX_LINK_OPENS + 4;
    for _ in 0..runs {
        let urls = cli_urls(&["from cli %x"], &home);
        cx.update(|cx| handle_open_urls(urls, cx));
        cx.run_until_parked();
        assert!(
            consent(cx, a).is_none(),
            "a folder from the tool never asks"
        );
    }
    assert_eq!(tab_count(cx, a), 1 + runs);
    assert_eq!(shell_cwd(cx, a, 1), canonical(&dir));
    assert_eq!(kimbo_windows(cx).len(), 1);
}

/// `--new-window` keeps the link, which asks first, then opens a window.
#[gpui::test]
async fn cli_new_window_asks_first(cx: &mut TestAppContext) {
    let home = install(cx);
    let dir = home.join("from cli");
    std::fs::create_dir_all(&dir).unwrap();
    let a = open(cx).await;
    activate(cx, a);
    let urls = cli_urls(&["--new-window", "from cli"], &home);
    cx.update(|cx| handle_open_urls(urls, cx));
    assert!(consent(cx, a).is_some(), "the link asks");
    assert_eq!(
        kimbo_windows(cx).len(),
        1,
        "nothing opened before the answer"
    );
    assert_eq!(open_all_asked(cx, a), 1);
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 2);
    let b = *windows.iter().find(|w| **w != a).unwrap();
    assert_eq!(shell_cwd(cx, b, 0), canonical(&dir));
    assert_eq!(tab_count(cx, a), 1);
}

/// The real binary in command line mode prints and exits; it never starts
/// the app. `--data-dir` without a value comes last so that, were `--cli`
/// not handled first, the app's own argument check would refuse to start.
#[test]
fn binary_cli_mode_never_starts_the_app() {
    let home = Temp::new("cli-bin");
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
            .args(args)
            .env("HOME", home.path())
            .env("CFFIXED_USER_HOME", home.path())
            .current_dir(home.path())
            .output()
            .expect("runs")
    };
    let out = run(&["--cli", "--version", "--data-dir"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Kimbo Next 0.0.0-dev (dev)\n"
    );
    let out = run(&["--cli", "--bogus", "--data-dir"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unknown option: --bogus"),
        "{out:?}"
    );
}

/// The bundle carries the launcher at Contents/Resources/bin, executable,
/// byte for byte the packaged one. Builds a bundle around a stand-in
/// binary in a temporary folder; nothing is launched.
#[test]
fn bundle_carries_the_launcher() {
    let tmp = Temp::new("bundle");
    let fake = tmp.path().join("bin");
    std::fs::write(&fake, "not a real binary").unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = std::process::Command::new(root.join("scripts/bundle-app.sh"))
        .arg(&fake)
        .arg("1.2.3")
        .arg("test")
        .arg(tmp.path().join("out"))
        .output()
        .expect("bundle-app runs");
    assert!(out.status.success(), "{out:?}");
    let launcher = tmp
        .path()
        .join("out/Kimbo Next.app/Contents/Resources/bin/kimbo-next");
    assert_eq!(
        std::fs::read(&launcher).expect("launcher in the bundle"),
        std::fs::read(root.join("packaging/bin/kimbo-next")).unwrap()
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&launcher).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "executable: {mode:o}");
}

/// The bundle carries the appearance aware app icon: Assets.car in
/// Contents/Resources (compiled from packaging/KimboNext.icon by actool)
/// holds the icon for the light, dark and tintable appearances, Info.plist
/// names it (CFBundleIconName), and the light KimboNext.icns stays the
/// icon for macOS before 26 (CFBundleIconFile). Needs Xcode; nothing is
/// launched.
#[test]
fn bundle_carries_the_appearance_icons() {
    let tmp = Temp::new("bundle-icons");
    let fake = tmp.path().join("bin");
    std::fs::write(&fake, "not a real binary").unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = std::process::Command::new(root.join("scripts/bundle-app.sh"))
        .arg(&fake)
        .arg("1.2.3")
        .arg("test")
        .arg(tmp.path().join("out"))
        .env_remove("KIMBO_NEXT_SKIP_ICON_CATALOG")
        .output()
        .expect("bundle-app runs");
    assert!(out.status.success(), "{out:?}");
    let contents = tmp.path().join("out/Kimbo Next.app/Contents");
    let plist = |key: &str| {
        let out = std::process::Command::new("plutil")
            .args(["-extract", key, "raw"])
            .arg(contents.join("Info.plist"))
            .output()
            .expect("plutil runs");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(plist("CFBundleIconName"), "KimboNext");
    assert_eq!(plist("CFBundleIconFile"), "KimboNext");
    assert_eq!(
        std::fs::read(contents.join("Resources/KimboNext.icns")).expect("the .icns"),
        std::fs::read(root.join("packaging/KimboNext.icns")).unwrap(),
        "the fallback is the packaged light icon"
    );
    let car = contents.join("Resources/Assets.car");
    assert!(car.is_file(), "no Assets.car");
    let info = std::process::Command::new("xcrun")
        .args(["assetutil", "--info"])
        .arg(&car)
        .output()
        .expect("assetutil runs");
    let info: serde_json::Value = serde_json::from_slice(&info.stdout).expect("assetutil JSON");
    let stacks: Vec<&str> = info
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["AssetType"] == "IconImageStack" && r["Name"] == "KimboNext")
        .filter_map(|r| r["Appearance"].as_str())
        .collect();
    for appearance in [
        "NSAppearanceNameAqua",
        "NSAppearanceNameDarkAqua",
        "ISAppearanceTintable",
    ] {
        assert!(
            stacks.contains(&appearance),
            "{appearance} missing: {stacks:?}"
        );
    }
    let images: Vec<&str> = info
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["AssetType"] == "Image")
        .filter_map(|r| r["Name"].as_str())
        .collect();
    for name in ["KimboNext_Assets/light", "KimboNext_Assets/dark"] {
        assert!(images.contains(&name), "{name} missing: {images:?}");
    }
}

/// Without a helper folder (the preview), bundle-app.sh scans the copied
/// binary for the shared paths and refuses a binary that names one: a
/// crossover build never ships as the preview by mistake. A clean binary
/// bundles.
#[test]
fn preview_bundle_refuses_a_binary_naming_shared_paths() {
    let tmp = Temp::new("bundle-scan");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bundle = |name: &str, body: &[u8]| {
        let fake = tmp.path().join(name);
        std::fs::write(&fake, body).unwrap();
        std::process::Command::new(root.join("scripts/bundle-app.sh"))
            .arg(&fake)
            .arg("1.2.3")
            .arg("test")
            .arg(tmp.path().join(format!("out-{name}")))
            .output()
            .expect("bundle-app runs")
    };
    for (name, needle) in [
        ("sock", "/Users/x/.kimbo/notify.sock"),
        ("kimbo", "%s/.kimbo/bin"),
        ("settings", "~/.claude/settings.json"),
    ] {
        let mut body = b"\x7fELF\0binary bytes\0".to_vec();
        body.extend_from_slice(needle.as_bytes());
        body.extend_from_slice(b"\0more\0");
        let out = bundle(name, &body);
        assert!(!out.status.success(), "{needle} was bundled: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("shared path"),
            "{out:?}"
        );
    }
    let out = bundle("clean", b"\x7fELF\0a clean binary\0");
    assert!(out.status.success(), "{out:?}");
}
