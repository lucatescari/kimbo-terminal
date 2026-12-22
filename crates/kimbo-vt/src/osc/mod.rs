// Ported from Ghostty (MIT), src/terminal/osc.zig and src/terminal/kitty/color.zig
// at vt-1.0.2.

//! OSC (`ESC ]`) parsing: the command number, the payload limits and the
//! commands.
//!
//! [`Parser`] receives the bytes between the introducer and the terminator
//! and, at the end, turns them into a [`Command`]. It follows Ghostty's
//! `osc.Parser`:
//!
//! * The command number is read digit by digit. Only numbers Ghostty knows
//!   are followed; any other byte, or a number it does not know, makes the
//!   sequence invalid at once and the rest of it is dropped without being
//!   stored. Ghostty can optionally report unknown OSCs (its
//!   `unknown_max_bytes`, zero by default); kimbo-vt keeps the default and
//!   never reports them.
//! * After the `;`, the payload is captured with a limit that depends on the
//!   command: [`MAX_BUF`] (2048 bytes) for most, [`MAX_ALLOCATING_BUF`]
//!   (8 MiB) for OSC 52 (clipboard) and the other commands whose payloads
//!   can be large (66, 72, 99, 5522, 7501). A payload that outgrows its
//!   limit makes the whole sequence invalid; nothing is dispatched. Most
//!   commands also need one byte of the limit for Ghostty's string
//!   terminator, so their payload must stay one byte under it.
//! * Kimbo's own addition: an OSC 1337 whose key is `File`,
//!   `MultipartFile` or `FilePart` (iTerm2 inline images) may carry up to
//!   [`MAX_IMAGE_OSC`] bytes. The capture starts fixed-size like every
//!   OSC 1337 and only grows once it outgrows [`MAX_BUF`] with one of those
//!   keys, so other output pays nothing. An image past the limit is not
//!   kept: the bytes after it are dropped as they arrive, and the end
//!   reports [`Command::InlineImage`] with `too_large` set and no data.
//! * A sequence ended by CAN (0x18) or SUB (0x1A) is cancelled and never
//!   dispatched.
//!
//! The capture grows as bytes arrive and is freed when it held more than a
//! fixed-size OSC needs, so an 8 MiB clipboard write does not keep 8 MiB
//! allocated afterwards.
//!
//! Commands borrow their strings from the parser and are only valid until
//! the next call to it. Strings are raw bytes, as the program sent them.

mod base64;
mod parse;
mod status;

pub use base64::{decode_base64, encode_base64};
pub use status::{BlockedOn, ProgramState, ProgramStatus, StatusReport, QUERY_REPLY};

/// The most payload bytes a fixed-size OSC keeps (Ghostty's `MAX_BUF`).
pub const MAX_BUF: usize = 2048;

/// The most payload bytes an OSC that may carry large data keeps (Ghostty's
/// `MAX_ALLOCATING_BUF`): OSC 52 and the kitty protocols.
pub const MAX_ALLOCATING_BUF: usize = 8 * 1024 * 1024;

/// The most payload bytes an OSC 1337 inline image (`File`,
/// `MultipartFile`, `FilePart`) keeps: 14 MiB of base64, about 10 MiB of
/// image. The same limit applies to the sum of a multipart image's parts.
pub const MAX_IMAGE_OSC: usize = 14 * 1024 * 1024;

/// Which OSC 1337 inline image key a sequence used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImagePart {
    /// `File=args:data`, a whole image.
    File,
    /// `MultipartFile=args`, the start of an image sent in parts.
    MultipartFile,
    /// `FilePart=data`, one part.
    FilePart,
    /// `FileEnd`, the end of the parts.
    FileEnd,
}

/// How the program ended an OSC. Replies end the same way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Terminator {
    /// `ESC \`, the standard string terminator.
    #[default]
    St,
    /// BEL (0x07).
    Bel,
}

impl Terminator {
    /// The terminator for the byte that ended a sequence: BEL is BEL,
    /// anything else (or nothing) is ST.
    pub fn from_byte(byte: Option<u8>) -> Self {
        match byte {
            Some(0x07) => Terminator::Bel,
            _ => Terminator::St,
        }
    }

