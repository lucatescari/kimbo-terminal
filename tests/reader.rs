//! The Markdown reader on the gpui test platform: a ⌘-click in the
//! terminal opens it with the keys, it shares them with the panes, and
//! closing it never closes a terminal.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Entity, Focusable, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, WindowHandle,
};
use kimbo::claude::monitor::ClaudeMonitor;
use kimbo::claude::notify_socket::Asked;
use kimbo::claude::{self, ClaudeEnv, ClaudeHome};
use kimbo::data::DataPaths;
use kimbo::links::open::{last_link_action, LinkAction, PathResolver};
use kimbo::reader::ReaderView;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};
use kimbo_core::reading::Target;
use kimbo_core::showing::{Refusal, Reply, Request};

const WAIT: Duration = Duration::from_secs(10);

struct TempHome(PathBuf);

impl gpui::Global for TempHome {}

impl Drop for TempHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A temporary home with documents, and a pane that names one of them.
fn install(cx: &mut TestAppContext) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    cx.executor().allow_parking();
    let home = std::env::temp_dir().join(format!(
        "kimbo-reader-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(home.join("docs")).unwrap();
    let home = home.canonicalize().unwrap();
    std::fs::write(
        home.join("plan.md"),
        "[next](docs/next.md#part)\n\n[web](https://a.example)\n\n[text](a.txt)\n",
    )
    .unwrap();
    std::fs::write(home.join("a.txt"), "x").unwrap();
    let long = "text\n\n".repeat(80);
    std::fs::write(home.join("docs/next.md"), format!("{long}# Part\n\n{long}")).unwrap();
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '~/plan.md'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| {
        kimbo::init(cx);
        kimbo::settings_apply::install(cx, Some(DataPaths::new(home.join("own"))));
        cx.set_global(launch);
        cx.set_global(PathResolver {
            home: Some(home.clone()),
        });
        cx.set_global(TempHome(home.clone()));
    });
    home
}

struct Shown {
    handle: WindowHandle<KimboWindow>,
    vcx: VisualTestContext,
}

impl Shown {
    async fn open(cx: &mut TestAppContext) -> Self {
        let handle = cx
            .update(open_main_window)
            .await
            .expect("main window opens");
        let mut vcx = VisualTestContext::from_window(handle.into(), cx);
        vcx.update(|window, _| window.activate_window());
        vcx.run_until_parked();
        Self { handle, vcx }
    }

    fn terminal(&mut self) -> Entity<TerminalView> {
        self.handle
            .update(&mut self.vcx, |root, _, _| root.terminal().cloned())
            .unwrap()
            .expect("a terminal")
    }

    fn reader(&mut self) -> Option<Entity<ReaderView>> {
        self.handle
            .update(&mut self.vcx, |root, _, _| root.reader().cloned())
            .unwrap()
    }

    fn tabs(&mut self) -> usize {
        self.handle
            .update(&mut self.vcx, |root, _, _| root.tabs().len())
            .unwrap()
    }

    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.vcx.update(|window, _| window.refresh());
            self.vcx.run_until_parked();
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.vcx.simulate_mouse_move(at, None, modifiers);
        self.vcx.run_until_parked();
        self.vcx
            .simulate_mouse_down(at, MouseButton::Left, modifiers);
        self.vcx.simulate_mouse_up(at, MouseButton::Left, modifiers);
        self.vcx.run_until_parked();
    }

    /// ⌘-clicks the path the pane printed and waits for the document.
    fn read_plan(&mut self) -> Entity<ReaderView> {
        self.click_plan();
        self.wait("the document", |t| {
            t.reader()
                .is_some_and(|r| t.vcx.update(|_, cx| r.read(cx).document().is_some()))
        });
        self.reader().unwrap()
    }

    fn click_plan(&mut self) {
        let view = self.terminal();
        self.wait("the path shows", |t| {
            t.vcx
                .update(|_, cx| view.read(cx).visible_text()[0].starts_with("~/plan.md"))
        });
        let at = self.vcx.update(|_, cx| {
            let cell = view.read(cx).cell_bounds(3, 0).expect("drawn");
            cell.center()
        });
        self.vcx.simulate_mouse_move(at, None, Modifiers::none());
        self.wait("the path is a link", |t| {
            t.vcx.update(|_, cx| view.read(cx).hovered_link().is_some())
        });
        self.press(at, Modifiers::command());
    }

    fn keys(&mut self, keys: &str) {
        self.vcx.simulate_keystrokes(keys);
        self.vcx.run_until_parked();
    }

    fn reader_has_keys(&mut self) -> bool {
        let Some(reader) = self.reader() else {
            return false;
        };
        self.vcx
            .update(|window, cx| reader.read(cx).focus_handle(cx).is_focused(window))
    }

    fn terminal_has_keys(&mut self) -> bool {
        let view = self.terminal();
        self.vcx
            .update(|window, cx| view.read(cx).focus_handle().is_focused(window))
    }

    /// The middle of the first character of row `ix`.
    fn row(&mut self, ix: usize) -> Point<Pixels> {
        self.vcx.update(|window, _| window.refresh());
        self.vcx.run_until_parked();
        let name: &'static str = Box::leak(format!("reader-row:{ix}").into_boxed_str());
        let row = self.vcx.debug_bounds(name).expect("the row is drawn");
        point(row.left() + px(28.0), row.bottom() - px(11.0))
    }

    fn click_row(&mut self, ix: usize) {
        let at = self.row(ix);
        self.press(at, Modifiers::none());
    }
}

