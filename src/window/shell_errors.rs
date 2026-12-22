//! Telling the user that a shell did not start.

use gpui::{Context, Window};
use kimbo_terminal::SpawnError;

use crate::notice::Toast;
use crate::KimboWindow;

const TITLE: &str = "Kimbo could not start a shell";

impl KimboWindow {
    /// Logs `error`, met while Kimbo tried to do `what`, and says so in a
    /// toast. Many failures at once show one toast.
    pub(super) fn shell_did_not_start(
        &mut self,
        what: &str,
        error: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::error!("could not {what}: {error:#}");
        window.play_system_bell();
        if self.toasts().iter().any(|toast| toast.message == TITLE) {
            return;
        }
        self.show_toast(Toast::error(TITLE).detail(advice(error)), cx);
    }
}

fn advice(error: &anyhow::Error) -> String {
    match error.downcast_ref::<SpawnError>() {
        Some(SpawnError::ShellNotFound(shell)) => {
            format!("Kimbo found no \"{shell}\". Check the shell in Settings.")
        }
        _ => "Your Mac may have too many terminals open. Close some tabs and try again.".into(),
    }
}
