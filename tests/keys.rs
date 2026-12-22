//! The keymap: the default shortcuts, overrides read from the
//! config, live rebinding and the menu bar following it, on the gpui test
//! platform.
//!
//! Keys go in through `simulate_keystrokes` (the keymap and gpui's
//! dispatch, no System Events). The assertions read what the user sees:
//! the tab and pane counts, the theme, the shortcut each menu item shows
//! (what gpui writes onto the `NSMenuItem`), and the bytes a pane's
//! program read. Config files are written under a temporary home and read
//! with `DataPaths::for_home`, never from the real home.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{
    Keystroke, Modifiers, OperatingSystem, OsAction, OwnedMenuItem, SystemMenuType, TestAppContext,
    VisualTestContext, WindowHandle,
};
use kimbo::data::DataPaths;
use kimbo::keys::keymap::{self, RebindError};
use kimbo::keys::Chord;
use kimbo::look;
use kimbo::settings::model::Settings;
use kimbo::startup::Startup;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch};

/// Waits at a prompt-less shell; nothing on the screen matters here.
const IDLE_SCRIPT: &str = "stty -echo; exec cat >/dev/null";

/// Deletes a test's temporary `HOME` when the test's app is dropped.
struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn new_home() -> PathBuf {
    static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
    let home = std::env::temp_dir().join(format!(
        "kimbo-test-keys-{}-{}",
        std::process::id(),
        NEXT_HOME.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::remove_dir_all(&home).ok();
    std::fs::create_dir_all(&home).expect("temp home");
    home
}

/// `kimbo::init` with a fresh temporary home; returns the home.
fn install(cx: &mut TestAppContext) -> PathBuf {
    // Why: the panes' reader threads wake the views from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    let home = new_home();
    cx.update(|cx| {
        kimbo::init(cx);
        cx.set_global(TempHome(home.clone()));
    });
    home
}

/// Installs the overrides `home`'s config files hold, as `run` does.
fn install_from(cx: &mut TestAppContext, home: &Path) {
    cx.update(|cx| keymap::install(cx, &keymap::load_overrides(&DataPaths::for_home(home))));
}

/// Writes `text` to `rel` under `home`, creating its folders.
fn write_file(home: &Path, rel: &str, text: &str) {
    let path = home.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const CONFIG: &str = "Library/Application Support/kimbo/config.toml";

fn set_launch(cx: &mut gpui::App, script: &str) {
    let home = cx.global::<TempHome>().0.clone();
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.cols = 80;
    launch.pane.rows = 24;
    launch.pane.command = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    launch.fit_to_window = false;
    cx.set_global(launch);
}

async fn open(
    cx: &mut TestAppContext,
    script: &str,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    cx.update(|cx| set_launch(cx, script));
    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        vcx.run_until_parked();
    }
}

fn tab_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().len())
        .expect("window open")
}

fn active(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| root.tabs().active())
        .expect("window open")
}

fn pane_count(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> usize {
    handle
        .update(vcx, |root, _, _| {
            let tabs = root.tabs();
            tabs.panes(tabs.active()).len()
        })
        .expect("window open")
}

fn chord(s: &str) -> Chord {
    Chord::parse(s).expect("valid chord")
}

/// One menu item as the menu bar shows it: its title and the shortcut gpui
/// puts on the `NSMenuItem` (the first key binding of its action).
#[derive(Debug, PartialEq)]
struct ShownItem {
    title: String,
    shortcut: Option<String>,
}

fn shown_menus(cx: &mut TestAppContext) -> Vec<(String, Vec<ShownItem>)> {
    cx.update(|cx| {
        let menus = cx
            .get_menus()
            .expect("the test platform keeps the menus it was given");
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        menus
            .into_iter()
            .map(|menu| {
                let items = menu
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        OwnedMenuItem::Action { name, action, .. } => Some(ShownItem {
                            title: name.clone(),
                            shortcut: keymap.bindings_for_action(action.as_ref()).next().map(
                                |binding| {
                                    binding
                                        .keystrokes()
                                        .iter()
                                        .map(|k| k.unparse(OperatingSystem::Mac))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                },
                            ),
                        }),
                        _ => None,
                    })
                    .collect();
                (menu.name.to_string(), items)
            })
            .collect()
    })
}

fn item(title: &str, shortcut: Option<&'static str>) -> ShownItem {
    ShownItem {
        title: title.into(),
        shortcut: shortcut.map(|c| Keystroke::parse(c).unwrap().unparse(OperatingSystem::Mac)),
    }
}

/// The shortcut the menu `menu` shows on its item `title`.
fn menu_shortcut(cx: &mut TestAppContext, menu: &str, title: &str) -> Option<String> {
    let menus = shown_menus(cx);
    let (_, items) = menus
        .into_iter()
        .find(|(name, _)| name == menu)
        .unwrap_or_else(|| panic!("no {menu} menu"));
    items
        .into_iter()
        .find(|i| i.title == title)
        .unwrap_or_else(|| panic!("no {menu} > {title}"))
        .shortcut
}

fn assert_menu(cx: &mut TestAppContext, menu: &str, title: &str, shortcut: Option<&'static str>) {
    assert_eq!(
        menu_shortcut(cx, menu, title),
        item(title, shortcut).shortcut,
        "{menu} > {title}"
    );
}