fn path(shown: &mut Shown, reader: &Entity<ReaderView>) -> PathBuf {
    shown.vcx.update(|_, cx| reader.read(cx).path().to_owned())
}

#[gpui::test]
async fn a_click_reads_the_file_and_gives_it_the_keys(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    assert_eq!(path(&mut shown, &reader), home.join("plan.md"));
    assert!(shown.reader_has_keys());
    assert_eq!(cx.opened_path(), None, "not in the default app too");
}

#[gpui::test]
async fn closing_the_reader_keeps_the_terminal(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    for key in ["escape", "cmd-w"] {
        shown.read_plan();
        shown.keys(key);
        assert!(shown.reader().is_none(), "{key} closes the reader");
        assert_eq!(shown.tabs(), 1, "{key} closes nothing else");
        assert!(shown.terminal_has_keys(), "after {key}");
    }
}

/// With the keys in the terminal, Escape is the program's.
#[gpui::test]
async fn escape_in_the_terminal_leaves_the_reader(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    shown.read_plan();
    shown.keys("cmd-left escape");
    assert!(shown.reader().is_some());
}

/// ⌘ and an arrow go through the panes and the reader, whose outline
/// shows where the keys are.
#[gpui::test]
async fn the_reader_is_a_stop_beside_the_panes(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    shown.read_plan();
    let outlined = |t: &mut Shown| {
        t.vcx.update(|window, _| window.refresh());
        t.vcx.run_until_parked();
        t.vcx.debug_bounds("reader-ring").is_some()
    };
    let dimmed = |t: &mut Shown| {
        let view = t.terminal();
        t.vcx.update(|_, cx| view.read(cx).is_dimmed())
    };
    cx.update(|cx| cx.set_reduce_motion(true));
    assert!(outlined(&mut shown) && dimmed(&mut shown));

    for (there, back) in [("cmd-left", "cmd-right"), ("cmd-up", "cmd-down")] {
        shown.keys(there);
        assert!(shown.terminal_has_keys(), "after {there}");
        assert!(!outlined(&mut shown) && !dimmed(&mut shown));
        shown.keys(back);
        assert!(shown.reader_has_keys(), "after {back}");
        assert!(outlined(&mut shown) && dimmed(&mut shown));
    }

    // A split starts a new terminal, which has the keys.
    shown.keys("cmd-d");
    assert!(shown.terminal_has_keys(), "after a split");
    shown.keys("cmd-right");
    assert!(shown.reader_has_keys(), "after the last pane");
    shown.keys("cmd-right");
    assert!(shown.terminal_has_keys(), "around");
}

