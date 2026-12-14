use std::any::TypeId;

use gpui::TestAppContext;
use kimbo_next::{open_main_window, KimboWindow};

/// Deletes the test's temporary `HOME` when dropped.
struct TempHome(std::path::PathBuf);

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[gpui::test]
async fn opens_main_window(cx: &mut TestAppContext) {
    assert!(cx.windows().is_empty(), "no window before the call");
    // Why: the pane's reader thread wakes the view from outside the test
    // scheduler. Cost: gpui's non-determinism check is off for this test.
    cx.executor().allow_parking();
    // The window's pane runs /bin/sh with an empty ENV and a temp HOME,
    // deleted when the test ends.
    let home = std::env::temp_dir().join(format!("kimbo-next-test-smoke-{}", std::process::id()));
    let _home = TempHome(home.clone());
    cx.update(|cx| cx.set_global(kimbo_next::TerminalLaunch::isolated_sh(home)));

    let handle = cx
        .update(open_main_window)
        .await
        .expect("main window opens");

    let windows = cx.windows();
    assert_eq!(windows.len(), 1, "exactly one window is open");
    assert_eq!(windows[0], *handle, "the open window is the one returned");

    // Ask the window itself for its root view rather than trusting the typed
    // handle, so a different root type would fail here.
    let root_type = cx
        .update(|cx| windows[0].update(cx, |root, _window, _cx| root.entity_type()))
        .expect("window is still open");
    assert_eq!(
        root_type,
        TypeId::of::<KimboWindow>(),
        "root view is KimboWindow"
    );
}