    pub fn as_bytes(self) -> &'static [u8] {
        match self {
            Terminator::St => b"\x1b\\",
            Terminator::Bel => b"\x07",
        }
    }
}

/// A colour the kitty colour protocol (OSC 21) names (Ghostty's
/// `kitty.color.Kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyColorKey {
    Palette(u8),
    Special(KittySpecial),
}

/// The named colours of OSC 21 (Ghostty's `kitty.color.Special`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittySpecial {
    Foreground,
    Background,
    SelectionForeground,
    SelectionBackground,
    Cursor,
    CursorText,
    VisualBell,
    SecondTransparentBackground,
}

impl KittySpecial {
    const ALL: [KittySpecial; 8] = [
        KittySpecial::Foreground,
        KittySpecial::Background,
        KittySpecial::SelectionForeground,
        KittySpecial::SelectionBackground,
        KittySpecial::Cursor,
        KittySpecial::CursorText,
        KittySpecial::VisualBell,
        KittySpecial::SecondTransparentBackground,
    ];

    /// The key's name in the protocol.
    pub fn name(self) -> &'static str {
        match self {
            KittySpecial::Foreground => "foreground",
            KittySpecial::Background => "background",
            KittySpecial::SelectionForeground => "selection_foreground",
            KittySpecial::SelectionBackground => "selection_background",
            KittySpecial::Cursor => "cursor",
            KittySpecial::CursorText => "cursor_text",
            KittySpecial::VisualBell => "visual_bell",
            KittySpecial::SecondTransparentBackground => "second_transparent_background",
        }
    }
}

impl KittyColorKey {
    /// Ghostty's `Kind.max`: 255 palette indexes plus the named colours.
    pub const MAX: usize = 255 + KittySpecial::ALL.len();

    /// A key: a named colour or a decimal palette index.
    pub fn parse(key: &[u8]) -> Option<KittyColorKey> {
        if let Some(s) = KittySpecial::ALL
            .iter()
            .find(|s| s.name().as_bytes() == key)
        {
            return Some(KittyColorKey::Special(*s));
        }
        parse_int::<u8>(key).map(KittyColorKey::Palette)
    }

    /// Whether a query for this key is answered when the colour is unset
    /// (Ghostty's `hasTerminalQueryColor`).
    pub fn has_terminal_query_color(self) -> bool {
        match self {
            KittyColorKey::Palette(_) => true,
            KittyColorKey::Special(s) => matches!(
                s,
                KittySpecial::Foreground | KittySpecial::Background | KittySpecial::Cursor
            ),
        }
    }
}

impl std::fmt::Display for KittyColorKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KittyColorKey::Palette(i) => write!(f, "{i}"),
            KittyColorKey::Special(s) => f.write_str(s.name()),
        }
    }
}

/// One request of an OSC 21.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyColorRequest {
    /// `key=?`.
    Query(KittyColorKey),
    /// `key=spec`.
    Set(KittyColorKey, crate::terminal::Rgb),
    /// `key=` or `key`.
    Reset(KittyColorKey),
}

