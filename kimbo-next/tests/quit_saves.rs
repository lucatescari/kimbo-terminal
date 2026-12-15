//! Quit (⌘Q) saves the session synchronously, so a change made in the last
//! autosave interval is not lost.

use std::path::PathBuf;

use gpui::{TestAppContext, VisualTestContext};
use kimbo_next::data::DataPaths;
use kimbo_next::startup::Startup;
use kimbo_next::{open_main_window, NewTab, Quit, WindowControls};

struct TempRoot(PathBuf);
impl gpui::Global for TempRoot {}
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// With a `Startup` global, one change (a new tab opens), then Quit before
/// the background write could have run: `session.json` already holds both
/// tabs when the Quit action returns.
#[gpui::test]
async fn quit_saves_the_session_before_quitting(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("kimbo-next-test-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (legacy, own) = (root.join("legacy"), root.join("own"));
    cx.update(|cx| {
        cx.set_global(WindowControls::recording());
        kimbo_next::init(cx);
        cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(root.join("home")));
        cx.set_global(Startup::load(DataPaths::new(legacy.clone(), own.clone())));
        cx.set_global(TempRoot(root.clone()));
    });
    let handle = cx.update(open_main_window).await.expect("window opens");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert!(!own.exists(), "opening writes nothing");

    vcx.update(|window, cx| window.dispatch_action(Box::new(NewTab), cx));
    // The new tab is open (its own autosave write is still queued).
    let tabs = handle
        .update(&mut vcx, |root, _, _| root.tabs().len())
        .expect("window");
    assert_eq!(tabs, 2);

    vcx.update(|window, cx| window.dispatch_action(Box::new(Quit), cx));
    let saved = std::fs::read_to_string(own.join("session.json"))
        .expect("Quit wrote session.json before returning");
    let session: kimbo_config::bridge::BridgeSession =
        serde_json::from_str(&saved).expect("valid session");
    assert_eq!(session.windows["main"].tabs.len(), 2);
    assert!(!legacy.exists(), "today's folder is never created");
}
