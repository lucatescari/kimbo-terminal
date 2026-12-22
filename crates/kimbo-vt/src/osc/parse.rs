// Ported from Ghostty (MIT), src/terminal/osc/parsers/*.zig at vt-1.0.2.

//! The command parsers: what each OSC number's payload means. One function
//! per Ghostty parser file. Commands Ghostty parses but whose effects live
//! outside a terminal engine, or in later stages (kitty text sizing, drag
//! and drop, desktop notifications and clipboard; hierarchical
//! context), parse to `None` here.

use super::{
    image_key, parse_int, Command, ImagePart, KittyColorKey, KittyColorRequest, Parser,
    ProgressReport, ProgressState, SemanticAction, SemanticPrompt, State, Terminator,
};

/// Turn the ended sequence into a command.
pub(super) fn command(p: &Parser, term: Terminator) -> Option<Command<'_>> {
    let captured = matches!(p.state(), State::Capture(_));
    match p.prefix() {
        b"0" | b"2" => string(p, captured).map(Command::ChangeWindowTitle),
        b"1" => string(p, captured).map(Command::ChangeWindowIcon),
        b"4" | b"5" | b"10" | b"11" | b"12" | b"13" | b"14" | b"15" | b"16" | b"17" | b"18"
        | b"19" | b"104" | b"105" | b"110" | b"111" | b"112" | b"113" | b"114" | b"115"
        | b"116" | b"117" | b"118" | b"119" => Some(Command::ColorOperation {
            payload: if captured { &p.buf } else { p.prefix() },
            terminator: term,
        }),
        b"7" => string(p, captured).map(Command::ReportPwd),
        b"8" if captured => hyperlink(p),
        b"9" if captured => osc9(p),
        b"21" if captured => kitty_color(p, term),
        b"22" => string(p, captured).map(Command::MouseShape),
        b"52" if captured => clipboard(p, term),
        b"133" if captured => semantic_prompt(p.trailing()),
        b"777" if captured => rxvt_extension(p),
        b"1337" if captured => iterm2(p),
        b"7501" if captured => match p.trailing() {
            b"?" => Some(Command::ProgramStatusQuery(term)),
            report => super::status::parse(report).map(Command::ProgramStatus),
        },
        // Parsed by Ghostty, no effect here (see the module docs), and the
        // prefixes that only lead to longer numbers.
        _ => None,
    }
}

/// The payload of a command whose parser adds a string terminator: `None`
/// without a capture or when the terminator does not fit.
fn string(p: &Parser, captured: bool) -> Option<&[u8]> {
    (captured && p.nul_fits()).then(|| p.trailing())
}

/// OSC 21 (`kitty_color.zig`): `;`-separated `key=value` requests. An
/// empty or unknown key, or an invalid colour, is skipped; more than
/// twice [`KittyColorKey::MAX`] requests make the whole OSC invalid.
fn kitty_color(p: &Parser, term: Terminator) -> Option<Command<'_>> {
    let mut requests = Vec::new();
    for kv in p.trailing().split(|&b| b == b';') {
        if requests.len() >= KittyColorKey::MAX * 2 {
            return None;
        }
        let (k, value) = match kv.iter().position(|&b| b == b'=') {
            Some(i) => (&kv[..i], &kv[i + 1..]),
            None => (kv, &kv[kv.len()..]),
        };
        if k.is_empty() {
            continue;
        }
        let Some(key) = KittyColorKey::parse(k) else {
            continue;
        };
        let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
        let end = value
            .iter()
            .rposition(|&b| b != b' ')
            .map_or(start, |i| i + 1);
        let value = &value[start..end];
        requests.push(if value.is_empty() {
            KittyColorRequest::Reset(key)
        } else if value == b"?" {
            KittyColorRequest::Query(key)
        } else {
            let Some(color) = crate::terminal::Rgb::parse(value) else {
                continue;
            };
            KittyColorRequest::Set(key, color)
        });
    }
    Some(Command::KittyColorProtocol {
        requests,
        terminator: term,
    })
}