/// A parsed OSC. Strings borrow from the [`Parser`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// OSC 0 and 2.
    ChangeWindowTitle(&'a [u8]),
    /// OSC 1. Parsed and ignored, as in Ghostty.
    ChangeWindowIcon(&'a [u8]),
    /// OSC 133 (and OSC 9;12).
    SemanticPrompt(SemanticPrompt<'a>),
    /// OSC 52 (and OSC 1337 `Copy`): `data` is the base64 text, or `?` for
    /// a read.
    ClipboardContents {
        kind: u8,
        data: &'a [u8],
        terminator: Terminator,
    },
    /// OSC 7 (and OSC 9;9, OSC 1337 `CurrentDir`): the value is not checked.
    ReportPwd(&'a [u8]),
    /// OSC 22.
    MouseShape(&'a [u8]),
    /// OSC 21, the kitty colour protocol: requests in order.
    KittyColorProtocol {
        requests: Vec<KittyColorRequest>,
        terminator: Terminator,
    },
    /// OSC 4, 5, 10 to 19, 104, 105, 110 to 119: the whole payload,
    /// command number included, for the colour parser.
    ColorOperation {
        payload: &'a [u8],
        terminator: Terminator,
    },
    /// OSC 9 (iTerm2) and OSC 777 `notify`.
    ShowDesktopNotification { title: &'a [u8], body: &'a [u8] },
    /// OSC 8 with a URI.
    HyperlinkStart { id: Option<&'a [u8]>, uri: &'a [u8] },
    /// OSC 8 with an empty URI.
    HyperlinkEnd,
    /// OSC 9;1.
    ConEmuSleep { duration_ms: u16 },
    /// OSC 9;2.
    ConEmuShowMessageBox(&'a [u8]),
    /// OSC 9;3: `None` resets the tab title.
    ConEmuChangeTabTitle(Option<&'a [u8]>),
    /// OSC 9;4.
    ConEmuProgressReport(ProgressReport),
    /// OSC 9;5.
    ConEmuWaitInput,
    /// OSC 9;6.
    ConEmuGuiMacro(&'a [u8]),
    /// OSC 9;7.
    ConEmuRunProcess(&'a [u8]),
    /// OSC 9;8.
    ConEmuOutputEnvironmentVariable(&'a [u8]),
    /// OSC 9;10: `None` leaves a setting unchanged.
    ConEmuXtermEmulation {
        keyboard: Option<bool>,
        output: Option<bool>,
    },
    /// OSC 9;11.
    ConEmuComment(&'a [u8]),
    /// OSC 7501: a program's status.
    ProgramStatus(StatusReport),
    /// OSC 7501 with `?`: whether the terminal takes reports.
    ProgramStatusQuery(Terminator),
    /// OSC 1337 inline image keys. `args` is the text between the key's
    /// `=` and the `:` (empty for `FilePart` and `FileEnd`), `data` the
    /// base64 text after it as sent (empty for `MultipartFile` and
    /// `FileEnd`). `too_large`: the payload passed [`MAX_IMAGE_OSC`] and
    /// was dropped; `data` is empty.
    InlineImage {
        part: ImagePart,
        args: &'a [u8],
        data: &'a [u8],
        too_large: bool,
    },
}

/// OSC 9;4 progress report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProgressReport {
    pub state: ProgressState,
    /// 0 to 100, when given.
    pub progress: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgressState {
    Remove,
    Set,
    Error,
    Indeterminate,
    Pause,
}

/// One OSC 133 command (see Ghostty's `semantic_prompt.zig`). Options are
/// read on demand from the raw option text, as the specification says to
/// ignore unknown or malformed options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticPrompt<'a> {
    pub action: SemanticAction,
    /// The text after the action letter and its `;`, e.g. `aid=14;cl=line`
    /// for `133;A;aid=14;cl=line`.
    pub options: &'a [u8],
}

/// What an OSC 133 command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticAction {
    /// `L`
    FreshLine,
    /// `A`
    FreshLineNewPrompt,
    /// `N`
    NewCommand,
    /// `P`
    PromptStart,
    /// `B`
    EndPromptStartInput,
    /// `I`
    EndPromptStartInputTerminateEol,
    /// `C`
    EndInputStartOutput,
    /// `D`
    EndCommand,
}

/// The `k=` option: which kind of prompt starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptOption {
    /// `k=i`, the default.
    Initial,
    /// `k=r`
    Right,
    /// `k=c`
    Continuation,
    /// `k=s`
    Secondary,
}

/// The `cl=` option: which cursor movements a click at the prompt may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Click {
    /// `cl=line`
    Line,
    /// `cl=m`
    Multiple,
    /// `cl=v`
    ConservativeVertical,
    /// `cl=w`
    SmartVertical,
}

/// The `click_events=` option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClickEvents {
    /// `click_events=1`
    Absolute,
    /// `click_events=2`
    Relative,
}

/// The `redraw=` option: whether the shell redraws its prompt after a
/// resize (a kitty extension; `last` is Ghostty's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Redraw {
    /// The shell redraws the whole prompt. The default.
    #[default]
    True,
    /// The shell does not redraw.
    False,
    /// The shell redraws only the last line of the prompt (bash).
    Last,
}

impl<'a> SemanticPrompt<'a> {
    pub fn new(action: SemanticAction) -> Self {
        SemanticPrompt {
            action,
            options: b"",
        }
    }

    /// The value of option `key`, as Ghostty's `Option.read` finds it: the
    /// first `key=value` among the `;`-separated options. Options without
    /// `=` or with another key are skipped.
    fn raw_option(&self, key: &[u8]) -> Option<&'a [u8]> {
        let mut rest = self.options;
        while !rest.is_empty() {
            let len = rest.iter().position(|&b| b == b';').unwrap_or(rest.len());
            let full = &rest[..len];
            if let Some(eq) = full.iter().position(|&b| b == b'=') {
                if &full[..eq] == key {
                    return Some(&full[eq + 1..]);
                }
            }
            if len < rest.len() {
                rest = &rest[len + 1..];
            } else {
                break;
            }
        }
        None
    }

    /// `aid=`
    pub fn aid(&self) -> Option<&'a [u8]> {
        self.raw_option(b"aid")
    }

    /// `err=`
    pub fn err(&self) -> Option<&'a [u8]> {
        self.raw_option(b"err")
    }

    /// `cl=`
    pub fn click(&self) -> Option<Click> {
        match self.raw_option(b"cl")? {
            b"line" => Some(Click::Line),
            b"m" => Some(Click::Multiple),
            b"v" => Some(Click::ConservativeVertical),
            b"w" => Some(Click::SmartVertical),
            _ => None,
        }
    }

    /// `k=`
    pub fn prompt_kind(&self) -> Option<PromptOption> {
        match self.raw_option(b"k")? {
            b"i" => Some(PromptOption::Initial),
            b"r" => Some(PromptOption::Right),
            b"c" => Some(PromptOption::Continuation),
            b"s" => Some(PromptOption::Secondary),
            _ => None,
        }
    }

    /// `redraw=`
    pub fn redraw(&self) -> Option<Redraw> {
        match self.raw_option(b"redraw")? {
            b"0" => Some(Redraw::False),
            b"1" => Some(Redraw::True),
            b"last" => Some(Redraw::Last),
            _ => None,
        }
    }

    /// `special_key=`
    pub fn special_key(&self) -> Option<bool> {
        match self.raw_option(b"special_key")? {
            b"0" => Some(false),
            b"1" => Some(true),
            _ => None,
        }
    }

    /// `click_events=`
    pub fn click_events(&self) -> Option<ClickEvents> {
        match self.raw_option(b"click_events")? {
            b"1" => Some(ClickEvents::Absolute),
            b"2" => Some(ClickEvents::Relative),
            _ => None,
        }
    }

    /// `cmdline=`
    pub fn cmdline(&self) -> Option<&'a [u8]> {
        self.raw_option(b"cmdline")
    }

    /// `cmdline_url=`
    pub fn cmdline_url(&self) -> Option<&'a [u8]> {
        self.raw_option(b"cmdline_url")
    }

    /// The exit code of `D`: the first option, a decimal integer.
    pub fn exit_code(&self) -> Option<i32> {
        let first = self.options.split(|&b| b == b';').next()?;
        parse_int::<i32>(first)
    }

    /// The command line of `C`, decoded: `cmdline=` is in bash's `printf
    /// %q` form, `cmdline_url=` percent-encoded. `Ok(None)` when neither
    /// is given, [`DecodeError`] when the value does not decode.
    pub fn command_line(&self) -> Result<Option<Vec<u8>>, DecodeError> {
        if let Some(v) = self.cmdline() {
            return printf_q_decode(v).map(Some);
        }
        if let Some(v) = self.cmdline_url() {
            return url_percent_decode(v).map(Some);
        }
        Ok(None)
    }
}

