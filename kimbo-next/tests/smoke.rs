use std::any::TypeId;

use gpui::TestAppContext;
use kimbo_next::{open_main_window, KimboWindow};

#[gpui::test]
async fn opens_main_window(cx: &mut TestAppContext) {
    assert!(cx.windows().is_empty(), "no window before the call");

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
