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

use crate::event::{ClipboardTarget, Event, MouseShape, PromptEvent, PromptStart};
use crate::osc::{
    decode_base64, Command, KittyColorKey, KittyColorRequest, KittySpecial, PromptOption,
    SemanticAction, SemanticPrompt, Terminator,
};
use crate::storage::cell::{CellContent, SemanticContent};
use crate::storage::page::{Hyperlink, HyperlinkId};
use crate::storage::row::PromptKind;

use super::{Core, PromptClick};

/// Ghostty's limit on a title, in bytes.
const MAX_TITLE: usize = 1024;
/// Ghostty's limit on a reported working directory, in bytes.
const MAX_PWD: usize = 4096;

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
            SemanticAction::EndCommand => self.set_semantic_output(),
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
