// Ported from Ghostty (MIT), src/terminal/stream_terminal.zig and
// src/terminal/mouse.zig at vt-1.0.2.

//! Events the terminal raises for the app while it processes output.
//!
//! They are what Ghostty's stream handler hands its embedder through
//! effect callbacks (`title_changed`, `pwd_changed`, `clipboard_write`,
//! `clipboard_read`, `semantic_prompt`, `desktop_notification`,
//! `progress_report`, the bell) with the same contents. The app decides
//! policy: whether to let a program write or read the clipboard, whether to
//! show a notification.

use crate::osc::{encode_base64, ProgressReport, StatusReport, Terminator};
use crate::storage::row::RowId;

/// Something the app should react to. Collected while bytes are fed and
/// handed out by [`crate::Terminal::drain_events`], oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The window title was set (OSC 0 and 2), even to the same value.
    /// Invalid UTF-8 is ignored; titles are cut at 1024 bytes.
    Title(String),
    /// The shell reported its working directory (OSC 7, OSC 9;9, OSC 1337
    /// `CurrentDir`), usually a `file://host/path` URL, unchecked and cut
    /// at 4096 bytes.
    Cwd(String),
    /// BEL in the ground state.
    Bell,
    /// The program wrote a clipboard (OSC 52, OSC 1337 `Copy`). `data` is
    /// the decoded text; empty means clear that clipboard.
    Clipboard {
        target: ClipboardTarget,
        data: Vec<u8>,
    },
    /// The program asked to read a clipboard (OSC 52 with `?`). If the app
    /// allows it, it writes [`clipboard_reply`] to the PTY; Ghostty answers
    /// a denied read with empty data.
    ClipboardRequest {
        target: ClipboardTarget,
        terminator: Terminator,
    },
    /// A semantic prompt step (OSC 133).
    Prompt(PromptEvent),
    /// A desktop notification (OSC 9 and OSC 777 `notify`).
    Notification { title: String, body: String },
    /// A progress report (OSC 9;4). A full reset (RIS) reports the
    /// progress removed.
    Progress(ProgressReport),
    /// A program's status (OSC 7501). A full reset (RIS) clears all of
    /// them. The terminal keeps none and answers the query itself.
    ProgramStatus(StatusReport),
    /// The program set the mouse pointer shape (OSC 22). An empty name
    /// resets it to [`MouseShape::Text`]; unknown names are ignored.
    MouseShape(MouseShape),
    /// The palette or a dynamic colour changed (OSC 4, 10, 11, 12, 104 and
    /// friends).
    ColorsChanged,
    /// A synchronized output hold (mode 2026) began (`true`) or ended
    /// (`false`), Ghostty's `render_hold` effect. Setting the mode during a
    /// hold and resetting it with none raise nothing. A resize and a full
    /// reset end a hold with an event.
    ///
    /// Events are queued while [`crate::Terminal::feed`] runs to the end of
    /// its input, so by the time a renderer drains `RenderHold(true)` the
    /// grid may already hold bytes that came after the sequence (a half
    /// drawn frame). The renderer must therefore not capture the grid then:
    /// it keeps showing the last frame it actually drew, and starts its
    /// timer of [`crate::terminal::SYNC_OUTPUT_TIMEOUT`].
    ///
    /// The events do not always pair up. A hold also ends without an event
    /// on DECCOLM (as in Ghostty) and on
    /// [`crate::Terminal::end_synchronized_output`]. After each feed the
    /// renderer must read [`crate::Terminal::synchronized`] and treat it,
    /// not the events, as the truth.
    RenderHold(bool),
    /// An iTerm2 inline image (OSC 1337 `File`, or `MultipartFile` with its
    /// `FilePart`s once `FileEnd` arrives). The app decodes and draws it.
    InlineImage(InlineImage),
    /// Rows under inline images were cleared in full (ED, EL over the
    /// whole row, RIS, clear buffer): the images with these tokens
    /// ([`InlineImage::token`]) are gone with them. Rows keep their ids
    /// when cleared in place, so the app cannot tell from the ids alone.
    ImagesCleared(Vec<u64>),
}

/// An OSC 1337 inline image as the program sent it. Nothing is decoded or
/// checked here: the app parses `args` and decodes `data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineImage {
    /// The arguments: the text between `File=` (or `MultipartFile=`) and
    /// the `:`, e.g. `name=YS5wbmc=;inline=1;width=4;height=2`.
    pub args: String,
    /// The base64 text as sent; a multipart image's parts joined. Empty
    /// when `too_large`.
    pub data: Vec<u8>,
    /// The payload passed [`crate::osc::MAX_IMAGE_OSC`] (for a multipart
    /// image: the sum of its parts, or more than
    /// [`crate::terminal::MAX_IMAGE_PARTS`] parts) and was dropped; the app
    /// prints its fallback line.
    pub too_large: bool,
    /// The cursor's row when the sequence ended: the image's top row.
    pub anchor: RowId,
    /// The cursor's column then: the image's left column.
    pub col: u16,
    /// This image's number, counting up from 1 per terminal: the id
    /// [`crate::Terminal::advance_for_image`] answers a hold with. Unlike
    /// the anchor, two images never share it (several can sit on one row).
    pub token: u64,
}