/// Ghostty's `lib.parseInt` in base 10: digits only, with an optional `+`
/// or `-` for signed types; no digit separators, no spaces.
pub(crate) fn parse_int<T: TryFrom<i128>>(value: &[u8]) -> Option<T> {
    let (neg, digits) = match value {
        [b'-', rest @ ..] if T::try_from(-1).is_ok() => (true, rest),
        [b'+', rest @ ..] if T::try_from(-1).is_ok() => (false, rest),
        _ => (false, value),
    };
    if digits.is_empty() {
        return None;
    }
    let mut n: i128 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(i128::from(b - b'0'))?;
    }
    T::try_from(if neg { -n } else { n }).ok()
}

/// A `cmdline=` or `cmdline_url=` value that does not decode (Ghostty's
/// `error.InvalidCommandLine`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError;

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid OSC 133 command line")
    }
}

impl std::error::Error for DecodeError {}

/// Decodes bash's `printf %q` quoting (Ghostty's `printfQDecode`).
pub fn printf_q_decode(buf: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let data = if buf.starts_with(b"$'") {
        if buf.len() < 3 || !buf.ends_with(b"'") {
            return Err(DecodeError);
        }
        &buf[2..buf.len() - 1]
    } else if buf.starts_with(b"'") {
        if buf.len() < 2 || !buf.ends_with(b"'") {
            return Err(DecodeError);
        }
        &buf[1..buf.len() - 1]
    } else {
        buf
    };
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] != b'\\' {
            out.push(data[i]);
            i += 1;
            continue;
        }
        let next = *data.get(i + 1).ok_or(DecodeError)?;
        out.push(match next {
            b' ' | b'\\' | b'"' | b'\'' | b'$' => next,
            b'e' => 0x1B,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0B,
            _ => return Err(DecodeError),
        });
        i += 2;
    }
    Ok(out)
}

