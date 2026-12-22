// Ported from Ghostty (MIT), src/terminal/stream.zig, stream_terminal.zig,
// Terminal.zig and Screen.zig at vt-1.0.2.

//! What the OSCs other than the colour ones do: Ghostty's `oscDispatch`
//! and the handler behind it.
//!
//! * OSC 0 and 2 set the title (invalid UTF-8 is ignored, the title is cut
//!   at 1024 bytes); OSC 1 is ignored.
//! * OSC 7, OSC 9;9 and OSC 1337 `CurrentDir` set the working directory
//!   (cut at 4096 bytes, not checked).
//! * OSC 8 opens and closes hyperlinks (see [`Core::start_hyperlink`]).
//! * OSC 52 and OSC 1337 `Copy` write or read a clipboard, as events.
//! * OSC 133 (and OSC 9;12) mark prompts, input and output on the cursor
//!   and the rows (see [`Core::semantic_prompt`]).
//! * OSC 21 (kitty colour protocol) sets, resets and queries colours.
//! * OSC 9, 777 (notifications), 9;4 (progress) and 22 (mouse shape) are
//!   reported as events or state.
//! * The other ConEmu OSC 9 forms are parsed and ignored, as Ghostty's
//!   terminal ignores them.
//! * OSC 1337 inline images (Kimbo's own) raise [`Event::InlineImage`];
//!   multipart images are joined here. An inline image sized in cells
//!   (`width=N` and `height=N`) moves the cursor below it with `height` CR
//!   LFs, as iTerm2 does and fastfetch relies on; one sized otherwise
//!   waits for the app to measure it (see [`Terminal::feed_pausing`]).

use crate::event::{ClipboardTarget, Event, InlineImage, MouseShape, PromptEvent, PromptStart};
use crate::osc::{
    decode_base64, Command, ImagePart, KittyColorKey, KittyColorRequest, KittySpecial,
    PromptOption, SemanticAction, SemanticPrompt, Terminator, MAX_BUF, MAX_IMAGE_OSC, QUERY_REPLY,
};
use crate::storage::cell::{CellContent, SemanticContent};
use crate::storage::page::{Hyperlink, HyperlinkId};
use crate::storage::row::PromptKind;

use super::{Core, Mode, PromptClick, Terminal};

/// Ghostty's limit on a title, in bytes.
const MAX_TITLE: usize = 1024;
/// Ghostty's limit on a reported working directory, in bytes.
const MAX_PWD: usize = 4096;

/// The most `FilePart`s one multipart image may have; more make it too
/// large. iTerm2's `imgcat` sends parts of a few hundred bytes, so this
/// leaves room for a full [`MAX_IMAGE_OSC`] image.
pub const MAX_IMAGE_PARTS: usize = 1 << 18;

/// The most images whose rows the terminal follows for
/// [`Event::ImagesCleared`]; older ones are forgotten (an app keeps fewer).
pub(super) const MAX_IMAGE_SPANS: usize = 256;

/// The rows an inline image covers: its anchor row and the rows below it
/// the cursor moved over for it (1 until its height is known).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageSpan {
    token: u64,
    anchor: crate::storage::row::RowId,
    rows: u16,
    /// Placed on the alternate screen.
    alt: bool,
}

/// An OSC 1337 multipart image being received.
#[derive(Debug)]
pub(crate) struct Multipart {
    args: String,
    data: Vec<u8>,
    parts: usize,
    too_large: bool,
}

impl Multipart {
    pub(crate) fn memory_bytes(&self) -> usize {
        self.data.capacity() + self.args.capacity()
    }
}

/// How the cursor moves after an inline image.
enum ImageAdvance {
    /// Not inline, or too large: it stays.
    None,
    /// Sized in cells: down this many rows.
    Cells(u16),
    /// Sized in pixels, percent or `auto`: the app measures it.
    App,
}

/// The advance an image's arguments ask for: cells when it is inline and
/// both `width` and `height` are plain cell counts (`N`; iTerm2 has no `c`
/// suffix, so `Nc` is not one and the app sizes the image).
fn image_advance(args: &str) -> ImageAdvance {
    let (mut inline, mut width, mut height) = (false, None, None);
    for kv in args.split(';') {
        let Some((key, value)) = kv.split_once('=') else {
            continue;
        };
        match key {
            "inline" => inline = value == "1",
            "width" => width = Some(value),
            "height" => height = Some(value),
            _ => {}
        }
    }
    if !inline {
        return ImageAdvance::None;
    }
    let cells = |v: Option<&str>| -> Option<u32> {
        let v = v?;
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        v.parse::<u32>().ok().filter(|&n| n > 0)
    };
    match (cells(width), cells(height)) {
        (Some(_), Some(h)) => ImageAdvance::Cells(u16::try_from(h).unwrap_or(u16::MAX)),
        _ => ImageAdvance::App,
    }
}

