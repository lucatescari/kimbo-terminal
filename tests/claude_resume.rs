//! Continuing Claude sessions after a restart: what is saved, what is
//! offered, and what a click starts. `claude` is a script that prints its
//! arguments; every pane runs a real `/bin/sh` with a temporary `HOME`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, WindowHandle};
use kimbo::claude::monitor::ClaudeMonitor;
use kimbo::data::DataPaths;
use kimbo::engine::conformance::row_text;
use kimbo::panes::PaneId;
use kimbo::settings::model::{ClaudeResume, Settings};
use kimbo::startup::Startup;
use kimbo::{
    KimboWindow, Quit, QuitRequests, ResumeAllClaude, ResumeClaude, TerminalView, WindowControls,
};
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(10);
const ONE: &str = "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d";
const TWO: &str = "aaaaaaaa-0000-4000-8000-000000000002";

struct TempRoot(PathBuf);
impl gpui::Global for TempRoot {}
impl Drop for TempRoot {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A temp root whose shells find the stand-in for `claude`.
fn root(tag: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("kimbo-test-resume-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    for dir in ["own", "home", "bin", "work"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let claude = root.join("bin/claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\necho \"claude got $# arguments: $*\"\necho \"in ${PWD##*/}\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        root.join("home/.profile"),
        format!("PATH='{}':$PATH\n", root.join("bin").display()),
    )
    .unwrap();
    root
}

fn leaf(cwd: &Path, claude: Option<&str>) -> Value {
    json!({"kind": "leaf", "cwd": cwd, "claude": claude})
}

fn split(first: Value, second: Value) -> Value {
    json!({"kind": "split", "direction": "right", "ratio": 0.5, "first": first, "second": second})
}

fn save(root: &Path, tree: Value) {
    let session = json!({
        "version": 2, "savedAt": 1,
        "windows": [{"key": "main", "activeTab": 0, "tabs": [{"focusedLeaf": 0, "tree": tree}]}],
    });
    std::fs::write(root.join("own/session.json"), session.to_string()).unwrap();
}

fn saved_sessions(root: &Path) -> Vec<Option<String>> {
    fn walk(node: &Value, out: &mut Vec<Option<String>>) {
        if node["kind"] == "leaf" {
            out.push(node["claude"].as_str().map(str::to_string));
        } else {
            walk(&node["first"], out);
            walk(&node["second"], out);
        }
    }
    let bytes = std::fs::read(root.join("own/session.json")).unwrap();
    let file: Value = serde_json::from_slice(&bytes).unwrap();
    let mut out = Vec::new();
    walk(&file["windows"][0]["tabs"][0]["tree"], &mut out);
    out
}

async fn launch(
    cx: &mut TestAppContext,
    root: &Path,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    launch_with(cx, root, ClaudeResume::Ask).await
}

async fn launch_with(
    cx: &mut TestAppContext,
    root: &Path,
    resume: ClaudeResume,
) -> (WindowHandle<KimboWindow>, VisualTestContext) {
    // The panes' reader threads wake the views from outside the test
    // scheduler.
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(WindowControls::recording());
        cx.set_global(QuitRequests::default());
        kimbo::init(cx);
        // First: it sets the shell of the settings.
        kimbo::settings_apply::install(cx, Some(DataPaths::new(root.join("own"))));
        kimbo::settings::update(cx, |s| s.prefs.claude_resume = resume);
        cx.set_global(kimbo::TerminalLaunch::isolated_sh(root.join("home")));
        let data = DataPaths::new(root.join("own"));
        cx.set_global(Startup::load(data, &Settings::defaults()));
        cx.set_global(TempRoot(root.to_path_buf()));
    });
    let handles = cx.update(kimbo::open_launch_windows).await.expect("opens");
    let handle = handles[0];
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    (handle, vcx)
}

fn panes(
    vcx: &mut VisualTestContext,
    handle: WindowHandle<KimboWindow>,
) -> Vec<(PaneId, Entity<TerminalView>)> {
    handle
        .update(vcx, |root, _, _| {
            let panes = root.tabs().panes(0);
            let ids = panes.ids().into_iter();
            ids.map(|id| (id, panes.view(id).unwrap().clone()))
                .collect()
        })
        .unwrap()
}