/// Decodes `%XX` escapes (Ghostty's `urlPercentDecode`).
pub fn url_percent_decode(buf: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(buf.len());
    let mut i = 0;
    while i < buf.len() {
        if buf[i] != b'%' {
            out.push(buf[i]);
            i += 1;
            continue;
        }
        if i + 2 >= buf.len() {
            return Err(DecodeError);
        }
        let (Some(hi), Some(lo)) = (hex(buf[i + 1]), hex(buf[i + 2])) else {
            return Err(DecodeError);
        };
        out.push(hi << 4 | lo);
        i += 3;
    }
    Ok(out)
}

/// How the payload after the `;` is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureKind {
    Fixed,
    Allocating,
}

/// Parser state (Ghostty's `Parser.State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Reading the command number; `prefix` holds the digits so far.
    Number,
    /// Capturing the payload after the `;`.
    Capture(CaptureKind),
    /// Dropping the rest of the sequence.
    Invalid,
    /// An inline image passed [`MAX_IMAGE_OSC`]: the buffer holds the key
    /// and its arguments only, the rest of the sequence is dropped and its
    /// end reports the image as too large.
    ImageTooLarge,
}

/// Command numbers, and the prefixes that lead to them, that Ghostty's
/// parser follows. Each one's `;` behaviour: `Some(kind)` starts a capture,
/// `None` makes the sequence invalid.
const NUMBERS: &[(&[u8], Option<CaptureKind>)] = {
    use CaptureKind::{Allocating as A, Fixed as F};
    &[
        (b"0", Some(F)),
        (b"1", Some(F)),
        (b"2", Some(F)),
        (b"3", None),
        (b"4", Some(F)),
        (b"5", Some(F)),
        (b"6", None),
        (b"7", Some(F)),
        (b"8", Some(F)),
        (b"9", Some(F)),
        (b"30", None),
        (b"300", None),
        (b"3008", Some(F)),
        (b"10", Some(F)),
        (b"11", Some(F)),
        (b"12", Some(F)),
        (b"13", Some(F)),
        (b"14", Some(F)),
        (b"15", Some(F)),
        (b"16", Some(F)),
        (b"17", Some(F)),
        (b"18", Some(F)),
        (b"19", Some(F)),
        (b"21", Some(F)),
        (b"22", Some(F)),
        (b"52", Some(A)),
        (b"55", None),
        (b"66", Some(A)),
        (b"72", Some(A)),
        (b"75", None),
        (b"750", None),
        (b"7501", Some(A)),
        (b"77", None),
        (b"99", Some(A)),
        (b"104", Some(F)),
        (b"105", Some(F)),
        (b"110", Some(F)),
        (b"111", Some(F)),
        (b"112", Some(F)),
        (b"113", Some(F)),
        (b"114", Some(F)),
        (b"115", Some(F)),
        (b"116", Some(F)),
        (b"117", Some(F)),
        (b"118", Some(F)),
        (b"119", Some(F)),
        (b"133", Some(F)),
        (b"552", None),
        (b"777", Some(F)),
        (b"1337", Some(F)),
        (b"5522", Some(A)),
    ]
};