/// Which clipboard an OSC 52 names: `s` the selection, `p` the primary,
/// anything else the standard clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardTarget {
    Standard,
    Selection,
    Primary,
}

impl ClipboardTarget {
    pub(crate) fn from_kind(kind: u8) -> Self {
        match kind {
            b's' => ClipboardTarget::Selection,
            b'p' => ClipboardTarget::Primary,
            _ => ClipboardTarget::Standard,
        }
    }

    fn letter(self) -> u8 {
        match self {
            ClipboardTarget::Standard => b'c',
            ClipboardTarget::Selection => b's',
            ClipboardTarget::Primary => b'p',
        }
    }
}

/// The reply to an OSC 52 read, as Ghostty writes it:
/// `ESC ] 52 ; <c|s|p> ; <base64> <terminator>`.
pub fn clipboard_reply(target: ClipboardTarget, data: &[u8], terminator: Terminator) -> Vec<u8> {
    let mut out = b"\x1b]52;".to_vec();
    out.push(target.letter());
    out.push(b';');
    out.extend_from_slice(&encode_base64(data));
    out.extend_from_slice(terminator.as_bytes());
    out
}

/// One OSC 133 step, as Ghostty's handler reports it. `L` (fresh line)
/// reports nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptEvent {
    /// `A`, `N` or `P`: a prompt starts.
    PromptStart(PromptStart),
    /// `B` or `I`: the prompt ended and the user's input starts.
    InputStart,
    /// `C`: the command runs. `command` is the decoded `cmdline=` or
    /// `cmdline_url=` option, empty if there is none or it does not decode.
    OutputStart { command: String },
    /// `D`: the command finished.
    CommandEnd { exit_code: Option<i32>, err: String },
}

/// The kind of prompt that starts (the `k=` option).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptStart {
    Primary,
    Right,
    Continuation,
    Secondary,
}

/// Mouse pointer shapes (Ghostty's `MouseShape`): the W3C cursor names.
/// OSC 22 also takes the xterm and foot names for some of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseShape {
    Default,
    ContextMenu,
    Help,
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    /// The terminal's default.
    #[default]
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    AllScroll,
    ColResize,
    RowResize,
    NResize,
    EResize,
    SResize,
    WResize,
    NeResize,
    NwResize,
    SeResize,
    SwResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ZoomIn,
    ZoomOut,
}

impl MouseShape {
    /// The shape an OSC 22 name stands for (Ghostty's `string_map`).
    pub fn from_name(name: &[u8]) -> Option<Self> {
        use MouseShape::*;
        Some(match name {
            b"default" | b"left_ptr" => Default,
            b"context-menu" => ContextMenu,
            b"help" | b"question_arrow" => Help,
            b"pointer" | b"hand" => Pointer,
            b"progress" | b"left_ptr_watch" => Progress,
            b"wait" | b"watch" => Wait,
            b"cell" => Cell,
            b"crosshair" | b"cross" => Crosshair,
            b"text" | b"xterm" => Text,
            b"vertical-text" => VerticalText,
            b"alias" | b"dnd-link" => Alias,
            b"copy" | b"dnd-copy" => Copy,
            b"move" | b"dnd-move" => Move,
            b"no-drop" | b"dnd-no-drop" => NoDrop,
            b"not-allowed" | b"crossed_circle" => NotAllowed,
            b"grab" | b"hand1" => Grab,
            b"grabbing" => Grabbing,
            b"all-scroll" | b"fleur" => AllScroll,
            b"col-resize" => ColResize,
            b"row-resize" => RowResize,
            b"n-resize" | b"top_side" => NResize,
            b"e-resize" | b"right_side" => EResize,
            b"s-resize" | b"bottom_side" => SResize,
            b"w-resize" | b"left_side" => WResize,
            b"ne-resize" | b"top_right_corner" => NeResize,
            b"nw-resize" | b"top_left_corner" => NwResize,
            b"se-resize" | b"bottom_right_corner" => SeResize,
            b"sw-resize" | b"bottom_left_corner" => SwResize,
            b"ew-resize" => EwResize,
            b"ns-resize" => NsResize,
            b"nesw-resize" => NeswResize,
            b"nwse-resize" => NwseResize,
            b"zoom-in" => ZoomIn,
            b"zoom-out" => ZoomOut,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghostty: mouse.zig "cursor shape from string".
    #[test]
    fn cursor_shape_from_string() {
        assert_eq!(MouseShape::from_name(b"default"), Some(MouseShape::Default));
        assert_eq!(MouseShape::from_name(b"hand"), Some(MouseShape::Pointer));
        assert_eq!(MouseShape::from_name(b"nope"), None);
    }
}