fn pid(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> u32 {
    vcx.update(|_, cx| view.read(cx).pane().pid())
}

/// The pane's text with its wrapped rows joined.
fn text(vcx: &mut VisualTestContext, view: &Entity<TerminalView>) -> String {
    vcx.update(|_, cx| {
        let engine = view.read(cx).pane().engine();
        let (_, rows) = engine.size();
        let top = -(engine.history_len() as isize);
        (top..rows as isize)
            .map(|y| row_text(&**engine, y).unwrap_or_default())
            .collect()
    })
}

fn wait(
    vcx: &mut VisualTestContext,
    what: &str,
    mut ok: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        vcx.run_until_parked();
        if ok(vcx) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_idle(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>, count: usize) {
    wait(vcx, "the shells wait at their prompts", |vcx| {
        handle
            .update(vcx, |root, _, cx| root.tabs().resumable(cx).len() == count)
            .unwrap()
    });
}

fn toasts(vcx: &mut VisualTestContext, handle: WindowHandle<KimboWindow>) -> Vec<String> {
    handle
        .update(vcx, |root, _, _| {
            let shown = root.toasts().into_iter();
            shown.map(|t| t.message.to_string()).collect()
        })
        .unwrap()
}

/// The session id of the Claude that runs in a pane is saved with it, and
/// one that is no plain id is not.
#[gpui::test]
async fn the_running_session_is_saved_per_pane(cx: &mut TestAppContext) {
    let root = root("save");
    save(
        &root,
        split(
            leaf(&root.join("work"), None),
            leaf(&root.join("work"), None),
        ),
    );
    let (handle, mut vcx) = launch(cx, &root).await;
    let ids: Vec<PaneId> = panes(&mut vcx, handle).iter().map(|(id, _)| *id).collect();
    vcx.update(|_, cx| {
        ClaudeMonitor::show_session_for_test(cx, ids[0], "--continue");
        ClaudeMonitor::show_session_for_test(cx, ids[1], TWO);
    });
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(saved_sessions(&root), [None, Some(TWO.to_string())]);
}

/// A restart offers the sessions and starts none; a command in the palette
/// continues the focused pane's in its folder and leaves the other pane.
#[gpui::test]
async fn a_restart_only_offers_and_one_pane_resumes_alone(cx: &mut TestAppContext) {
    let root = root("one");
    let work = root.join("work");
    save(&root, split(leaf(&work, Some(ONE)), leaf(&work, Some(TWO))));
    let (handle, mut vcx) = launch(cx, &root).await;
    assert_eq!(
        toasts(&mut vcx, handle),
        ["2 Claude sessions were running here"]
    );
    wait_idle(&mut vcx, handle, 2);
    let before = panes(&mut vcx, handle);
    for (_, view) in &before {
        assert!(!text(&mut vcx, view).contains("claude got"));
    }
    let pids = [pid(&mut vcx, &before[0].1), pid(&mut vcx, &before[1].1)];

    vcx.dispatch_action(ResumeClaude);
    wait(&mut vcx, "the first pane runs Claude", |vcx| {
        let view = panes(vcx, handle)[0].1.clone();
        text(vcx, &view).contains("in work")
    });
    let after = panes(&mut vcx, handle);
    let shown = text(&mut vcx, &after[0].1);
    let wanted = format!("claude got 2 arguments: --resume {ONE}");
    let squeezed = |s: &str| s.split_whitespace().collect::<String>();
    assert!(squeezed(&shown).contains(&squeezed(&wanted)), "{shown}");
    assert_eq!(after[0].0, before[0].0, "the pane keeps its place");
    assert_ne!(pid(&mut vcx, &after[0].1), pids[0]);
    assert_eq!(pid(&mut vcx, &after[1].1), pids[1], "the other pane stays");
    assert!(!text(&mut vcx, &after[1].1).contains("claude got"));

    // Both are there after another restart, also while Kimbo has not seen
    // the resumed one run yet: a Claude that fails to start loses nothing.
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(
        saved_sessions(&root),
        [Some(ONE.to_string()), Some(TWO.to_string())]
    );
}

#[gpui::test]
async fn all_sessions_of_the_window_resume_at_once(cx: &mut TestAppContext) {
    let root = root("all");
    let work = root.join("work");
    save(&root, split(leaf(&work, Some(ONE)), leaf(&work, Some(TWO))));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 2);
    vcx.dispatch_action(ResumeAllClaude);
    wait(&mut vcx, "both panes run Claude", |vcx| {
        let shown = panes(vcx, handle);
        shown
            .iter()
            .all(|(_, view)| text(vcx, view).contains("in work"))
    });
    assert_eq!(
        toasts(&mut vcx, handle).len(),
        1,
        "started ones are not offered again"
    );
    // Kimbo sees them run: nothing is left to resume, also once they end.
    let ids: Vec<PaneId> = panes(&mut vcx, handle).iter().map(|(id, _)| *id).collect();
    vcx.update(|_, cx| {
        ClaudeMonitor::show_session_for_test(cx, ids[0], ONE);
        ClaudeMonitor::show_session_for_test(cx, ids[1], TWO);
    });
    vcx.run_until_parked();
    assert!(handle
        .update(&mut vcx, |root, _, cx| root.tabs().resumable(cx).is_empty())
        .unwrap());
}

/// A click on the offer runs inside an update of the window, unlike the
/// command: it must still start every session.
#[gpui::test]
async fn a_click_on_the_offer_resumes_all_sessions(cx: &mut TestAppContext) {
    let root = root("click");
    let work = root.join("work");
    save(&root, split(leaf(&work, Some(ONE)), leaf(&work, Some(TWO))));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 2);
    let id = handle
        .update(&mut vcx, |root, _, _| root.toasts()[0].id)
        .unwrap();
    let selector: &'static str = Box::leak(format!("toast-{}", id.0).into_boxed_str());
    let offer = vcx.debug_bounds(selector).expect("the offer is drawn");
    vcx.simulate_click(offer.center(), Modifiers::none());
    wait(&mut vcx, "both panes run Claude", |vcx| {
        let shown = panes(vcx, handle);
        shown
            .iter()
            .all(|(_, view)| text(vcx, view).contains("in work"))
    });
}