impl Terminal {
    /// Like [`Terminal::feed`], but stops right after an inline image the
    /// app must measure (inline, sized in pixels, percent or `auto`) and
    /// returns the bytes consumed. Until [`Terminal::advance_for_image`]
    /// answers, [`Terminal::image_hold`] names the image and this takes
    /// nothing (returns 0). The caller keeps the rest of the input and
    /// feeds it after the answer. [`Terminal::feed`] never pauses.
    pub fn feed_pausing(&mut self, bytes: &[u8]) -> usize {
        if self.core.image_hold.is_some() {
            return 0;
        }
        self.core.pause_for_images = true;
        let used = self.parser.advance_until_paused(bytes, &mut self.core);
        self.core.pause_for_images = false;
        self.core.prune_links();
        used
    }

    /// The token ([`InlineImage::token`]) of the inline image
    /// [`Terminal::feed_pausing`] waits on, if any.
    pub fn image_hold(&self) -> Option<u64> {
        self.core.image_hold
    }

    /// The app measured the image whose token is `token`: it is `rows`
    /// cells high. With a `fallback` (the app cannot draw the image), that
    /// text is printed where the image was, as plain text (control
    /// characters dropped), followed by CR LF. Then the cursor moves below
    /// the image (`rows` CR LFs, at most a screen) and the hold ends, so
    /// the output that waited lands after both. Returns `false`, doing
    /// nothing, when no image with that token is waiting.
    pub fn advance_for_image(&mut self, token: u64, rows: u16, fallback: Option<&str>) -> bool {
        if self.core.image_hold != Some(token) {
            return false;
        }
        self.core.image_hold = None;
        self.core.set_image_rows(token, rows);
        if let Some(text) = fallback {
            // Printed by the core directly, not parsed: the parser may sit
            // inside a sequence (an ST terminator's second byte) and the
            // held output continues it.
            for c in text.chars().filter(|c| !c.is_control()) {
                self.core.print(c);
            }
            self.core.carriage_return();
            self.core.linefeed();
            self.core.prune_links();
        }
        self.core.advance_below_image(rows);
        true
    }
}

impl Core {
    /// Run the OSC the parser holds. `self.osc` is taken out for the call,
    /// so the command can borrow its bytes.
    pub(crate) fn osc_finish(&mut self, terminator: u8) {
        let mut parser = std::mem::take(&mut self.osc);
        if let Some(cmd) = parser.end(Some(terminator)) {
            self.osc_dispatch(cmd);
        }
        parser.reset();
        self.osc = parser;
    }

    fn osc_dispatch(&mut self, cmd: Command<'_>) {
        match cmd {
            Command::ChangeWindowTitle(title) => {
                // Ghostty checks the whole title, then cuts its bytes; a
                // character the cut splits reads as U+FFFD, as it does
                // from Ghostty's stored bytes.
                if std::str::from_utf8(title).is_err() {
                    return;
                }
                let title = &title[..title.len().min(MAX_TITLE)];
                let title = String::from_utf8_lossy(title).into_owned();
                self.title.clone_from(&title);
                self.events.push(Event::Title(title));
            }
            Command::ChangeWindowIcon(_) => {}
            Command::ReportPwd(url) => {
                let url = &url[..url.len().min(MAX_PWD)];
                let url = String::from_utf8_lossy(url).into_owned();
                // An empty URL clears it (Ghostty's `setPwd`); the event
                // is still reported.
                self.cwd = (!url.is_empty()).then(|| url.clone());
                self.events.push(Event::Cwd(url));
            }
            Command::HyperlinkStart { id, uri } => self.start_hyperlink(uri, id),
            Command::HyperlinkEnd => self.screen.cursor.hyperlink = None,
            Command::ClipboardContents {
                kind,
                data,
                terminator,
            } => {
                let target = ClipboardTarget::from_kind(kind);
                if data == b"?" {
                    self.events
                        .push(Event::ClipboardRequest { target, terminator });
                } else if data.is_empty() {
                    self.events.push(Event::Clipboard {
                        target,
                        data: Vec::new(),
                    });
                } else if let Some(data) = decode_base64(data) {
                    self.events.push(Event::Clipboard { target, data });
                }
            }
            Command::SemanticPrompt(sp) => self.semantic_prompt(&sp),
            Command::ColorOperation {
                payload,
                terminator,
            } => {
                self.color_osc(payload, terminator_byte(terminator));
            }
            Command::KittyColorProtocol {
                requests,
                terminator,
            } => self.kitty_color(&requests, terminator),
            Command::ShowDesktopNotification { title, body } => {
                self.events.push(Event::Notification {
                    title: String::from_utf8_lossy(title).into_owned(),
                    body: String::from_utf8_lossy(body).into_owned(),
                });
            }
            Command::ConEmuProgressReport(report) => self.events.push(Event::Progress(report)),
            Command::ProgramStatus(report) => {
                self.status_reported = true;
                self.events.push(Event::ProgramStatus(report));
            }
            Command::ProgramStatusQuery(terminator) => self.answer_status_query(terminator),
            Command::MouseShape(name) => {
                let shape = if name.is_empty() {
                    Some(MouseShape::Text)
                } else {
                    MouseShape::from_name(name)
                };
                if let Some(shape) = shape {
                    self.mouse_shape = shape;
                    self.events.push(Event::MouseShape(shape));
                }
            }
            Command::ConEmuSleep { .. }
            | Command::ConEmuShowMessageBox(_)
            | Command::ConEmuChangeTabTitle(_)
            | Command::ConEmuWaitInput
            | Command::ConEmuGuiMacro(_)
            | Command::ConEmuRunProcess(_)
            | Command::ConEmuOutputEnvironmentVariable(_)
            | Command::ConEmuXtermEmulation { .. }
            | Command::ConEmuComment(_) => {}
            Command::InlineImage {
                part,
                args,
                data,
                too_large,
            } => self.inline_image(part, args, data, too_large),
        }
    }