/// OSC 8 (`hyperlink.zig`): `params;uri`, the params `:`-separated
/// `key=value` pairs of which only `id` is used.
fn hyperlink(p: &Parser) -> Option<Command<'_>> {
    if !p.nul_fits() {
        return None;
    }
    let data = p.trailing();
    let s = data.iter().position(|&b| b == b';')?;
    let uri = &data[s + 1..];
    let mut id = None;
    // Ghostty walks the pairs and stops at the first one without `=`.
    for kv in data[..s].split(|&b| b == b':') {
        let Some(eq) = kv.iter().position(|&b| b == b'=') else {
            break;
        };
        if &kv[..eq] == b"id" && eq + 1 < kv.len() {
            id = Some(&kv[eq + 1..]);
        }
    }
    if uri.is_empty() {
        if id.is_some() {
            return None;
        }
        return Some(Command::HyperlinkEnd);
    }
    Some(Command::HyperlinkStart { id, uri })
}

/// OSC 52 (`clipboard_operation.zig`): `kind;data` or `;data`.
fn clipboard(p: &Parser, term: Terminator) -> Option<Command<'_>> {
    if !p.nul_fits() {
        return None;
    }
    let data = p.trailing();
    if data.is_empty() {
        return None;
    }
    if data[0] == b';' {
        return Some(Command::ClipboardContents {
            kind: b'c',
            data: &data[1..],
            terminator: term,
        });
    }
    if data.len() < 2 || data[1] != b';' {
        return None;
    }
    Some(Command::ClipboardContents {
        kind: data[0],
        data: &data[2..],
        terminator: term,
    })
}

/// OSC 133 (`semantic_prompt.zig`): an action letter, then `;options` for
/// every action but `L`.
pub(super) fn semantic_prompt(data: &[u8]) -> Option<Command<'_>> {
    let (&first, rest) = data.split_first()?;
    let action = match first {
        b'A' => SemanticAction::FreshLineNewPrompt,
        b'B' => SemanticAction::EndPromptStartInput,
        b'I' => SemanticAction::EndPromptStartInputTerminateEol,
        b'C' => SemanticAction::EndInputStartOutput,
        b'D' => SemanticAction::EndCommand,
        b'N' => SemanticAction::NewCommand,
        b'P' => SemanticAction::PromptStart,
        b'L' => {
            return rest
                .is_empty()
                .then(|| Command::SemanticPrompt(SemanticPrompt::new(SemanticAction::FreshLine)));
        }
        _ => return None,
    };
    let options = match rest {
        [] => rest,
        [b';', options @ ..] => options,
        _ => return None,
    };
    Some(Command::SemanticPrompt(SemanticPrompt { action, options }))
}

/// OSC 777 (`rxvt_extension.zig`): only `notify;title;body`.
fn rxvt_extension(p: &Parser) -> Option<Command<'_>> {
    if !p.nul_fits() {
        return None;
    }
    let data = p.trailing();
    let k = data.iter().position(|&b| b == b';')?;
    if &data[..k] != b"notify" {
        return None;
    }
    let t = k + 1 + data[k + 1..].iter().position(|&b| b == b';')?;
    Some(Command::ShowDesktopNotification {
        title: &data[k + 1..t],
        body: &data[t + 1..],
    })
}

/// OSC 1337 inline images (Kimbo's own, not in Ghostty): `File=args:data`,
/// `MultipartFile=args`, `FilePart=data` and `FileEnd`.
pub(super) fn inline_image(data: &[u8], too_large: bool) -> Option<Command<'_>> {
    if data == b"FileEnd" {
        return Some(Command::InlineImage {
            part: ImagePart::FileEnd,
            args: b"",
            data: b"",
            too_large,
        });
    }
    let (part, key_len) = image_key(data)?;
    let value = &data[key_len..];
    let (args, data) = match part {
        ImagePart::FilePart => (&value[..0], value),
        _ => match value.iter().position(|&b| b == b':') {
            Some(i) => (&value[..i], &value[i + 1..]),
            None => (value, &value[value.len()..]),
        },
    };
    // A too large image's data was dropped; what is left of a `FilePart`
    // is only its first bytes.
    let data = match part {
        ImagePart::MultipartFile => &data[..0],
        _ if too_large => &data[..0],
        _ => data,
    };
    Some(Command::InlineImage {
        part,
        args,
        data,
        too_large,
    })
}