/// No offer and no command for an id that is none, or a folder that is gone.
#[gpui::test]
async fn a_bad_id_or_a_missing_folder_is_not_offered(cx: &mut TestAppContext) {
    let root = root("bad");
    let bad = leaf(&root.join("work"), Some("x'; echo oops; '"));
    save(&root, split(bad, leaf(&root.join("gone"), Some(ONE))));
    let (handle, mut vcx) = launch(cx, &root).await;
    assert!(toasts(&mut vcx, handle).is_empty());
    let pids: Vec<u32> = panes(&mut vcx, handle)
        .iter()
        .map(|(_, v)| pid(&mut vcx, v))
        .collect();
    vcx.dispatch_action(ResumeAllClaude);
    vcx.dispatch_action(ResumeClaude);
    vcx.run_until_parked();
    let after: Vec<u32> = panes(&mut vcx, handle)
        .iter()
        .map(|(_, v)| pid(&mut vcx, v))
        .collect();
    assert_eq!(after, pids);
    assert_eq!(
        toasts(&mut vcx, handle),
        [
            "No Claude session to resume in this window",
            "No Claude session to resume in this pane"
        ]
    );
}

/// A pane where something else runs is left alone.
#[gpui::test]
async fn a_busy_pane_is_left_alone(cx: &mut TestAppContext) {
    let root = root("busy");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    let before = pid(&mut vcx, &view);
    vcx.update(|_, cx| view.read(cx).pane().write(b"sleep 30\n"));
    wait_idle(&mut vcx, handle, 0);
    vcx.dispatch_action(ResumeClaude);
    vcx.run_until_parked();
    let now = panes(&mut vcx, handle)[0].1.clone();
    assert_eq!(pid(&mut vcx, &now), before);
}