    /// Answered here, so the reply keeps its place before that of a device
    /// attributes query sent right after, which is how programs tell.
    fn answer_status_query(&mut self, terminator: Terminator) {
        self.pty_out.extend_from_slice(b"\x1b]");
        self.pty_out.extend_from_slice(QUERY_REPLY.as_bytes());
        self.pty_out.extend_from_slice(terminator.as_bytes());
    }

    /// OSC 1337 inline images: a `File` is raised at once; a multipart
    /// image collects its parts until `FileEnd`. A new `File` or
    /// `MultipartFile` drops a multipart image in progress; parts and an
    /// end without a start are ignored.
    fn inline_image(&mut self, part: ImagePart, args: &[u8], data: &[u8], too_large: bool) {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        match part {
            ImagePart::File => {
                self.multipart = None;
                let data = if too_large { Vec::new() } else { data.to_vec() };
                self.raise_image(text(args), data, too_large);
            }
            ImagePart::MultipartFile => {
                // Arguments are short; a start only holds MAX_BUF of them.
                let args = &args[..args.len().min(MAX_BUF)];
                self.multipart = Some(Box::new(Multipart {
                    args: text(args),
                    data: Vec::new(),
                    parts: 0,
                    too_large,
                }));
            }
            ImagePart::FilePart => {
                let Some(m) = self.multipart.as_mut() else {
                    return;
                };
                if m.too_large {
                    return;
                }
                m.parts += 1;
                if too_large
                    || m.parts > MAX_IMAGE_PARTS
                    || m.data.len() + data.len() > MAX_IMAGE_OSC
                {
                    m.too_large = true;
                    m.data = Vec::new();
                } else {
                    m.data.extend_from_slice(data);
                }
            }
            ImagePart::FileEnd => {
                if let Some(m) = self.multipart.take() {
                    let Multipart {
                        args,
                        data,
                        too_large,
                        ..
                    } = *m;
                    self.raise_image(args, data, too_large);
                }
            }
        }
    }

    /// Report an image anchored at the cursor, then move the cursor below
    /// it (cells) or hold for the app to measure it.
    fn raise_image(&mut self, args: String, data: Vec<u8>, too_large: bool) {
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        let anchor = self.active_row(y).meta().id;
        self.last_image_token += 1;
        let token = self.last_image_token;
        let advance = if too_large {
            ImageAdvance::None
        } else {
            image_advance(&args)
        };
        self.events.push(Event::InlineImage(InlineImage {
            args,
            data,
            too_large,
            anchor,
            col: x,
            token,
        }));
        if self.image_spans.len() == MAX_IMAGE_SPANS {
            self.image_spans.pop_front();
        }
        self.image_spans.push_back(ImageSpan {
            token,
            anchor,
            rows: 1,
            alt: self.alt_active,
        });
        match advance {
            ImageAdvance::Cells(rows) => {
                self.set_image_rows(token, rows);
                self.advance_below_image(rows);
            }
            ImageAdvance::App if self.pause_for_images => self.image_hold = Some(token),
            ImageAdvance::App | ImageAdvance::None => {}
        }
    }

    /// Image `token` is `rows` rows high (at least its anchor row).
    fn set_image_rows(&mut self, token: u64, rows: u16) {
        if let Some(span) = self.image_spans.iter_mut().rev().find(|s| s.token == token) {
            span.rows = rows.max(1);
        }
    }

    /// Active rows `ys` were cleared in full: the images with a row among
    /// them are reported gone ([`Event::ImagesCleared`]). Costs nothing
    /// without images.
    pub(crate) fn clear_images_on(&mut self, ys: std::ops::Range<u16>) {
        if self.image_spans.is_empty() || ys.is_empty() {
            return;
        }
        let pages = &self.screen.pages;
        let base = pages.scrollback_rows();
        let (lo, hi) = (base + usize::from(ys.start), base + usize::from(ys.end));
        let alt = self.alt_active;
        let mut cleared = Vec::new();
        self.image_spans.retain(|span| {
            let Some(top) = pages.find_row(span.anchor) else {
                // A row of the other screen is not here. One of this
                // screen that is gone took its image along (the view drops
                // it with its rows): forget it, so erases stay cheap.
                return span.alt != alt;
            };
            if top < hi && lo < top + usize::from(span.rows) {
                cleared.push(span.token);
                return false;
            }
            true
        });
        if !cleared.is_empty() {
            self.events.push(Event::ImagesCleared(cleared));
        }
    }