/// The inline image key an OSC 1337 payload starts with, and the length
/// of that key with its `=` (iTerm2's keys are case-sensitive).
pub(crate) fn image_key(payload: &[u8]) -> Option<(ImagePart, usize)> {
    const KEYS: [(&[u8], ImagePart); 3] = [
        (b"File=", ImagePart::File),
        (b"MultipartFile=", ImagePart::MultipartFile),
        (b"FilePart=", ImagePart::FilePart),
    ];
    KEYS.iter()
        .find(|(key, _)| payload.starts_with(key))
        .map(|&(key, part)| (part, key.len()))
}

fn lookup(prefix: &[u8]) -> Option<Option<CaptureKind>> {
    NUMBERS
        .iter()
        .find(|(n, _)| *n == prefix)
        .map(|&(_, kind)| kind)
}

/// Capacity kept between sequences: what a fixed-size OSC can use. A
/// larger capture is freed when the sequence ends.
const KEEP_CAPACITY: usize = MAX_BUF + 8;

/// The OSC parser (Ghostty's `osc.Parser`). Feed it the bytes between `ESC
/// ]` and the terminator with [`Parser::next`] or [`Parser::next_slice`],
/// then call [`Parser::end`]; call [`Parser::reset`] before the next
/// sequence.
#[derive(Debug, Default)]
pub struct Parser {
    state: Option<State>,
    /// The command number's digits (at most four).
    prefix: [u8; 4],
    prefix_len: u8,
    /// The command number, `;` and the captured payload.
    buf: Vec<u8>,
    /// The most payload bytes the capture keeps (not counting the number
    /// and its `;`).
    max: usize,
    /// The limit for allocating captures; `None` is [`MAX_ALLOCATING_BUF`].
    max_allocating: Option<usize>,
}

impl Parser {
    pub fn new() -> Self {
        Parser::default()
    }

    /// A parser whose allocating captures (OSC 52 and the kitty protocols)
    /// stop at `limit` bytes instead of [`MAX_ALLOCATING_BUF`] (Ghostty's
    /// `max_allocating_bytes`).
    pub fn with_max_allocating_bytes(limit: usize) -> Self {
        Parser {
            max_allocating: Some(limit),
            ..Parser::default()
        }
    }

    /// Whether the sequence so far is invalid: everything until its end is
    /// dropped and nothing is dispatched.
    pub fn is_invalid(&self) -> bool {
        self.state == Some(State::Invalid)
    }

    /// The payload captured so far (after the number's `;`).
    pub fn captured(&self) -> &[u8] {
        if self.buf.is_empty() {
            return &[];
        }
        &self.buf[usize::from(self.prefix_len) + 1..]
    }

    /// Bytes allocated for the payload.
    pub fn capture_capacity(&self) -> usize {
        self.buf
            .capacity()
            .saturating_sub(usize::from(self.prefix_len) + 1)
    }

    /// Ready for a new sequence. Frees a capture larger than a fixed-size
    /// OSC needs.
    pub fn reset(&mut self) {
        self.state = None;
        self.prefix_len = 0;
        if self.buf.capacity() > KEEP_CAPACITY {
            self.buf = Vec::new();
        } else {
            self.buf.clear();
        }
        self.max = 0;
    }

    /// Bytes allocated by the parser.
    pub fn memory_bytes(&self) -> usize {
        self.buf.capacity()
    }

    fn state(&self) -> State {
        self.state.unwrap_or(State::Number)
    }

    fn prefix(&self) -> &[u8] {
        &self.prefix[..usize::from(self.prefix_len)]
    }

    /// The payload after the number's `;`.
    fn trailing(&self) -> &[u8] {
        match self.state() {
            State::Capture(_) => self.captured(),
            _ => &[],
        }
    }

    /// Whether the capture has room left for Ghostty's string terminator:
    /// commands that add one need their payload to stay a byte under the
    /// limit.
    fn nul_fits(&self) -> bool {
        self.trailing().len() < self.max
    }

    /// Consume one byte.
    pub fn next(&mut self, c: u8) {
        self.next_slice(std::slice::from_ref(&c));
    }