/// A key (^U clears the empty line), so Kimbo knows the pane is in use; then
/// `line`, as the test platform has no input method to type it with.
fn type_here(vcx: &mut VisualTestContext, view: &Entity<TerminalView>, line: &str) {
    vcx.update(|window, cx| {
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("ctrl-u");
    let line = format!("{line}\n");
    vcx.update(|_, cx| view.read(cx).pane().write(line.as_bytes()));
    vcx.run_until_parked();
}

/// A shell with something of the user's in the background keeps it: neither
/// "all" nor the pane's own command ends it.
#[gpui::test]
async fn a_job_in_the_background_is_never_ended(cx: &mut TestAppContext) {
    let root = root("job");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    let before = pid(&mut vcx, &view);
    type_here(&mut vcx, &view, "sleep 60 & echo star''ted");
    wait(&mut vcx, "the job runs", |vcx| {
        text(vcx, &view).contains("started")
    });
    wait_idle(&mut vcx, handle, 1);
    vcx.dispatch_action(ResumeAllClaude);
    vcx.dispatch_action(ResumeClaude);
    wait(&mut vcx, "both were answered", |vcx| {
        toasts(vcx, handle).contains(&"Something still runs in this pane".to_string())
    });
    assert!(toasts(&mut vcx, handle)
        .contains(&"No Claude session to resume in this window".to_string()));
    let now = panes(&mut vcx, handle)[0].1.clone();
    assert_eq!(pid(&mut vcx, &now), before);
}

/// A pane the user went on in is not offered at the next start, and still
/// resumes when they ask.
#[gpui::test]
async fn a_pane_in_use_resumes_only_when_asked(cx: &mut TestAppContext) {
    let root = root("used");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    type_here(&mut vcx, &view, "echo mi''ne");
    wait(&mut vcx, "the command ran", |vcx| {
        text(vcx, &view).contains("mine")
    });
    wait_idle(&mut vcx, handle, 1);
    vcx.dispatch_action(ResumeClaude);
    wait(&mut vcx, "the pane runs Claude", |vcx| {
        let view = panes(vcx, handle)[0].1.clone();
        text(vcx, &view).contains("in work")
    });
}

#[gpui::test]
async fn a_pane_in_use_is_not_saved_for_the_next_offer(cx: &mut TestAppContext) {
    let root = root("unsaved");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    type_here(&mut vcx, &view, "true");
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(saved_sessions(&root), [None]);
}

/// Another session ran in the pane since, and ended: the old one is over.
#[gpui::test]
async fn a_later_session_replaces_the_saved_one(cx: &mut TestAppContext) {
    let root = root("later");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    let id = panes(&mut vcx, handle)[0].0;
    vcx.update(|_, cx| ClaudeMonitor::show_session_for_test(cx, id, TWO));
    vcx.run_until_parked();
    vcx.update(|_, cx| ClaudeMonitor::forget_pane(cx, id));
    vcx.run_until_parked();
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(saved_sessions(&root), [None]);
}

/// The find bar follows to the pane's new terminal.
#[gpui::test]
async fn an_open_find_bar_searches_the_resumed_pane(cx: &mut TestAppContext) {
    let root = root("find");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch(cx, &root).await;
    wait_idle(&mut vcx, handle, 1);
    let old = panes(&mut vcx, handle)[0].1.clone();
    vcx.dispatch_action(kimbo::Find);
    vcx.run_until_parked();
    vcx.dispatch_action(ResumeClaude);
    wait(&mut vcx, "the pane is replaced", |vcx| {
        panes(vcx, handle)[0].1 != old
    });
    let new = panes(&mut vcx, handle)[0].1.clone();
    let target = handle
        .update(&mut vcx, |root, _, cx| {
            let bar = root.find_bar().expect("the bar stays open");
            bar.read(cx).target()
        })
        .unwrap();
    assert!(target == Some(new.entity_id()));
}

/// Each session starts in its pane and folder without a click; a pane
/// without one gets a plain shell. No message, nothing is started twice.
#[gpui::test]
async fn automatic_starts_the_sessions_at_launch(cx: &mut TestAppContext) {
    let root = root("auto");
    let work = root.join("work");
    save(&root, split(leaf(&work, Some(ONE)), leaf(&work, None)));
    let (handle, mut vcx) = launch_with(cx, &root, ClaudeResume::Automatic).await;
    assert!(toasts(&mut vcx, handle).is_empty());
    let shown = panes(&mut vcx, handle);
    let first = shown[0].1.clone();
    wait(&mut vcx, "Claude runs", |vcx| {
        text(vcx, &first).contains("in work")
    });
    let squeezed: String = text(&mut vcx, &first).split_whitespace().collect();
    assert!(squeezed.contains(&format!("claudegot2arguments:--resume{ONE}")));
    assert_eq!(squeezed.matches("claudegot").count(), 1);
    assert!(!text(&mut vcx, &shown[1].1).contains("claude got"));

    // Kimbo has not seen it run yet: it is kept for the next launch.
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(saved_sessions(&root), [Some(ONE.to_string()), None]);
}

/// A session that is gone, and the user went on: not tried at every launch.
#[gpui::test]
async fn a_failed_automatic_start_is_over_once_the_pane_is_used(cx: &mut TestAppContext) {
    let root = root("failed");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch_with(cx, &root, ClaudeResume::Automatic).await;
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    type_here(&mut vcx, &view, "true");
    vcx.dispatch_action(Quit);
    vcx.run_until_parked();
    assert_eq!(saved_sessions(&root), [None]);
}

/// Past the limit the sessions wait for a click, in all windows together.
#[gpui::test]
async fn automatic_starts_a_limited_number(cx: &mut TestAppContext) {
    let root = root("limit");
    let work = root.join("work");
    let mut tree = leaf(&work, Some(ONE));
    for _ in 0..9 {
        tree = split(leaf(&work, Some(TWO)), tree);
    }
    save(&root, tree);
    let (handle, mut vcx) = launch_with(cx, &root, ClaudeResume::Automatic).await;
    assert_eq!(
        toasts(&mut vcx, handle),
        ["2 Claude sessions were running here"]
    );
}

/// No message; the palette's command still works.
#[gpui::test]
async fn never_says_nothing_and_leaves_the_command(cx: &mut TestAppContext) {
    let root = root("never");
    save(&root, leaf(&root.join("work"), Some(ONE)));
    let (handle, mut vcx) = launch_with(cx, &root, ClaudeResume::Never).await;
    assert!(toasts(&mut vcx, handle).is_empty());
    wait_idle(&mut vcx, handle, 1);
    let view = panes(&mut vcx, handle)[0].1.clone();
    assert!(!text(&mut vcx, &view).contains("claude got"));
    vcx.dispatch_action(ResumeClaude);
    wait(&mut vcx, "the pane runs Claude", |vcx| {
        let view = panes(vcx, handle)[0].1.clone();
        text(vcx, &view).contains("in work")
    });
}