fn overrides(cx: &mut TestAppContext) -> BTreeMap<String, String> {
    cx.update(|cx| keymap::overrides(cx))
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// ⌘[ and ⌘] switch tabs (wrapping), ⌃Tab does not, ⌘D splits, and the
/// resolved chords display as Settings shows them.
#[gpui::test]
async fn default_chords_dispatch_todays_actions(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    assert_eq!(active(&mut vcx, handle), 1);
    vcx.simulate_keystrokes("cmd-[");
    assert_eq!(active(&mut vcx, handle), 0, "⌘[ goes back");
    vcx.simulate_keystrokes("cmd-[");
    assert_eq!(active(&mut vcx, handle), 1, "⌘[ wraps to the last");
    vcx.simulate_keystrokes("cmd-]");
    assert_eq!(active(&mut vcx, handle), 0, "⌘] wraps to the first");
    vcx.simulate_keystrokes("ctrl-tab");
    assert_eq!(
        active(&mut vcx, handle),
        0,
        "⌃Tab switches nothing: today's app has no such key"
    );
    vcx.simulate_keystrokes("cmd-d");
    assert_eq!(pane_count(&mut vcx, handle), 2, "⌘D splits");
    cx.update(|cx| {
        assert_eq!(
            keymap::active_chord(cx, "next_tab").unwrap().display(),
            "⌘]"
        );
        assert_eq!(keymap::active_chord(cx, "clear").unwrap().display(), "⌘L");
    });
    assert_menu(cx, "Window", "Show Next Tab", Some("cmd-]"));
    assert_menu(cx, "Window", "Show Previous Tab", Some("cmd-["));
}

/// ⌘⇧T is Reopen Closed Tab now: it leaves the theme alone.
#[gpui::test]
async fn cmd_shift_t_no_longer_cycles_theme(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.simulate_keystrokes("cmd-shift-t");
    settle(&mut vcx);
    cx.update(|cx| {
        assert_eq!(look::current(cx).theme.slug, "kimbo-dark");
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let first = keymap
            .bindings_for_action(&kimbo::ReopenClosedTab)
            .next()
            .expect("Reopen Closed Tab has a key");
        assert_eq!(
            first.keystrokes()[0].unparse(OperatingSystem::Mac),
            Keystroke::parse("cmd-shift-t")
                .unwrap()
                .unparse(OperatingSystem::Mac)
        );
        assert_eq!(
            keymap::chord_for_action(cx, &kimbo::ReopenClosedTab),
            Some(chord("cmd-shift-t"))
        );
        assert_eq!(
            keymap::chord_for_action(cx, &kimbo::SelectTab3),
            Some(chord("cmd-3"))
        );
    });
}

/// An override in config.toml moves New Tab: the new chord opens
/// a tab, the old one does nothing, and File > New Tab shows the new one.
#[gpui::test]
async fn overrides_from_the_config_apply(cx: &mut TestAppContext) {
    let home = install(cx);
    write_file(
        &home,
        CONFIG,
        "[keybindings.bindings]\nnew_tab = \"cmd-alt-t\"\n",
    );
    install_from(cx, &home);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.simulate_keystrokes("cmd-alt-t");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘⌥T opens a tab");
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘T no longer does");
    assert_menu(cx, "File", "New Tab", Some("cmd-alt-t"));
    assert_eq!(overrides(cx), map(&[("new_tab", "cmd-alt-t")]));
}

/// Unknown ids, chords without ⌘, reserved keys, garbage and chords
/// another action holds are all dropped, as the Keybindings page refuses
/// them. A broken config.toml leaves the defaults.
#[gpui::test]
async fn bad_overrides_are_ignored_a_key_stays_with_its_owner(cx: &mut TestAppContext) {
    let home = install(cx);
    write_file(
        &home,
        CONFIG,
        "[keybindings.bindings]\n\
         new_tab = \"cmd-x\"\n\
         close_tab = \"cmd-x\"\n\
         bogus = \"cmd-j\"\n\
         split_vertical = \"ctrl-d\"\n\
         find = \"cmd-1\"\n\
         quit = \"garbage\"\n\
         projects = \"cmd-d\"\n",
    );
    install_from(cx, &home);
    assert_eq!(overrides(cx), map(&[("new_tab", "cmd-x")]));
    cx.update(|cx| {
        let at = |id: &str| keymap::active_chord(cx, id);
        assert_eq!(at("close_tab"), Some(chord("cmd-shift-w")));
        assert_eq!(at("split_vertical"), Some(chord("cmd-d")));
        assert_eq!(at("projects"), Some(chord("cmd-o")));
        assert_eq!(at("find"), Some(chord("cmd-f")));
        assert_eq!(at("quit"), Some(chord("cmd-q")));
    });
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.simulate_keystrokes("cmd-x");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘X opens a tab");
    vcx.simulate_keystrokes("cmd-d");
    assert_eq!(pane_count(&mut vcx, handle), 2, "⌘D still splits");

    // An override never takes the default of an action left alone: ⌘D
    // still splits, ⌘T still opens a tab, both menu items keep their keys.
    write_file(
        &home,
        CONFIG,
        "[keybindings.bindings]\nnew_tab = \"cmd-d\"\n",
    );
    install_from(cx, &home);
    assert_eq!(overrides(cx), BTreeMap::new());
    vcx.simulate_keystrokes("cmd-d");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘D opens no tab");
    assert_eq!(pane_count(&mut vcx, handle), 3, "⌘D splits");
    assert_menu(cx, "View", "Split Right", Some("cmd-d"));
    assert_menu(cx, "File", "New Tab", Some("cmd-t"));

    // A config.toml that is not TOML: defaults.
    write_file(&home, CONFIG, "not toml [[");
    install_from(cx, &home);
    assert_eq!(overrides(cx), BTreeMap::new());
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 3, "⌘T opens a tab");
}