    /// Every image is gone (RIS).
    pub(crate) fn clear_all_images(&mut self) {
        if self.image_spans.is_empty() {
            return;
        }
        let cleared = self.image_spans.drain(..).map(|s| s.token).collect();
        self.events.push(Event::ImagesCleared(cleared));
    }

    /// `rows` CR LFs, scrolling as needed, at most a screen's worth: the
    /// cursor ends on the row below an image that tall.
    pub(crate) fn advance_below_image(&mut self, rows: u16) {
        for _ in 0..rows.min(self.rows()) {
            self.carriage_return();
            self.linefeed();
        }
    }

    /// Ghostty's `kittyColorOperation` (OSC 21): sets and resets of the
    /// palette and the foreground, background and cursor colours, in
    /// order, and one reply holding every query (`key=rgb:rr/gg/bb`, or
    /// `key=` for an unset colour that has a terminal colour). The other
    /// named colours are not kept, as in Ghostty.
    fn kitty_color(&mut self, requests: &[KittyColorRequest], terminator: Terminator) {
        use KittyColorKey::{Palette, Special};
        let mut changed = false;
        let mut reply = String::new();
        for request in requests {
            match *request {
                KittyColorRequest::Set(Palette(i), rgb) => changed |= self.palette.set(i, rgb),
                KittyColorRequest::Set(Special(s), rgb) => match s {
                    KittySpecial::Foreground => changed |= self.palette.foreground.set(rgb),
                    KittySpecial::Background => changed |= self.palette.background.set(rgb),
                    KittySpecial::Cursor => changed |= self.palette.cursor.set(rgb),
                    _ => {}
                },
                KittyColorRequest::Reset(Palette(i)) => changed |= self.palette.reset(i),
                KittyColorRequest::Reset(Special(s)) => match s {
                    KittySpecial::Foreground => changed |= self.palette.foreground.reset(),
                    KittySpecial::Background => changed |= self.palette.background.reset(),
                    KittySpecial::Cursor => changed |= self.palette.cursor.reset(),
                    _ => {}
                },
                KittyColorRequest::Query(key) => {
                    // Ghostty's `colorForKitty`: no fallback for the cursor.
                    let color = match key {
                        Palette(i) => Some(self.palette.color(i)),
                        Special(KittySpecial::Foreground) => self.palette.foreground(),
                        Special(KittySpecial::Background) => self.palette.background(),
                        Special(KittySpecial::Cursor) => self.palette.cursor(),
                        Special(_) => None,
                    };
                    if color.is_none() && !key.has_terminal_query_color() {
                        continue;
                    }
                    if reply.is_empty() {
                        reply.push_str("\x1b]21");
                    }
                    reply.push_str(&format!(";{key}="));
                    if let Some(c) = color {
                        reply.push_str(&c.encode_rgb8());
                    }
                }
            }
        }
        if !reply.is_empty() {
            self.pty_out.extend_from_slice(reply.as_bytes());
            self.pty_out.extend_from_slice(terminator.as_bytes());
        }
        if changed {
            self.events.push(Event::ColorsChanged);
        }
    }

    /// Ghostty's `startHyperlink`: printed cells get this link until it
    /// ends. A link without an `id=` gets the next implicit id, so two
    /// OSC 8 with the same URI are two links.
    pub(crate) fn start_hyperlink(&mut self, uri: &[u8], id: Option<&[u8]>) {
        let cursor = &mut self.screen.cursor;
        let id = match id {
            Some(id) => HyperlinkId::Explicit(String::from_utf8_lossy(id).into_owned()),
            None => {
                let id = cursor.hyperlink_implicit_id;
                cursor.hyperlink_implicit_id = id.wrapping_add(1);
                HyperlinkId::Implicit(id)
            }
        };
        cursor.hyperlink = Some(Hyperlink {
            id,
            uri: String::from_utf8_lossy(uri).into_owned(),
        });
    }