/// OSC 1337 (`iterm2.zig`): `Copy=:base64` and `CurrentDir=path`, plus
/// Kimbo's inline images ([`inline_image`]); every other key is not a
/// command.
fn iterm2(p: &Parser) -> Option<Command<'_>> {
    if let Some(cmd) = inline_image(p.trailing(), false) {
        return Some(cmd);
    }
    if !p.nul_fits() {
        return None;
    }
    let data = p.trailing();
    let (key, value) = match data.iter().position(|&b| b == b'=') {
        Some(i) => (&data[..i], Some(&data[i + 1..])),
        None => (data, None),
    };
    if key.eq_ignore_ascii_case(b"Copy") {
        let value = value?;
        let value = value.strip_prefix(b":")?;
        if value.is_empty() || value == b"?" {
            return None;
        }
        return Some(Command::ClipboardContents {
            kind: b'c',
            data: value,
            terminator: Terminator::St,
        });
    }
    if key.eq_ignore_ascii_case(b"CurrentDir") {
        let value = value?;
        if value.is_empty() {
            return None;
        }
        return Some(Command::ReportPwd(value));
    }
    None
}

/// OSC 9 (`osc9.zig`): a ConEmu command (`9;N...`), else an iTerm2 desktop
/// notification whose body is the whole payload.
fn osc9(p: &Parser) -> Option<Command<'_>> {
    let data = p.trailing();
    if let Some(cmd) = conemu(p, data) {
        return cmd;
    }
    p.nul_fits().then_some(Command::ShowDesktopNotification {
        title: b"",
        body: data,
    })
}

/// The ConEmu forms of OSC 9: `Some(command)` when the payload is one
/// (`Some(None)` when it is but the terminator does not fit), `None` to
/// fall back to a notification.
fn conemu<'a>(p: &Parser, data: &'a [u8]) -> Option<Option<Command<'a>>> {
    let nul = p.nul_fits();
    // `N;value` forms that add a terminator.
    let value = |n: usize| -> Option<Option<&'a [u8]>> {
        if data.len() < n + 1 || data[n] != b';' {
            return None;
        }
        Some(nul.then(|| &data[n + 1..]))
    };
    let first = *data.first()?;
    let cmd = match first {
        b'1' => match *data.get(1)? {
            b';' => Some(Command::ConEmuSleep {
                duration_ms: parse_int::<u16>(&data[2..]).map_or(100, |n| n.min(10_000)),
            }),
            b'0' => {
                let (keyboard, output) = if data.len() == 2 {
                    (Some(true), Some(true))
                } else {
                    if data.len() < 4 || data[2] != b';' {
                        return None;
                    }
                    match data[3] {
                        b'0' => (Some(false), Some(false)),
                        b'1' => (Some(true), Some(true)),
                        b'2' => (None, Some(false)),
                        b'3' => (None, Some(true)),
                        _ => return None,
                    }
                };
                Some(Command::ConEmuXtermEmulation { keyboard, output })
            }
            b'1' => {
                if data.len() < 3 || data[2] != b';' {
                    return None;
                }
                nul.then(|| Command::ConEmuComment(&data[3..]))
            }
            b'2' => Some(Command::SemanticPrompt(SemanticPrompt::new(
                SemanticAction::FreshLineNewPrompt,
            ))),
            _ => return None,
        },
        b'2' => value(1)?.map(Command::ConEmuShowMessageBox),
        b'3' => {
            if data.len() < 2 || data[1] != b';' {
                return None;
            }
            if data.len() == 2 {
                Some(Command::ConEmuChangeTabTitle(None))
            } else {
                nul.then(|| Command::ConEmuChangeTabTitle(Some(&data[2..])))
            }
        }
        b'4' => {
            if data.len() < 3 || data[1] != b';' {
                return None;
            }
            let state = match data[2] {
                b'0' => ProgressState::Remove,
                b'1' => ProgressState::Set,
                b'2' => ProgressState::Error,
                b'3' => ProgressState::Indeterminate,
                b'4' => ProgressState::Pause,
                _ => return None,
            };
            let mut report = ProgressReport {
                state,
                progress: (state == ProgressState::Set).then_some(0),
            };
            if matches!(
                state,
                ProgressState::Set | ProgressState::Error | ProgressState::Pause
            ) && data.len() >= 4
                && data[3] == b';'
            {
                report.progress = parse_int::<usize>(&data[4..]).map(|n| n.min(100) as u8);
            }
            Some(Command::ConEmuProgressReport(report))
        }
        b'5' => Some(Command::ConEmuWaitInput),
        b'6' => value(1)?.map(Command::ConEmuGuiMacro),
        b'7' => value(1)?.map(Command::ConEmuRunProcess),
        b'8' => value(1)?.map(Command::ConEmuOutputEnvironmentVariable),
        b'9' => value(1)?.map(Command::ReportPwd),
        _ => return None,
    };
    Some(cmd)
}