/// The bug: a pre-release Kimbo wrote this block into config.toml, with
/// `close_tab = "cmd-w"` nobody chose. In a tab with two panes, ⌘W closed
/// the whole tab. It must close the focused pane and keep the tab, as
/// File > Close Pane shows ⌘W; ⌘⇧W still closes the tab.
#[gpui::test]
async fn stale_close_tab_on_cmd_w_does_not_close_the_tab(cx: &mut TestAppContext) {
    let home = install(cx);
    let block = "[keybindings.bindings]\n\
         close_tab = \"cmd-w\"\n\
         find = \"cmd+f\"\n\
         new_tab = \"cmd+t\"\n\
         next_tab = \"cmd-shift-]\"\n\
         prev_tab = \"cmd-shift-[\"\n\
         quit = \"cmd-q\"\n\
         split_horizontal = \"cmd+shift+d\"\n\
         split_vertical = \"cmd-d\"\n";
    write_file(&home, CONFIG, block);
    install_from(cx, &home);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2);
    vcx.simulate_keystrokes("cmd-d");
    assert_eq!(pane_count(&mut vcx, handle), 2, "two panes");

    vcx.simulate_keystrokes("cmd-w");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘W kept the tab");
    assert_eq!(pane_count(&mut vcx, handle), 1, "⌘W closed one pane");
    assert_menu(cx, "File", "Close Pane", Some("cmd-w"));
    assert_menu(cx, "File", "Close Tab", Some("cmd-shift-w"));

    vcx.simulate_keystrokes("cmd-shift-w");
    settle(&mut vcx);
    assert_eq!(tab_count(&mut vcx, handle), 1, "⌘⇧W closes the tab");
}

/// A rebind made once reaches every window: the new chord splits in B,
/// the old one no longer splits in A, which nobody touched.
#[gpui::test]
async fn rebind_applies_live_in_every_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx, IDLE_SCRIPT).await;
    let (b, mut vcx_b) = open(cx, IDLE_SCRIPT).await;
    cx.update(|cx| keymap::rebind(cx, "split_vertical", &chord("cmd-alt-d")))
        .expect("rebind");
    vcx_b.simulate_keystrokes("cmd-alt-d");
    assert_eq!(pane_count(&mut vcx_b, b), 2, "⌘⌥D splits in B");
    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    vcx_a.simulate_keystrokes("cmd-d");
    assert_eq!(pane_count(&mut vcx_a, a), 1, "⌘D no longer splits in A");
    vcx_a.simulate_keystrokes("cmd-alt-d");
    assert_eq!(pane_count(&mut vcx_a, a), 2, "⌘⌥D splits in A");
    assert_menu(cx, "View", "Split Right", Some("cmd-alt-d"));
    assert_eq!(overrides(cx), map(&[("split_vertical", "cmd-alt-d")]));
}

/// Rebinding refuses a chord another action or a fixed key holds, a chord
/// without ⌘ and an unknown action, each with its message; none of the
/// refusals changes anything.
#[gpui::test]
async fn rebind_refuses_conflicts_and_chords_without_cmd(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    cx.update(|cx| {
        let err = keymap::rebind(cx, "new_tab", &chord("cmd-d")).unwrap_err();
        assert_eq!(
            err,
            RebindError::AlreadyBound {
                chord: chord("cmd-d"),
                owner: "Split right"
            }
        );
        assert_eq!(err.to_string(), "⌘D is already bound to Split right");
        let err = keymap::rebind(cx, "new_tab", &chord("cmd-m")).unwrap_err();
        assert_eq!(err.to_string(), "⌘M is already bound to Minimize");
        let err = keymap::rebind(cx, "new_tab", &chord("ctrl-t")).unwrap_err();
        assert_eq!(err, RebindError::MustIncludeCmd);
        assert_eq!(err.to_string(), "Shortcuts must include ⌘");
        assert_eq!(
            keymap::rebind(cx, "nope", &chord("cmd-j")),
            Err(RebindError::UnknownAction)
        );
        assert_eq!(keymap::rebind(cx, "new_tab", &chord("cmd-t")), Ok(()));
        assert_eq!(
            keymap::owner_label(cx, &chord("cmd-d")),
            Some("Split right")
        );
        assert_eq!(
            keymap::owner_label(cx, &chord("cmd-1")),
            Some("Switch to tab 1")
        );
        assert_eq!(keymap::owner_label(cx, &chord("cmd-b")), None);
    });
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘T still opens a tab");
    assert_eq!(overrides(cx), BTreeMap::new());
}

