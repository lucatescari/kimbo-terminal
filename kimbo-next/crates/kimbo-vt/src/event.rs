//! Events the terminal raises for the app while it processes output.

use crate::storage::row::PromptKind;

/// Something the app should react to. Collected while bytes are fed and
/// handed out by [`crate::Terminal::drain_events`], oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The window title changed (OSC 0 and 2).
    Title(String),
    /// The shell reported its working directory (OSC 7).
    Cwd(String),
    /// BEL in the ground state.
    Bell,
    /// The program wrote to a clipboard (OSC 52). `target` is the selection
    /// letter (`c`, `p`, `s`, ...), `data` the decoded bytes.
    Clipboard { target: u8, data: Vec<u8> },
    /// The program asked to read a clipboard (OSC 52 with `?`). The app
    /// answers through the PTY if it allows the read.
    ClipboardRequest { target: u8 },
    /// A semantic prompt mark (OSC 133).
    Prompt(PromptKind),
    /// The palette or a dynamic colour changed (OSC 4, 10, 11, 12, 104 and
    /// friends).
    ColorsChanged,
}