    /// Ghostty's `Terminal.semanticPrompt` plus the event its handler
    /// reports.
    pub(crate) fn semantic_prompt(&mut self, sp: &SemanticPrompt<'_>) {
        match sp.action {
            SemanticAction::FreshLine => self.semantic_fresh_line(),
            SemanticAction::FreshLineNewPrompt | SemanticAction::NewCommand => {
                self.semantic_fresh_line();
                self.set_semantic_prompt(sp.prompt_kind());
                if let Some(redraw) = sp.redraw() {
                    self.shell_redraws_prompt = redraw;
                }
                if let Some(events) = sp.click_events() {
                    self.screen.prompt_click = PromptClick::ClickEvents(events);
                } else if let Some(cl) = sp.click() {
                    self.screen.prompt_click = PromptClick::Cl(cl);
                }
            }
            SemanticAction::PromptStart => self.set_semantic_prompt(sp.prompt_kind()),
            SemanticAction::EndPromptStartInput => self.set_semantic_input(false),
            SemanticAction::EndPromptStartInputTerminateEol => self.set_semantic_input(true),
            SemanticAction::EndInputStartOutput => {
                self.set_semantic_output();
                // Fish ends a command line with a new line and then `C` at
                // column 0: the line feed marked that row as a prompt
                // continuation, which it is not.
                let y = self.screen.cursor.y;
                if self.screen.cursor.x == 0 && self.active_row(y).meta().prompt != PromptKind::None
                {
                    self.screen
                        .pages
                        .active_row_mut(y)
                        .set_prompt(PromptKind::None);
                }
            }
            SemanticAction::EndCommand => {
                self.set_semantic_output();
                // Not in Ghostty: a command that left bracketed paste on
                // would speak for a shell that may not know it. One that
                // does sets it again when it reads the next line, after `D`.
                self.modes.set(Mode::BracketedPaste, false);
            }
        }
        if let Some(event) = prompt_event(sp) {
            self.events.push(Event::Prompt(event));
        }
    }

    /// OSC 133 `L` and the fresh line of `A`: a new line unless the cursor
    /// is at the left margin (or left of it).
    fn semantic_fresh_line(&mut self) {
        let left = if self.screen.cursor.x < self.region.left {
            0
        } else {
            self.region.left
        };
        if self.screen.cursor.x == left {
            return;
        }
        self.carriage_return();
        self.index();
    }

    /// Ghostty's `cursorSetSemanticContent(.prompt)`: marks the cursor's
    /// row as a prompt start or continuation.
    fn set_semantic_prompt(&mut self, kind: Option<PromptOption>) {
        self.screen.semantic_seen = true;
        let cursor = &mut self.screen.cursor;
        cursor.semantic_content = SemanticContent::Prompt;
        cursor.semantic_clear_eol = false;
        let mark = match kind.unwrap_or(PromptOption::Initial) {
            PromptOption::Initial | PromptOption::Right => PromptKind::Prompt,
            PromptOption::Continuation | PromptOption::Secondary => PromptKind::PromptContinuation,
        };
        let y = cursor.y;
        self.screen.pages.active_row_mut(y).set_prompt(mark);
    }

    fn set_semantic_input(&mut self, clear_eol: bool) {
        self.screen.semantic_seen = true;
        let cursor = &mut self.screen.cursor;
        cursor.semantic_content = SemanticContent::Input;
        cursor.semantic_clear_eol = clear_eol;
    }

    pub(crate) fn set_semantic_output(&mut self) {
        let cursor = &mut self.screen.cursor;
        cursor.semantic_content = SemanticContent::Output;
        cursor.semantic_clear_eol = false;
    }

    /// The part of Ghostty's `index` that runs after the move: a line feed
    /// ends input started with `I`, and otherwise marks the new row as a
    /// prompt continuation while the cursor writes prompt or input (for
    /// shells that do not mark continuation lines).
    #[cold]
    pub(crate) fn index_semantic(&mut self) {
        if self.screen.cursor.semantic_clear_eol {
            self.set_semantic_output();
        } else {
            let y = self.screen.cursor.y;
            self.screen
                .pages
                .active_row_mut(y)
                .set_prompt(PromptKind::PromptContinuation);
        }
    }

    pub(crate) fn cursor_is_at_prompt(&self) -> bool {
        if self.alt_active {
            return false;
        }
        let cursor = &self.screen.cursor;
        self.active_row(cursor.y).meta().prompt != PromptKind::None
            || cursor.semantic_content != SemanticContent::Output
    }

    /// Whether a full erase (ED 2) happens at a prompt: the last row of the
    /// screen with text, or the first marked row above the blank ones, is a
    /// prompt. Only on the primary screen, and only once OSC 133 was seen.
    pub(crate) fn erase_at_prompt(&self) -> bool {
        if self.alt_active || !self.screen.semantic_seen {
            return false;
        }
        for y in (0..self.rows()).rev() {
            let row = self.active_row(y);
            if row.meta().prompt != PromptKind::None {
                return true;
            }
            if row
                .cells()
                .iter()
                .any(|c| !matches!(c.content(), CellContent::Empty))
            {
                return false;
            }
        }
        false
    }
}