/// Reset drops every override: the defaults work again and the menus show
/// them.
#[gpui::test]
async fn reset_restores_defaults_and_menus(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    cx.update(|cx| {
        keymap::rebind(cx, "new_tab", &chord("cmd-alt-t")).unwrap();
        keymap::rebind(cx, "close_pane", &chord("cmd-alt-w")).unwrap();
    });
    assert_menu(cx, "File", "New Tab", Some("cmd-alt-t"));
    assert_menu(cx, "File", "Close Pane", Some("cmd-alt-w"));
    cx.update(keymap::reset);
    assert_eq!(overrides(cx), BTreeMap::new());
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tab_count(&mut vcx, handle), 2, "⌘T opens a tab again");
    assert_menu(cx, "File", "New Tab", Some("cmd-t"));
    assert_menu(cx, "File", "Close Pane", Some("cmd-w"));
}

/// ⌘⇧T, the prompt jumps, ⌘F, ⌘, and the selection keys ⌘C, ⌘A reach no
/// program and change no tab or pane.
#[gpui::test]
async fn hook_keys_send_nothing_and_change_nothing(cx: &mut TestAppContext) {
    let home = install(cx);
    let input = home.join("in");
    let ready = home.join("ready");
    let script = format!(
        "stty raw -echo; : > '{}'; exec cat > '{}'",
        ready.display(),
        input.display()
    );
    let (handle, mut vcx) = open(cx, &script).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the pane never started"
        );
        settle(&mut vcx);
    }
    vcx.simulate_keystrokes("cmd-shift-t cmd-, cmd-f cmd-shift-up cmd-shift-down cmd-c cmd-a");
    for _ in 0..15 {
        settle(&mut vcx);
    }
    assert_eq!(
        std::fs::read(&input).unwrap_or_default(),
        Vec::<u8>::new(),
        "a ⌘ key reached the program"
    );
    assert_eq!(tab_count(&mut vcx, handle), 1);
    assert_eq!(pane_count(&mut vcx, handle), 1);
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn front_view(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> gpui::Entity<kimbo::TerminalView> {
    handle
        .update(vcx, |root, _, _| root.terminal().cloned())
        .expect("window open")
        .expect("a terminal")
}

/// What `view` drew in its last frame and the history its engine holds.
fn seen(
    vcx: &mut VisualTestContext,
    view: &gpui::Entity<kimbo::TerminalView>,
) -> (Vec<String>, usize) {
    draw(vcx);
    vcx.update(|_, cx| {
        let view = view.read(cx);
        (view.visible_text(), view.pane().engine().history_len())
    })
}

/// Draws until `view` shows a row satisfying `pred`.
fn wait_seen(
    vcx: &mut VisualTestContext,
    view: &gpui::Entity<kimbo::TerminalView>,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (rows, _) = seen(vcx, view);
        if pred(&rows) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the view never showed {what}; it shows: {rows:#?}"
        );
        settle(vcx);
    }
}

/// ⌘L clears the focused pane like xterm.js `clear()`: the
/// prompt row moves to the top, the other rows and the scrollback go, the
/// view follows the bottom again, and the program gets no byte. Its next
/// output lands after the prompt.
#[gpui::test]
async fn cmd_l_clears_scrollback_and_keeps_the_prompt(cx: &mut TestAppContext) {
    let home = install(cx);
    let input = home.join("in");
    let go = home.join("go");
    let script = format!(
        "stty raw -echo opost onlcr; seq 1 200; printf 'prompt> '; \
         while [ ! -e '{go}' ]; do sleep 0.05; done; printf next; exec cat > '{input}'",
        go = go.display(),
        input = input.display()
    );
    let (handle, mut vcx) = open(cx, &script).await;
    let view = front_view(&mut vcx, handle);
    wait_seen(&mut vcx, &view, "the prompt", |rows| {
        rows.iter().any(|r| r == "prompt>")
    });
    vcx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.scroll_lines(10);
            cx.notify();
        })
    });
    let (before, history) = seen(&mut vcx, &view);
    assert!(history > 0, "setup: the output scrolled into history");
    assert!(
        !before.iter().any(|r| r == "prompt>"),
        "setup: scrolled back"
    );

    vcx.simulate_keystrokes("cmd-l");
    let (rows, history) = seen(&mut vcx, &view);
    assert_eq!(rows[0], "prompt>", "the prompt row is on top");
    for (y, row) in rows.iter().enumerate().skip(1) {
        assert_eq!(row, "", "row {y} is empty");
    }
    assert_eq!(history, 0, "the scrollback is gone");
    assert_eq!(vcx.update(|_, cx| view.read(cx).viewport_offset()), 0);

    std::fs::write(&go, b"").unwrap();
    wait_seen(&mut vcx, &view, "the next output", |rows| {
        rows.first().is_some_and(|r| r == "prompt> next")
    });
    for _ in 0..10 {
        settle(&mut vcx);
    }
    assert_eq!(
        std::fs::read(&input).unwrap_or_default(),
        Vec::<u8>::new(),
        "⌘L reached the program"
    );
}