    /// Consume a run of bytes; the same as calling [`Parser::next`] for
    /// each.
    pub fn next_slice(&mut self, input: &[u8]) {
        let mut rest = input;
        while let Some((&c, tail)) = rest.split_first() {
            match self.state() {
                State::Invalid | State::ImageTooLarge => return,
                State::Capture(_) => {
                    self.capture(rest);
                    return;
                }
                State::Number => {
                    self.number_byte(c);
                    rest = tail;
                }
            }
        }
    }

    fn number_byte(&mut self, c: u8) {
        self.state = Some(State::Number);
        if c == b';' {
            match lookup(self.prefix()) {
                Some(Some(kind)) => {
                    self.buf.clear();
                    self.buf.reserve_exact(usize::from(self.prefix_len) + 1);
                    self.buf
                        .extend_from_slice(&self.prefix[..usize::from(self.prefix_len)]);
                    self.buf.push(b';');
                    self.max = match kind {
                        CaptureKind::Fixed => MAX_BUF,
                        CaptureKind::Allocating => {
                            self.max_allocating.unwrap_or(MAX_ALLOCATING_BUF)
                        }
                    };
                    self.state = Some(State::Capture(kind));
                }
                _ => self.state = Some(State::Invalid),
            }
            return;
        }
        let len = usize::from(self.prefix_len);
        if !c.is_ascii_digit() || len == self.prefix.len() {
            self.state = Some(State::Invalid);
            return;
        }
        self.prefix[len] = c;
        self.prefix_len += 1;
        if lookup(self.prefix()).is_none() {
            self.state = Some(State::Invalid);
        }
    }

    /// Append payload bytes; going past the limit keeps what fits and
    /// invalidates the sequence. An OSC 1337 inline image gets the larger
    /// [`MAX_IMAGE_OSC`] instead, and past that keeps only its arguments.
    fn capture(&mut self, bytes: &[u8]) {
        let have = self.trailing().len();
        let room = self.max - have;
        if bytes.len() <= room {
            self.append(bytes);
            return;
        }
        self.append(&bytes[..room]);
        let rest = &bytes[room..];
        if self.max == MAX_BUF && self.prefix() == b"1337" && image_key(self.captured()).is_some() {
            self.max = MAX_IMAGE_OSC;
            self.state = Some(State::Capture(CaptureKind::Allocating));
            self.capture(rest);
        } else if self.max == MAX_IMAGE_OSC && self.prefix() == b"1337" {
            self.image_too_large();
        } else {
            self.state = Some(State::Invalid);
        }
    }

    /// Keep only the image's key and arguments (cut at [`MAX_BUF`]), free
    /// the rest and drop what follows.
    #[cold]
    fn image_too_large(&mut self) {
        let head = usize::from(self.prefix_len) + 1;
        let captured = &self.buf[head..];
        let args_end = captured
            .iter()
            .position(|&b| b == b':')
            .unwrap_or(captured.len())
            .min(MAX_BUF);
        self.buf.truncate(head + args_end);
        self.buf.shrink_to_fit();
        self.state = Some(State::ImageTooLarge);
    }

    fn append(&mut self, bytes: &[u8]) {
        // Grow at most to the limit, never past it.
        let needed = self.buf.len() + bytes.len();
        if needed > self.buf.capacity() {
            let cap = (self.buf.capacity() * 2)
                .max(needed)
                .min(usize::from(self.prefix_len) + 1 + self.max);
            self.buf.reserve_exact(cap - self.buf.len());
        }
        self.buf.extend_from_slice(bytes);
    }

    /// End the sequence. `terminator` is the byte that ended it: BEL, the
    /// final byte of ST, or CAN/SUB, which cancel it (`None` reads as ST).
    /// Returns the command, or `None` if the sequence was cancelled, invalid
    /// or not one this parser turns into a command.
    pub fn end(&mut self, terminator: Option<u8>) -> Option<Command<'_>> {
        if matches!(terminator, Some(0x18 | 0x1A)) {
            return None;
        }
        let term = Terminator::from_byte(terminator);
        match self.state() {
            State::Invalid => None,
            State::ImageTooLarge => parse::inline_image(self.captured(), true),
            State::Number if self.prefix_len == 0 => None,
            State::Number | State::Capture(_) => parse::command(self, term),
        }
    }
}