/// The event Ghostty's handler reports for an OSC 133 command.
fn prompt_event(sp: &SemanticPrompt<'_>) -> Option<PromptEvent> {
    Some(match sp.action {
        SemanticAction::FreshLine => return None,
        SemanticAction::FreshLineNewPrompt
        | SemanticAction::NewCommand
        | SemanticAction::PromptStart => PromptEvent::PromptStart(match sp.prompt_kind() {
            None | Some(PromptOption::Initial) => PromptStart::Primary,
            Some(PromptOption::Right) => PromptStart::Right,
            Some(PromptOption::Continuation) => PromptStart::Continuation,
            Some(PromptOption::Secondary) => PromptStart::Secondary,
        }),
        SemanticAction::EndPromptStartInput | SemanticAction::EndPromptStartInputTerminateEol => {
            PromptEvent::InputStart
        }
        SemanticAction::EndInputStartOutput => PromptEvent::OutputStart {
            command: match sp.command_line() {
                Ok(Some(cmd)) => String::from_utf8_lossy(&cmd).into_owned(),
                _ => String::new(),
            },
        },
        SemanticAction::EndCommand => PromptEvent::CommandEnd {
            exit_code: sp.exit_code(),
            err: String::from_utf8_lossy(sp.err().unwrap_or_default()).into_owned(),
        },
    })
}

fn terminator_byte(t: crate::osc::Terminator) -> u8 {
    match t {
        crate::osc::Terminator::Bel => 0x07,
        crate::osc::Terminator::St => 0x1B,
    }
}

#[cfg(test)]
mod tests {
    use crate::event::{ClipboardTarget, Event, InlineImage};
    use crate::osc::{StatusReport, MAX_IMAGE_OSC};
    use crate::terminal::{Config, Terminal};

    fn term(cols: u16, rows: u16) -> Terminal {
        Terminal::new(cols, rows, Config::default())
    }

    fn images(t: &mut Terminal) -> Vec<InlineImage> {
        t.drain_events()
            .filter_map(|e| match e {
                Event::InlineImage(img) => Some(img),
                _ => None,
            })
            .collect()
    }

    fn row(t: &Terminal, y: usize) -> String {
        t.dump().active[y].text()
    }

    #[test]
    fn file_osc_raises_an_image_event() {
        let mut t = term(20, 10);
        t.feed(b"ab");
        let anchor = t.row_id_at(0).unwrap();
        t.feed(b"\x1b]1337;File=name=YS5wbmc=;inline=1;width=4;height=2:iVBORw0KGgo=\x07");
        assert_eq!(
            images(&mut t),
            [InlineImage {
                args: "name=YS5wbmc=;inline=1;width=4;height=2".into(),
                data: b"iVBORw0KGgo=".to_vec(),
                too_large: false,
                anchor,
                col: 2,
                token: 1,
            }]
        );
        let c = t.cursor();
        assert_eq!((c.x, c.y), (0, 2), "the cursor moved below the image");
        t.feed(b"next");
        assert_eq!(row(&t, 2), "next");
    }