/// ⌘L clears only the focused pane of the window in front: the other pane
/// of its tab and another window's pane keep their rows and history.
#[gpui::test]
async fn clear_leaves_other_panes_and_windows_alone(cx: &mut TestAppContext) {
    install(cx);
    let script = "stty -echo; seq 1 100; exec cat >/dev/null";
    let (a, mut vcx_a) = open(cx, script).await;
    let p = front_view(&mut vcx_a, a);
    vcx_a.simulate_keystrokes("cmd-d");
    assert_eq!(pane_count(&mut vcx_a, a), 2);
    let q = front_view(&mut vcx_a, a);
    assert_ne!(p.entity_id(), q.entity_id(), "the new pane has focus");
    let (b, mut vcx_b) = open(cx, script).await;
    let r = front_view(&mut vcx_b, b);
    let full = |rows: &[String]| rows.iter().any(|r| r == "100");
    wait_seen(&mut vcx_a, &p, "P's output", full);
    wait_seen(&mut vcx_a, &q, "Q's output", full);
    wait_seen(&mut vcx_b, &r, "B's output", full);
    let p_before = seen(&mut vcx_a, &p);
    let r_before = seen(&mut vcx_b, &r);
    assert!(p_before.1 > 0 && r_before.1 > 0, "setup: history");

    vcx_a.update(|window, _| window.activate_window());
    vcx_a.run_until_parked();
    vcx_a.simulate_keystrokes("cmd-l");
    let (q_rows, q_history) = seen(&mut vcx_a, &q);
    assert!(
        q_rows.iter().all(|r| r.is_empty()),
        "Q is cleared: {q_rows:#?}"
    );
    assert_eq!(q_history, 0, "Q's history is gone");
    assert_eq!(seen(&mut vcx_a, &p), p_before, "P is untouched");
    assert_eq!(seen(&mut vcx_b, &r), r_before, "window B is untouched");
}

/// Every entry of every menu, separators and system menus included:
/// "-" for a separator, "[Services]" for the system Services menu, the
/// title for an item.
fn menu_shape(cx: &mut TestAppContext) -> Vec<(String, Vec<String>)> {
    cx.update(|cx| {
        cx.get_menus()
            .expect("the test platform keeps the menus it was given")
            .into_iter()
            .map(|menu| {
                let entries = menu
                    .items
                    .iter()
                    .map(|entry| match entry {
                        OwnedMenuItem::Separator => "-".to_string(),
                        OwnedMenuItem::SystemMenu(os) => match os.menu_type {
                            SystemMenuType::Services => format!("[{}]", os.name),
                        },
                        OwnedMenuItem::Submenu(sub) => format!("<{}>", sub.name),
                        OwnedMenuItem::Action { name, .. } => name.clone(),
                    })
                    .collect();
                (menu.name.to_string(), entries)
            })
            .collect()
    })
}

/// The menu bar: the app menu, File, Edit, View, Window and Help. Each
/// item shows the shortcut gpui writes onto its `NSMenuItem`, so every key
/// stays a menu accelerator and none falls through to a macOS default.
#[gpui::test]
fn menu_bar_matches_today(cx: &mut TestAppContext) {
    install(cx);
    assert_eq!(
        shown_menus(cx),
        vec![
            (
                "Kimbo".to_string(),
                vec![
                    item("About Kimbo", None),
                    item("Check for Updates…", None),
                    item("Settings…", Some("cmd-,")),
                    item("Hide Kimbo", Some("cmd-h")),
                    item("Hide Others", Some("alt-cmd-h")),
                    item("Show All", None),
                    item("Quit Kimbo", Some("cmd-q")),
                ]
            ),
            (
                "File".to_string(),
                vec![
                    item("New Window", Some("cmd-n")),
                    item("New Tab", Some("cmd-t")),
                    item("Close Pane", Some("cmd-w")),
                    item("Close Tab", Some("cmd-shift-w")),
                    item("Reopen Closed Tab", Some("cmd-shift-t")),
                ]
            ),
            (
                "Edit".to_string(),
                vec![
                    item("Copy", Some("cmd-c")),
                    item("Paste", Some("cmd-v")),
                    item("Select All", Some("cmd-a")),
                    item("Find…", Some("cmd-f")),
                    item("Next Match", Some("cmd-g")),
                    item("Previous Match", Some("cmd-shift-g")),
                    item("Clear Buffer", Some("cmd-l")),
                ]
            ),
            (
                "View".to_string(),
                vec![
                    item("Command Palette", Some("cmd-k")),
                    item("Projects…", Some("cmd-o")),
                    item("Split Right", Some("cmd-d")),
                    item("Split Down", Some("cmd-shift-d")),
                    item("Actual Size", Some("cmd-0")),
                    item("Bigger Text", Some("cmd-+")),
                    item("Smaller Text", Some("cmd--")),
                ]
            ),
            (
                "Window".to_string(),
                vec![
                    item("Minimize", Some("cmd-m")),
                    item("Zoom", None),
                    item("Enter Full Screen", Some("ctrl-cmd-f")),
                    item("Show Next Tab", Some("cmd-]")),
                    item("Show Previous Tab", Some("cmd-[")),
                    item("Show Waiting Agent", Some("cmd-j")),
                    item("Close", None),
                    item("Bring All to Front", None),
                ]
            ),
            (
                "Help".to_string(),
                vec![
                    item("What's New", None),
                    item("Kimbo Website", None),
                    item("GitHub Issues", None),
                ]
            ),
        ]
    );
}

