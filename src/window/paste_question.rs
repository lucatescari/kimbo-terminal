//! The question before a paste whose lines the program would run.

use gpui::{Context, Entity, Window};

use crate::confirm::{paste_copy, ConfirmEvent, ConfirmSpec};
use crate::settings;
use crate::{KimboWindow, TerminalView};

impl KimboWindow {
    /// Asks before `text` goes to `view`. Cancel sends nothing, and so does
    /// a dialog that cannot open because another is up (the system bell
    /// says so).
    pub(super) fn ask_paste(
        &mut self,
        view: &Entity<TerminalView>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = view.downgrade();
        let spec = ConfirmSpec::close(paste_copy(&text));
        let shown = self.ask_with(
            spec,
            move |event, _, window, cx| {
                let ConfirmEvent::Decided {
                    confirmed,
                    dont_ask_again,
                } = event;
                if dont_ask_again {
                    settings::update(cx, |s| s.prefs.confirm_paste = false);
                }
                if !confirmed {
                    return;
                }
                // The pane may have closed while the question was up.
                let sent = view.update(cx, |view, cx| view.paste(&text, cx));
                if !sent.unwrap_or(false) {
                    window.play_system_bell();
                }
            },
            window,
            cx,
        );
        if !shown {
            window.play_system_bell();
        }
    }
}