    #[test]
    fn multipart_is_joined() {
        let mut t = term(20, 10);
        // Parts without a start, and an end without one, are ignored.
        t.feed(b"\x1b]1337;FilePart=ZZZ\x07\x1b]1337;FileEnd\x07");
        assert_eq!(images(&mut t), []);
        t.feed(b"\x1b]1337;MultipartFile=name=eA==;inline=1;size=6\x07");
        t.feed(b"\x1b]1337;FilePart=AAA\x07\x1b]1337;FilePart=BBB\x1b\\");
        t.feed(b"\x1b]1337;FileEnd\x07");
        let got = images(&mut t);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].args, "name=eA==;inline=1;size=6");
        assert_eq!(got[0].data, b"AAABBB");
        assert!(!got[0].too_large);
        // The end consumed the start.
        t.feed(b"\x1b]1337;FileEnd\x07");
        assert_eq!(images(&mut t), []);
    }

    #[test]
    fn multipart_resets_on_ris_and_new_file() {
        let mut t = term(20, 10);
        t.feed(b"\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart=AAA\x07");
        t.feed(b"\x1bc\x1b]1337;FileEnd\x07");
        assert_eq!(images(&mut t), []);
        t.feed(b"\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart=AAA\x07");
        t.feed(b"\x1b]1337;File=inline=0:QUJD\x07\x1b]1337;FileEnd\x07");
        let got = images(&mut t);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].data, b"QUJD");
    }

    #[test]
    fn multipart_sum_over_the_cap_is_too_large() {
        let mut t = term(20, 10);
        t.feed(b"\x1b]1337;MultipartFile=inline=1\x07");
        let part = vec![b'A'; MAX_IMAGE_OSC / 2 + 16];
        for _ in 0..2 {
            let mut seq = b"\x1b]1337;FilePart=".to_vec();
            seq.extend_from_slice(&part);
            seq.push(0x07);
            t.feed(&seq);
        }
        t.feed(b"\x1b]1337;FileEnd\x07");
        let got = images(&mut t);
        assert_eq!(got.len(), 1);
        assert!(got[0].too_large);
        assert!(got[0].data.is_empty());
    }

    #[test]
    fn oversize_is_dropped_with_a_marker() {
        let mut t = term(20, 5);
        let mut seq = b"\x1b]1337;File=name=eA==;inline=1;width=4;height=2:".to_vec();
        seq.extend(std::iter::repeat_n(b'A', 15 * 1024 * 1024));
        seq.extend_from_slice(b"\x07next");
        for chunk in seq.chunks(64 * 1024) {
            t.feed(chunk);
        }
        let got = images(&mut t);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].args, "name=eA==;inline=1;width=4;height=2");
        assert!(got[0].too_large);
        assert!(got[0].data.is_empty());
        // Nothing of the payload reached the grid; the text after it did.
        assert_eq!(row(&t, 0), "next");
        assert!(t.memory_bytes() < 8 * 1024 * 1024, "the capture was freed");
    }

    #[test]
    fn multipart_args_are_capped() {
        let mut t = term(20, 10);
        let mut seq = b"\x1b]1337;MultipartFile=inline=1;name=".to_vec();
        seq.extend(std::iter::repeat_n(b'n', 3 * crate::osc::MAX_BUF));
        seq.extend_from_slice(b"\x07\x1b]1337;FileEnd\x07");
        t.feed(&seq);
        let got = images(&mut t);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].args.len(), crate::osc::MAX_BUF);
    }

    #[test]
    fn copy_and_currentdir_still_work() {
        let mut t = term(20, 5);
        t.feed(b"\x1b]1337;Copy=:aGk=\x07\x1b]1337;CurrentDir=/var\x07");
        assert_eq!(
            t.drain_events().collect::<Vec<_>>(),
            [
                Event::Clipboard {
                    target: ClipboardTarget::Standard,
                    data: b"hi".to_vec()
                },
                Event::Cwd("/var".into()),
            ]
        );
    }

    /// iTerm2 has no `c` suffix: `10c` is not a cell count, so the image is
    /// sized by the app (as the app's argument parser reads it: auto) and
    /// the feed waits for it instead of moving the cursor.
    #[test]
    fn c_suffix_is_not_a_cell_count() {
        let mut t = term(20, 10);
        let input = b"\x1b]1337;File=inline=1;width=10c;height=3c:AAAA\x07after";
        let used = t.feed_pausing(input);
        assert_eq!(&input[used..], b"after");
        assert!(t.image_hold().is_some(), "the app measures it");
        assert_eq!((t.cursor().x, t.cursor().y), (0, 0), "no cell advance");
    }

    /// The fallback is printed at the hold point as plain text: control
    /// characters in it cannot run as sequences.
    #[test]
    fn fallback_is_printed_as_plain_text() {
        let mut t = term(30, 10);
        t.feed_pausing(b"ab\x1b]1337;File=inline=1;width=9px;height=9px:AAAA\x07");
        let token = t.image_hold().expect("held");
        assert!(t.advance_for_image(token, 0, Some("[x\x1b[2J\x07y]")));
        assert_eq!(row(&t, 0), "ab[x[2Jy]");
        assert_eq!((t.cursor().x, t.cursor().y), (0, 1), "next line");
        // Ended by ST: the held output may still finish the terminator.
        let input = b"\x1b]1337;File=inline=1;width=9px;height=9px:AAAA\x1b\\after";
        let used = t.feed_pausing(input);
        let token = t.image_hold().expect("held");
        assert!(t.advance_for_image(token, 0, Some("[fb]")));
        t.feed(&input[used..]);
        assert_eq!(row(&t, 1), "[fb]");
        assert_eq!(row(&t, 2), "after");
    }

    #[test]
    fn pixel_sized_image_pauses_the_feed() {
        let mut t = term(20, 10);
        let input = b"\x1b]1337;File=inline=1;width=100px;height=40px:AAAA\x07after";
        let used = t.feed_pausing(input);
        assert_eq!(&input[used..], b"after", "stopped right after the image");
        let token = t.image_hold().expect("waiting for the app");
        assert_eq!(images(&mut t)[0].token, token);
        assert_eq!(
            t.feed_pausing(b"x"),
            0,
            "nothing more until the app answers"
        );
        assert!(!t.advance_for_image(token + 1, 3, None), "wrong id");
        assert!(t.advance_for_image(token, 3, None));
        assert_eq!(t.image_hold(), None);
        assert_eq!(t.feed_pausing(b"after"), 5);
        assert_eq!(row(&t, 3), "after");
    }

    fn cleared(t: &mut Terminal) -> Vec<u64> {
        t.drain_events()
            .filter_map(|e| match e {
                Event::ImagesCleared(tokens) => Some(tokens),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// A 2 row image at row 2 (token 1), the cursor then on row 4.
    fn with_image() -> Terminal {
        let mut t = term(20, 10);
        t.feed(b"\r\n\r\n\x1b]1337;File=inline=1;width=4;height=2:QUJD\x07");
        assert_eq!(images(&mut t).len(), 1);
        assert_eq!(t.cursor().y, 4);
        t
    }

    #[test]
    fn clearing_an_image_row_reports_it_once() {
        // ED 2, ED 0 above the image, ED 0 over its second row, ED 1 over
        // it, EL 2 on its top row, EL 0 from column 0, RIS.
        for (what, seq) in [
            ("ED 2", &b"\x1b[2J"[..]),
            ("ED 0 from row 1", b"\x1b[2;5H\x1b[J"),
            ("ED 0 over its second row", b"\x1b[4;1H\x1b[J"),
            ("ED 1 below it", b"\x1b[6;1H\x1b[1J"),
            ("EL 2", b"\x1b[3;5H\x1b[2K"),
            ("EL 0 from column 0", b"\x1b[4;1H\x1b[K"),
            ("RIS", b"\x1bc"),
        ] {
            let mut t = with_image();
            t.feed(seq);
            assert_eq!(cleared(&mut t), [1], "{what}");
            t.feed(seq);
            assert_eq!(cleared(&mut t), [] as [u64; 0], "{what} again");
        }
    }

    #[test]
    fn clearing_other_rows_or_part_of_one_keeps_the_image() {
        for (what, seq) in [
            ("ED 0 below it", &b"\x1b[5;1H\x1b[J"[..]),
            ("ED 1 above it", b"\x1b[2;20H\x1b[1J"),
            ("EL 0 right of column 5", b"\x1b[3;6H\x1b[K"),
            ("EL 1 left of column 5", b"\x1b[3;5H\x1b[1K"),
            ("EL 2 on another row", b"\x1b[1;1H\x1b[2K"),
            ("ED 3 (history only)", b"\x1b[3J"),
        ] {
            let mut t = with_image();
            t.feed(seq);
            assert_eq!(cleared(&mut t), [] as [u64; 0], "{what}");
        }
    }

    #[test]
    fn clearing_the_alternate_screen_keeps_primary_images() {
        let mut t = with_image();
        t.feed(b"\x1b[?1049h\x1b[2J");
        assert_eq!(cleared(&mut t), [] as [u64; 0]);
        t.feed(b"\x1b[?1049l\x1b[2J");
        assert_eq!(cleared(&mut t), [1]);
    }

    /// T21 review minor: an image whose rows left the history is
    /// forgotten at the next full-row erase (the view drops it with its
    /// rows), so erases stay cheap. Primary images survive an erase on the
    /// alternate screen, where their rows cannot be found either.
    #[test]
    fn evicted_image_spans_are_pruned() {
        let mut t = Terminal::new(
            20,
            10,
            Config {
                scrollback_lines: 5,
                ..Config::default()
            },
        );
        t.feed(b"\x1b]1337;File=inline=1;width=4;height=2:QUJD\x07");
        t.feed(b"\x1b]1337;File=inline=1;width=4;height=2:QUJD\x07");
        assert_eq!(images(&mut t).len(), 2);
        t.feed(b"\x1b[?1049h\x1b[2J");
        assert_eq!(t.core.image_spans.len(), 2, "kept on the alternate");
        t.feed(b"\x1b[?1049l");
        t.feed("x\r\n".repeat(100).as_bytes());
        t.feed(b"\x1b[2K");
        assert_eq!(cleared(&mut t), [] as [u64; 0]);
        assert!(t.core.image_spans.is_empty(), "both rows left the history");
    }

    #[test]
    fn the_status_query_is_answered_in_order() {
        let mut t = Terminal::new(20, 5, Config::default());
        t.feed(b"\x1b]7501;?\x07\x1b[c");
        let reply = String::from_utf8(t.take_pty_output()).unwrap();
        let (status, attributes) = reply.split_once('\x07').unwrap();
        assert_eq!(
            status,
            "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth"
        );
        assert!(attributes.starts_with("\x1b[?"), "{attributes:?}");
    }

    #[test]
    fn a_status_report_is_an_event_and_sends_nothing_back() {
        let mut t = Terminal::new(20, 5, Config::default());
        t.feed(b"\x1b]7501;state=working:id=a\x1b\\\x1b]7501;state=nonsense\x07\x1bc\x1bc");
        let reports: Vec<StatusReport> = t
            .drain_events()
            .filter_map(|e| match e {
                Event::ProgramStatus(report) => Some(report),
                _ => None,
            })
            .collect();
        let [StatusReport::Set { id, status }, StatusReport::Clear { id: all }] = &reports[..]
        else {
            panic!("{reports:?}");
        };
        assert_eq!((id.as_str(), all.as_str()), ("a", ""));
        assert_eq!(status.state, crate::osc::ProgramState::Working);
        assert!(t.take_pty_output().is_empty());
    }

    #[test]
    fn a_selective_erase_clears_the_image_too() {
        // An image is not a protected cell.
        let mut t = with_image();
        t.feed(b"\x1b[?2J");
        assert_eq!(cleared(&mut t), [1]);
    }
}