/// The menus' items in order with their separators, and the OS actions of
/// the Edit menu.
#[gpui::test]
fn menu_bar_groups_its_items(cx: &mut TestAppContext) {
    install(cx);
    let s = |v: &[&str]| v.iter().map(|e| e.to_string()).collect::<Vec<_>>();
    assert_eq!(
        menu_shape(cx),
        vec![
            (
                "Kimbo".to_string(),
                s(&[
                    "About Kimbo",
                    "Check for Updates…",
                    "-",
                    "Settings…",
                    "-",
                    "[Services]",
                    "-",
                    "Hide Kimbo",
                    "Hide Others",
                    "Show All",
                    "-",
                    "Quit Kimbo",
                ])
            ),
            (
                "File".to_string(),
                s(&[
                    "New Window",
                    "New Tab",
                    "-",
                    "Close Pane",
                    "Close Tab",
                    "Reopen Closed Tab",
                ])
            ),
            (
                "Edit".to_string(),
                s(&[
                    "Copy",
                    "Paste",
                    "Select All",
                    "-",
                    "Find…",
                    "Next Match",
                    "Previous Match",
                    "-",
                    "Clear Buffer",
                ])
            ),
            (
                "View".to_string(),
                s(&[
                    "Command Palette",
                    "Projects…",
                    "-",
                    "Split Right",
                    "Split Down",
                    "-",
                    "Actual Size",
                    "Bigger Text",
                    "Smaller Text"
                ])
            ),
            (
                "Window".to_string(),
                s(&[
                    "Minimize",
                    "Zoom",
                    "-",
                    "Enter Full Screen",
                    "-",
                    "Show Next Tab",
                    "Show Previous Tab",
                    "Show Waiting Agent",
                    "-",
                    "Close",
                    "-",
                    "Bring All to Front",
                ])
            ),
            (
                "Help".to_string(),
                s(&["What's New", "-", "Kimbo Website", "GitHub Issues"])
            ),
        ]
    );
    // Copy, Paste and Select All are the OS's edit actions, so AppKit
    // sends copy:, paste: and selectAll: as it does for every app.
    let edit_os_actions = cx.update(|cx| {
        let menus = cx.get_menus().unwrap();
        let edit = menus.iter().find(|m| m.name == "Edit").unwrap();
        edit.items
            .iter()
            .filter(|entry| !matches!(entry, OwnedMenuItem::Separator))
            .map(|entry| match entry {
                OwnedMenuItem::Action { os_action, .. } => match os_action {
                    Some(OsAction::Copy) => "copy:",
                    Some(OsAction::Paste) => "paste:",
                    Some(OsAction::SelectAll) => "selectAll:",
                    Some(_) => "another OS action",
                    None => "none",
                },
                _ => "not an action",
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        edit_os_actions,
        vec![
            "copy:",
            "paste:",
            "selectAll:",
            "none",
            "none",
            "none",
            "none"
        ]
    );
    assert_menu(cx, "Edit", "Next Match", Some("cmd-g"));
    assert_menu(cx, "Edit", "Previous Match", Some("cmd-shift-g"));
}

/// gpui validates every menu item with `is_action_available`: an item
/// whose action is unavailable shows disabled (its key still sits on it),
/// the others are enabled.
#[gpui::test]
async fn menu_items_without_a_handler_are_disabled(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    draw(&mut vcx);
    let available = |cx: &mut TestAppContext, action: &dyn gpui::Action| {
        cx.update(|cx| cx.is_action_available(action))
    };
    assert!(
        !available(cx, &kimbo::ReopenClosedTab),
        "Reopen Closed Tab with no closed tab"
    );
    assert!(
        !available(cx, &kimbo::ShowWhatsNew),
        "What's New without notes to read"
    );
    // Copy has a handler, but only while text is selected.
    assert!(!available(cx, &kimbo::Copy), "Copy without a selection");
    for (name, action) in [
        ("About", &kimbo::About as &dyn gpui::Action),
        ("Settings…", &kimbo::OpenSettings),
        ("New Window", &kimbo::NewWindow),
        ("New Tab", &kimbo::NewTab),
        ("Close Pane", &kimbo::ClosePane),
        ("Close Tab", &kimbo::CloseTab),
        ("Split Right", &kimbo::SplitRight),
        ("Split Down", &kimbo::SplitDown),
        ("Bigger Text", &kimbo::ZoomIn),
        ("Paste", &kimbo::Paste),
        ("Quit", &kimbo::Quit),
        ("Minimize", &kimbo::MinimizeWindow),
        ("Show Next Tab", &kimbo::NextTab),
        ("Select All", &kimbo::SelectAll),
        ("Find", &kimbo::Find),
        ("Clear Buffer", &kimbo::ClearBuffer),
        ("Command Palette", &kimbo::ToggleCommandPalette),
        ("Projects…", &kimbo::ToggleProjects),
        ("Hide Kimbo", &kimbo::Hide),
        ("Hide Others", &kimbo::HideOthers),
        ("Show All", &kimbo::ShowAll),
        ("Check for Updates…", &kimbo::CheckForUpdates),
        ("Kimbo Website", &kimbo::OpenWebsite),
        ("GitHub Issues", &kimbo::OpenIssues),
    ] {
        assert!(available(cx, action), "{name} is enabled");
    }
    vcx.simulate_keystrokes("cmd-a");
    draw(&mut vcx);
    assert!(available(cx, &kimbo::Copy), "Copy with a selection");

    // Stepping through matches needs an open find bar.
    use kimbo::term_view::find_bar::{FindNext, FindPrev};
    assert!(!available(cx, &FindNext) && !available(cx, &FindPrev));
    vcx.simulate_keystrokes("cmd-f");
    draw(&mut vcx);
    assert!(available(cx, &FindNext) && available(cx, &FindPrev));
}

/// The Help menu's links open the project's own pages.
#[gpui::test]
async fn help_links_open_the_projects_pages(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    vcx.dispatch_action(kimbo::OpenWebsite);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://kimbo.tescari.dev")
    );
    vcx.dispatch_action(kimbo::OpenIssues);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/lucatescari/kimbo-terminal/issues")
    );
}

/// ⌘H and ⌥⌘H hide, as in every Mac app: an override in the config does
/// not take them.
#[gpui::test]
fn no_override_takes_the_hide_keys(cx: &mut TestAppContext) {
    let home = install(cx);
    write_file(
        &home,
        CONFIG,
        "[keybindings.bindings]\nfind = \"cmd-h\"\nclear = \"cmd-alt-h\"\n",
    );
    install_from(cx, &home);
    assert_menu(cx, "Kimbo", "Hide Kimbo", Some("cmd-h"));
    assert_menu(cx, "Kimbo", "Hide Others", Some("alt-cmd-h"));
    assert_menu(cx, "Edit", "Find…", Some("cmd-f"));
    assert_menu(cx, "Edit", "Clear Buffer", Some("cmd-l"));
}

/// Every Kimbo window open, newest last.
fn kimbo_windows(cx: &mut TestAppContext) -> Vec<WindowHandle<KimboWindow>> {
    cx.update(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<KimboWindow>())
            .collect()
    })
}

