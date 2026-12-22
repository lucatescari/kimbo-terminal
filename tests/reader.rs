//! The Markdown reader on the gpui test platform: a ⌘-click in the
//! terminal opens it, the keys stay where they were, and closing it never
//! closes a terminal.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    point, px, Entity, Focusable, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, WindowHandle,
};
use kimbo::links::open::{last_link_action, LinkAction, PathResolver};
use kimbo::reader::ReaderView;
use kimbo::{open_main_window, KimboWindow, TerminalLaunch, TerminalView};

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
        self.wait("the document", |t| {
            t.reader()
                .is_some_and(|r| t.vcx.update(|_, cx| r.read(cx).document().is_some()))
        });
        self.reader().unwrap()
    }

    fn terminal_has_keys(&mut self) -> bool {
        let view = self.terminal();
        self.vcx
            .update(|window, cx| view.read(cx).focus_handle().is_focused(window))
    }

    /// Clicks the first characters of row `ix`.
    fn click_row(&mut self, ix: usize) {
        let name: &'static str = Box::leak(format!("reader-row:{ix}").into_boxed_str());
        let row = self.vcx.debug_bounds(name).expect("the row is drawn");
        self.press(
            point(row.left() + px(32.0), row.bottom() - px(11.0)),
            Modifiers::none(),
        );
    }
}

fn path(shown: &mut Shown, reader: &Entity<ReaderView>) -> PathBuf {
    shown.vcx.update(|_, cx| reader.read(cx).path().to_owned())
}

#[gpui::test]
async fn a_click_reads_the_file_and_leaves_the_keys(cx: &mut TestAppContext) {
    let home = install(cx);
    let mut shown = Shown::open(cx).await;
    let reader = shown.read_plan();
    assert_eq!(path(&mut shown, &reader), home.join("plan.md"));
    assert!(shown.terminal_has_keys());
    assert_eq!(cx.opened_path(), None, "not in the default app too");
}

#[gpui::test]
async fn closing_the_reader_keeps_the_terminal(cx: &mut TestAppContext) {
    install(cx);
    let mut shown = Shown::open(cx).await;
    for key in ["escape", "cmd-w"] {
        let reader = shown.read_plan();
        shown.vcx.update(|window, cx| {
            let focus = reader.focus_handle(cx);
            window.focus(&focus, cx);
        });
        shown.vcx.run_until_parked();
        assert!(!shown.terminal_has_keys());
        shown.vcx.simulate_keystrokes(key);
        shown.vcx.run_until_parked();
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
    shown.vcx.simulate_keystrokes("escape");
    shown.vcx.run_until_parked();
    assert!(shown.reader().is_some());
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

fn save(path: &Path, text: &str) {
    let new = path.with_extension("new");
    std::fs::write(&new, text).unwrap();
    std::fs::rename(new, path).unwrap();
}