/// A click moves the keys as the arrows do: the outline follows, and the
/// next arrow starts from there.
#[gpui::test]
async fn a_click_in_the_reader_makes_it_the_stop(cx: &mut TestAppContext) {
    install(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut shown = Shown::open(cx).await;
    shown.read_plan();
    shown.keys("cmd-left");
    assert!(shown.terminal_has_keys());
    let at = shown.row(0) + point(px(200.0), px(0.0));
    shown.press(at, Modifiers::none());
    assert!(shown.reader_has_keys(), "after the click");
    shown.vcx.update(|window, _| window.refresh());
    shown.vcx.run_until_parked();
    assert!(shown.vcx.debug_bounds("reader-ring").is_some(), "outlined");
    shown.keys("cmd-left");
    assert!(shown.terminal_has_keys(), "back to the pane");
}

/// What had the keys gets them back: after another tab, and after the
/// palette, whose commands then go to it.
#[gpui::test]
async fn the_reader_gets_its_keys_back(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    shown.read_plan();
    let handle = shown.handle;
    handle
        .update(&mut shown.vcx, |root, window, cx| {
            root.new_tab(window, cx);
            assert!(root.terminal().is_some());
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    shown.vcx.run_until_parked();
    assert!(shown.reader_has_keys(), "back in its tab");

    shown.keys("cmd-k");
    let palette = |t: &mut Shown| {
        t.handle
            .update(&mut t.vcx, |root, _, _| root.palette().is_some())
            .unwrap()
    };
    assert!(palette(&mut shown), "the palette is open");
    shown.vcx.simulate_input("close pane");
    shown.keys("enter");
    assert!(!palette(&mut shown));
    assert!(shown.reader().is_none(), "Close pane closes the reader");
    assert_eq!(shown.tabs(), 2);
    assert!(shown.terminal_has_keys());
}

/// The file changing while the user types elsewhere takes no keys.
#[gpui::test]
async fn an_update_leaves_the_keys_in_the_terminal(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    shown.keys("cmd-left");
    save(&home.join("plan.md"), "one\n");
    shown.vcx.executor().advance_clock(Duration::from_secs(5));
    shown.wait("the new version", |t| {
        t.vcx
            .update(|_, cx| reader.read(cx).document().unwrap().rows.len() == 1)
    });
    assert!(shown.terminal_has_keys());
}

#[gpui::test]
async fn links_go_where_they_belong(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();

    shown.click_row(1);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.example"));
    shown.click_row(2);
    assert_eq!(cx.opened_path(), Some(home.join("a.txt")));
    assert_eq!(path(&mut shown, &reader), home.join("plan.md"));

    shown.click_row(0);
    let next = home.join("docs/next.md");
    assert_eq!(
        cx.update(|cx| last_link_action(cx)),
        Some(LinkAction::Document(next.clone()))
    );
    shown.wait("the heading", |t| {
        t.vcx
            .update(|_, cx| reader.read(cx).scroll_top().item_ix == 80)
    });
    assert_eq!(path(&mut shown, &reader), next);
}

/// Each tab has its own reader; a hidden one leaves its file alone and
/// catches up when it shows again.
#[gpui::test]
async fn a_reader_belongs_to_its_tab(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    let handle = shown.handle;
    handle
        .update(&mut shown.vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    shown.vcx.run_until_parked();
    assert!(shown.reader().is_none(), "the new tab has none");

    let rows = |shown: &mut Shown| {
        shown
            .vcx
            .update(|_, cx| reader.read(cx).document().unwrap().rows.len())
    };
    save(&home.join("plan.md"), "one\n");
    shown.vcx.executor().advance_clock(Duration::from_secs(5));
    shown.vcx.run_until_parked();
    assert_eq!(rows(&mut shown), 3, "not read while hidden");
    handle
        .update(&mut shown.vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    shown.wait("the new version", |t| rows(t) == 1);
}

impl Shown {
    /// What a program in tab `ix` gets for `kimbo show file`.
    fn show(&mut self, ix: usize, file: &Path) -> Result<(), Refusal> {
        let pid = self.pid(ix);
        self.ask(pid, None, file)
    }

    fn pid(&mut self, ix: usize) -> u32 {
        self.handle
            .update(&mut self.vcx, |root, _, cx| {
                let view = root.tabs().panes(ix).active_view();
                view.read(cx).pane().pid()
            })
            .unwrap()
    }

    fn ask(&mut self, pid: u32, session: Option<&str>, file: &Path) -> Result<(), Refusal> {
        self.ask_for(pid, session, file.to_owned().into())
    }

    fn ask_for(&mut self, pid: u32, session: Option<&str>, target: Target) -> Result<(), Refusal> {
        let (asked, answer) = Asked::new(Request {
            target,
            pid,
            session: session.map(str::to_owned),
        });
        self.vcx.cx.update(|cx| claude::show::answer(asked, cx));
        let mut reply = None;
        self.wait("an answer", |_| {
            reply = answer.try_recv().ok();
            reply.is_some()
        });
        let Some(Reply(result)) = reply else {
            unreachable!("waited for it")
        };
        result
    }
}

/// The user types on: the file shows, the keys stay.
#[gpui::test]
async fn a_program_shows_a_file_without_the_keys(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let (plan, next) = (home.join("plan.md"), home.join("docs/next.md"));
    assert_eq!(shown.show(0, &plan), Ok(()));
    let reader = shown.reader().expect("beside the terminal");
    assert_eq!(path(&mut shown, &reader), plan);
    assert!(shown.terminal_has_keys());

    assert_eq!(shown.show(0, &next), Ok(()), "over a program's file");
    assert_eq!(path(&mut shown, &reader), next);
    assert!(shown.terminal_has_keys());

    shown.keys("cmd-right");
    assert!(shown.reader_has_keys());
    assert_eq!(shown.show(0, &plan), Err(Refusal::InUse), "being read");
    assert_eq!(shown.show(0, &next), Ok(()), "on screen already");
    assert!(shown.reader_has_keys());
    assert_eq!(path(&mut shown, &reader), next);
}

#[gpui::test]
async fn a_program_leaves_the_users_file_alone(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    shown.keys("cmd-left");
    let next = home.join("docs/next.md");
    assert_eq!(shown.show(0, &next), Err(Refusal::InUse));
    assert_eq!(path(&mut shown, &reader), home.join("plan.md"));

    shown.keys("cmd-right escape");
    assert_eq!(shown.show(0, &next), Ok(()), "once it is closed");
}

/// A link the user follows makes the page theirs.
#[gpui::test]
async fn a_program_leaves_a_followed_link_alone(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let plan = home.join("plan.md");
    assert_eq!(shown.show(0, &plan), Ok(()));
    let reader = shown.reader().unwrap();
    shown.wait("the document", |t| {
        t.vcx.update(|_, cx| reader.read(cx).document().is_some())
    });
    shown.click_row(0);
    assert_eq!(path(&mut shown, &reader), home.join("docs/next.md"));
    assert!(shown.reader_has_keys(), "the click gave it the keys");
    shown.keys("cmd-left");
    assert!(shown.terminal_has_keys());
    assert_eq!(shown.show(0, &plan), Err(Refusal::InUse));
}

#[gpui::test]
async fn a_file_waits_in_the_tab_that_asked(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let handle = shown.handle;
    handle
        .update(&mut shown.vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    shown.vcx.run_until_parked();
    assert_eq!(shown.show(0, &home.join("plan.md")), Ok(()));
    let front = |t: &mut Shown| {
        t.handle
            .update(&mut t.vcx, |root, _, _| root.tabs().active())
            .unwrap()
    };
    assert_eq!(front(&mut shown), 1, "the tab in front stays");
    assert!(shown.reader().is_none(), "and shows nothing new");
    assert!(shown.terminal_has_keys());
    handle
        .update(&mut shown.vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    shown.vcx.run_until_parked();
    assert!(shown.reader().is_some(), "it is there");
    assert!(shown.terminal_has_keys());
}

#[gpui::test]
async fn what_cannot_be_shown_is_refused(cx: &mut TestAppContext) {
    let home = install(cx);
    let link = home.join("link.md");
    std::fs::write(home.join(".env"), "KEY=1").unwrap();
    std::os::unix::fs::symlink(home.join(".env"), &link).unwrap();
    std::fs::write(home.join("data.bin"), [b'a', 0, 0xff]).unwrap();
    std::fs::create_dir(home.join("folder.md")).unwrap();
    std::fs::write(home.join("big.md"), vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    let mut shown = Shown::open(cx).await;
    for (file, why) in [
        ("link.md", Refusal::Private),
        (".env", Refusal::Private),
        ("data.bin", Refusal::NotText),
        ("none.md", Refusal::NoFile),
        ("folder.md", Refusal::NoFile),
        ("big.md", Refusal::TooLarge),
    ] {
        assert_eq!(shown.show(0, &home.join(file)), Err(why), "{file}");
    }

    let plan = home.join("plan.md");
    // Process 1 is above every shell, never under one.
    assert_eq!(shown.ask(1, None, &plan), Err(Refusal::NoPane));
    assert_eq!(shown.ask(1, Some("s-1"), &plan), Err(Refusal::NoPane));

    shown.vcx.simulate_resize(gpui::size(px(600.0), px(600.0)));
    assert_eq!(shown.show(0, &plan), Err(Refusal::TooNarrow));
    assert!(shown.reader().is_none(), "nothing was shown");
}

/// In tmux a process is not under its terminal's shell; the Claude session
/// it runs in still names the pane.
#[gpui::test]
async fn a_claude_session_finds_its_pane(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let pane = shown
        .handle
        .update(&mut shown.vcx, |root, _, _| root.tabs().panes(0).ids()[0])
        .unwrap();
    shown
        .vcx
        .cx
        .update(|cx| ClaudeMonitor::show_session_for_test(cx, pane, "s-1"));
    let plan = home.join("plan.md");
    assert_eq!(shown.ask(1, Some("s-1"), &plan), Ok(()));
    assert!(shown.reader().is_some());
}

/// A file line by line, from the line that was asked for, which stays in
/// place while the file is written above and below it.
#[gpui::test]
async fn a_text_file_is_read_line_by_line(cx: &mut TestAppContext) {
    let home = install(cx);
    let file = home.join("app.toml");
    let text: Vec<String> = (1..=300).map(|n| format!("key{n} = {n}\n")).collect();
    std::fs::write(&file, text.concat()).unwrap();
    let mut shown = Shown::open(cx).await;
    let pid = shown.pid(0);
    let target = |line| Target {
        path: file.clone(),
        line: Some(line),
    };
    assert_eq!(shown.ask_for(pid, None, target(150)), Ok(()));
    let reader = shown.reader().unwrap();
    let top = |t: &mut Shown| t.vcx.update(|_, cx| reader.read(cx).scroll_top().item_ix);
    shown.wait("line 150", |t| top(t) == 145);
    assert_eq!(shown.ask_for(pid, None, target(200)), Ok(()));
    assert_eq!(top(&mut shown), 195, "another line of the same file");

    let mut edited = text;
    edited[0] = "key1 = \"new\"\nadded = 1\n".into();
    edited[299] = "last = 1\n".into();
    save(&file, &edited.concat());
    shown.vcx.executor().advance_clock(Duration::from_secs(5));
    shown.wait("the new version", |t| {
        t.vcx
            .update(|_, cx| reader.read(cx).document().unwrap().rows.len() == 301)
    });
    assert_eq!(top(&mut shown), 196, "the same line is on top");
}

/// The context menu reads the file named under the pointer, whatever its
/// type; ⌘-click still opens it in its default app.
#[gpui::test]
async fn the_context_menu_reads_any_text_file(cx: &mut TestAppContext) {
    let home = install(cx);
    std::fs::write(home.join("run.sh"), "#!/bin/sh\necho one\necho two\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(home.join("run.sh"), mode).unwrap();
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '~/run.sh:3 words'; exec cat >/dev/null".into(),
    ]);
    cx.update(|cx| cx.set_global(launch));
    let mut shown = Shown::open(cx).await;
    let view = shown.terminal();
    shown.wait("the path shows", |t| {
        t.vcx
            .update(|_, cx| view.read(cx).visible_text()[0].starts_with("~/run.sh"))
    });
    let open_menu = |t: &mut Shown, col: u16| {
        let at = t.vcx.update(|_, cx| {
            let cell = view.read(cx).cell_bounds(col, 0).expect("drawn");
            cell.center()
        });
        t.vcx.simulate_mouse_move(at, None, Modifiers::none());
        t.wait("the lookup", |t| {
            t.vcx
                .update(|_, cx| view.read(cx).hovered_link().is_some() == (col < 8))
        });
        t.vcx
            .simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        t.vcx
            .simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        t.vcx.update(|window, _| window.refresh());
        t.vcx.run_until_parked();
        t.vcx.debug_bounds("terminal-menu-item:Read in Kimbo")
    };
    assert!(open_menu(&mut shown, 14).is_none(), "not on a word");
    shown.keys("escape");
    let item = open_menu(&mut shown, 3).expect("on a file");
    shown.press(item.center(), Modifiers::none());
    shown.wait("the document", |t| {
        t.reader()
            .is_some_and(|r| t.vcx.update(|_, cx| r.read(cx).document().is_some()))
    });
    let reader = shown.reader().unwrap();
    assert_eq!(path(&mut shown, &reader), home.join("run.sh"));
    assert!(shown.reader_has_keys());
    let marked = shown.vcx.update(|_, cx| reader.read(cx).marked_row());
    assert_eq!(marked, Some(2), "line 3");
    assert_eq!(cx.opened_path(), None);
}

/// The command itself, in a pane's shell, over the app's socket.
#[gpui::test]
async fn the_command_shows_a_file_beside_its_shell(cx: &mut TestAppContext) {
    let home = install(cx);
    let result = home.join("result");
    let mut launch = TerminalLaunch::isolated_sh(home.clone());
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        format!(
            "cd '{home}'; until [ -S .kimbo/notify.sock ]; do sleep 0.05; done; \
             HOME='{home}' '{kimbo}' --cli show docs/next.md >out 2>&1; \
             echo $? >status; mv status '{result}'; exec cat",
            home = home.display(),
            kimbo = env!("CARGO_BIN_EXE_kimbo"),
            result = result.display(),
        ),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        claude::install(
            cx,
            ClaudeEnv {
                home: Some(ClaudeHome::new(&home)),
                ..Default::default()
            },
        );
        claude::notify_socket::start(cx);
    });
    let mut shown = Shown::open(cx).await;
    shown.wait("the command", |_| result.exists());
    let out = std::fs::read_to_string(home.join("out")).unwrap();
    let next = home.join("docs/next.md");
    assert_eq!(out, format!("Showing {}\n", next.display()));
    assert_eq!(std::fs::read_to_string(&result).unwrap(), "0\n");
    let reader = shown.reader().expect("the reader");
    assert_eq!(path(&mut shown, &reader), next);
    assert!(shown.terminal_has_keys());
    cx.update(claude::notify_socket::stop);
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
async fn without_the_setting_the_default_app_opens_it(cx: &mut TestAppContext) {
    let home = install(cx);
    cx.update(|cx| kimbo::settings::update(cx, |s| s.prefs.markdown_reader = false));
    let mut shown = Shown::open(cx).await;
    shown.click_plan();
    let plan = home.join("plan.md");
    shown.wait("the default app", |t| {
        t.vcx.update(|_, cx| last_link_action(cx)) == Some(LinkAction::OpenedPath(plan.clone()))
    });
    assert_eq!(cx.opened_path(), Some(plan));
    assert!(shown.reader().is_none());
}

#[gpui::test]
async fn a_drag_selects_and_copies(cx: &mut TestAppContext) {
    let home = install(cx);
    save(
        &home.join("plan.md"),
        "First line\n\n[web](https://a.example)\n",
    );
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();

    let word = shown.row(0) + point(px(28.0), px(0.0));
    shown.press(word, Modifiers::none());
    shown.vcx.simulate_event(gpui::MouseDownEvent {
        position: word,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    shown.vcx.run_until_parked();
    shown.vcx.simulate_keystrokes("cmd-c");
    assert_eq!(copied(cx).as_deref(), Some("First"));

    // From before the first letter to far right of the link, let go on it.
    let from = shown.row(0) + point(px(-20.0), px(0.0));
    let link = shown.row(1) + point(px(200.0), px(0.0));
    let left = Some(MouseButton::Left);
    shown
        .vcx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    shown.vcx.simulate_mouse_move(link, left, Modifiers::none());
    shown
        .vcx
        .simulate_mouse_up(link, MouseButton::Left, Modifiers::none());
    shown.vcx.run_until_parked();
    shown.vcx.simulate_keystrokes("cmd-c");
    assert_eq!(copied(cx).as_deref(), Some("First line\n\nweb"));

    // Letting go of a drag inside a link does not follow it.
    let start = shown.row(1);
    let end = start + point(px(14.0), px(0.0));
    shown
        .vcx
        .simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    shown.vcx.simulate_mouse_move(end, left, Modifiers::none());
    shown
        .vcx
        .simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    shown.vcx.run_until_parked();
    assert_eq!(cx.opened_url(), None);

    shown.vcx.simulate_keystrokes("cmd-a cmd-c");
    assert_eq!(copied(cx).as_deref(), Some("First line\n\nweb"));

    // The file changed under the selection: nothing else is selected.
    save(&home.join("plan.md"), "Other\n");
    shown.vcx.executor().advance_clock(Duration::from_secs(1));
    shown.wait("the new version", |t| {
        t.vcx
            .update(|_, cx| reader.read(cx).document().unwrap().rows.len())
            == 1
    });
    let selected = shown.vcx.update(|_, cx| reader.read(cx).selected_text());
    assert_eq!(selected, None);
}

#[gpui::test]
async fn find_goes_through_the_document(cx: &mut TestAppContext) {
    let home = install(cx);
    let long = "text\n\n".repeat(200);
    save(
        &home.join("plan.md"),
        &format!("needle in\n\n{long}Needle in\n\n{long}"),
    );
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    let row = shown.row(0);
    shown.press(row, Modifiers::none());
    shown.vcx.simulate_keystrokes("cmd-f");
    shown.vcx.simulate_input("needle in");
    shown.vcx.run_until_parked();
    let status = |t: &mut Shown| {
        t.vcx.run_until_parked();
        t.vcx.update(|_, cx| {
            let reader = reader.read(cx);
            (reader.find_status().text(), reader.scroll_top().item_ix)
        })
    };
    assert_eq!(status(&mut shown), ("1/2".into(), 0));

    shown.vcx.simulate_keystrokes("enter");
    shown.wait("the second match", |t| (150..=201).contains(&status(t).1));
    assert_eq!(status(&mut shown).0, "2/2");
    assert!(shown.vcx.debug_bounds("reader-row:201").is_some());

    // The bar closes first, then the reader.
    shown.vcx.simulate_keystrokes("escape");
    assert_eq!(status(&mut shown).0, "0/0");
    assert!(shown.reader().is_some());
    shown.vcx.simulate_keystrokes("escape");
    shown.vcx.run_until_parked();
    assert!(shown.reader().is_none());
    assert!(shown.terminal_has_keys());
}

/// Every reader has the same size; the terminal keeps its own.
#[gpui::test]
async fn the_text_grows_in_every_reader(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    shown.read_plan();
    let handle = shown.handle;
    handle
        .update(&mut shown.vcx, |root, window, cx| root.new_tab(window, cx))
        .unwrap();
    shown.vcx.run_until_parked();
    shown.read_plan();
    let height = |t: &mut Shown| {
        t.vcx.update(|window, _| window.refresh());
        t.vcx.run_until_parked();
        f32::from(t.vcx.debug_bounds("reader-row:1").unwrap().size.height)
    };
    let font = |t: &mut Shown| t.vcx.update(|_, cx| kimbo::look::current(cx).font.size);
    let (before, terminal) = (height(&mut shown), font(&mut shown));

    let row = shown.row(0) + point(px(200.0), px(0.0));
    shown.press(row, Modifiers::none());
    shown
        .vcx
        .simulate_keystrokes("cmd-= cmd-= cmd-= cmd-= cmd-=");
    let after = height(&mut shown);
    assert!(after > before + 8.0, "{before} became {after}");
    handle
        .update(&mut shown.vcx, |root, window, cx| {
            root.activate_tab(0, window, cx)
        })
        .unwrap();
    assert_eq!(height(&mut shown), after, "the other tab's");
    assert_eq!(font(&mut shown), terminal);
}

fn save(path: &Path, text: &str) {
    let new = path.with_extension("new");
    std::fs::write(&new, text).unwrap();
    std::fs::rename(new, path).unwrap();
}