/// ⌘N opens a fresh window: one tab, whatever the saved session holds,
/// keyed `win-2` with a session entry of its own. The first window keeps its
/// restored tabs, in its own entry.
#[gpui::test]
async fn cmd_n_opens_a_fresh_window(cx: &mut TestAppContext) {
    let home = install(cx);
    cx.update(|cx| {
        let mut startup = Startup::load(DataPaths::for_home(&home), &Settings::defaults());
        startup.tabs = vec![Some(home.clone()); 3];
        startup.active = 0;
        startup.home = Some(home.clone());
        cx.set_global(startup);
    });
    let (first, mut vcx) = open(cx, IDLE_SCRIPT).await;
    assert_eq!(tab_count(&mut vcx, first), 3, "setup: the session's tabs");

    vcx.simulate_keystrokes("cmd-n");
    settle(&mut vcx);
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 2, "⌘N opened a window");
    let fresh = *windows.iter().find(|w| **w != first).unwrap();
    let mut fresh_vcx = VisualTestContext::from_window(fresh.into(), cx);
    assert_eq!(
        tab_count(&mut fresh_vcx, fresh),
        1,
        "a fresh window: one tab"
    );
    // A change in the fresh window saves its own entry.
    fresh
        .update(&mut fresh_vcx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::NewTab), cx)
        })
        .unwrap();
    settle(&mut fresh_vcx);
    assert_eq!(tab_count(&mut fresh_vcx, fresh), 2, "setup: the new tab");
    cx.executor().advance_clock(kimbo::AUTOSAVE_EVERY * 2);
    settle(&mut fresh_vcx);
    let key = fresh
        .update(&mut fresh_vcx, |root, _, _| root.key().to_string())
        .unwrap();
    assert_eq!(key, "win-2");
    assert_eq!(tab_count(&mut vcx, first), 3, "the first window keeps 3");
    let path = DataPaths::for_home(&home)
        .path("session.json")
        .expect("own session path");
    let session = kimbo::session::parse(&std::fs::read(&path).expect("session.json"))
        .expect("session parses");
    let saved: Vec<(&str, usize)> = session
        .windows
        .iter()
        .map(|w| (w.key.as_str(), w.tabs.len()))
        .collect();
    assert_eq!(
        saved,
        vec![("main", 3), ("win-2", 2)],
        "each window's own entry"
    );
}

/// A menu item dispatches through `App::dispatch_action`, which reaches
/// the active window only.
#[gpui::test]
async fn menu_actions_reach_only_the_focused_window(cx: &mut TestAppContext) {
    install(cx);
    let (a, mut vcx_a) = open(cx, IDLE_SCRIPT).await;
    let (b, mut vcx_b) = open(cx, IDLE_SCRIPT).await;
    vcx_b.update(|window, _| window.activate_window());
    vcx_b.run_until_parked();

    cx.update(|cx| cx.dispatch_action(&kimbo::NewTab));
    settle(&mut vcx_b);
    assert_eq!(tab_count(&mut vcx_b, b), 2, "B got the new tab");
    assert_eq!(tab_count(&mut vcx_a, a), 1, "A is untouched");

    cx.update(|cx| cx.dispatch_action(&kimbo::SplitRight));
    settle(&mut vcx_b);
    assert_eq!(pane_count(&mut vcx_b, b), 2, "B's front tab split");
    assert_eq!(pane_count(&mut vcx_a, a), 1, "A is untouched");
}

/// The title bar's Settings button dispatches OpenSettings, which opens
/// the window's Settings dialog.
#[gpui::test]
async fn title_bar_settings_button_dispatches_open_settings(cx: &mut TestAppContext) {
    install(cx);
    let (handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    draw(&mut vcx);
    let button = vcx
        .debug_bounds("settings")
        .expect("the Settings button is drawn");
    vcx.simulate_click(button.center(), Modifiers::none());
    vcx.run_until_parked();
    let open = handle
        .update(&mut vcx, |root, _, _| root.settings_view().is_some())
        .unwrap();
    assert!(open, "one click opens Settings");
}

/// A new window opens cascaded 22 px right and 22 px down from the window
/// in front, with its size, so the user sees it appear; ⌘N from that new
/// window cascades again from it.
#[gpui::test]
async fn new_window_cascades_from_the_front_window(cx: &mut TestAppContext) {
    install(cx);
    let (first, mut vcx) = open(cx, IDLE_SCRIPT).await;
    let bounds = |cx: &mut TestAppContext, w: WindowHandle<KimboWindow>| {
        w.update(cx, |_, window, _| window.bounds()).unwrap()
    };
    let first_bounds = bounds(cx, first);

    vcx.simulate_keystrokes("cmd-n");
    settle(&mut vcx);
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 2);
    let second = *windows.iter().find(|w| **w != first).unwrap();
    let second_bounds = bounds(cx, second);
    let step = gpui::point(gpui::px(22.0), gpui::px(22.0));
    assert_eq!(second_bounds.origin, first_bounds.origin + step);
    assert_eq!(second_bounds.size, first_bounds.size);

    let mut second_vcx = VisualTestContext::from_window(second.into(), cx);
    second_vcx.update(|window, _| window.activate_window());
    second_vcx.run_until_parked();
    second_vcx.simulate_keystrokes("cmd-n");
    settle(&mut second_vcx);
    let windows = kimbo_windows(cx);
    assert_eq!(windows.len(), 3);
    let third = *windows
        .iter()
        .find(|w| **w != first && **w != second)
        .unwrap();
    assert_eq!(bounds(cx, third).origin, second_bounds.origin + step);
}

/// Hovers the centre of `selector`, lets the tooltip delay pass and draws.
fn hover(vcx: &mut VisualTestContext, selector: &'static str) {
    draw(vcx);
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    draw(vcx);
    vcx.executor().advance_clock(Duration::from_millis(600));
    draw(vcx);
}

/// Moves the pointer off every control, so the next hover starts afresh.
fn unhover(vcx: &mut VisualTestContext) {
    vcx.simulate_mouse_move(
        gpui::point(gpui::px(450.0), gpui::px(300.0)),
        None,
        Modifiers::none(),
    );
    draw(vcx);
}

/// Each chrome control shows its tooltip with its text and the live
/// shortcut, and the tab close button does too.
#[gpui::test]
async fn tooltips_show_the_live_shortcut(cx: &mut TestAppContext) {
    install(cx);
    let (_handle, mut vcx) = open(cx, IDLE_SCRIPT).await;
    for (selector, tip) in [
        ("split-pane", "tooltip:Split pane (⌘D)"),
        ("settings", "tooltip:Settings (⌘,)"),
        ("new-tab", "tooltip:New tab (⌘T)"),
    ] {
        hover(&mut vcx, selector);
        assert!(vcx.debug_bounds(tip).is_some(), "{selector} shows {tip}");
        unhover(&mut vcx);
    }
    vcx.simulate_keystrokes("cmd-t");
    draw(&mut vcx);
    hover(&mut vcx, "tab-0");
    hover(&mut vcx, "tab-close-0");
    assert!(
        vcx.debug_bounds("tooltip:Close (⌘⇧W)").is_some(),
        "the close button shows its shortcut"
    );
}

/// A rebind made from A's context reaches B's tooltips, and A's own.
#[gpui::test]
async fn rebinding_reaches_tooltips_in_both_windows(cx: &mut TestAppContext) {
    install(cx);
    let (_a, mut vcx_a) = open(cx, IDLE_SCRIPT).await;
    let (_b, mut vcx_b) = open(cx, IDLE_SCRIPT).await;
    vcx_a.update(|_, cx| {
        keymap::rebind(cx, "split_vertical", &chord("cmd-alt-d")).expect("rebind split");
    });
    hover(&mut vcx_b, "split-pane");
    assert!(
        vcx_b.debug_bounds("tooltip:Split pane (⌘⌥D)").is_some(),
        "B's tooltip follows the rebind"
    );
    unhover(&mut vcx_b);
    vcx_a.update(|window, _| window.activate_window());
    draw(&mut vcx_a);
    hover(&mut vcx_a, "split-pane");
    assert!(vcx_a.debug_bounds("tooltip:Split pane (⌘⌥D)").is_some());
}
