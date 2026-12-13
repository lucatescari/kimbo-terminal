// Ported from Ghostty (MIT), src/terminal/osc/parsers/color.zig,
// src/terminal/osc.zig and src/terminal/stream_terminal.zig at vt-1.0.2.

//! The colour OSCs: 4 and 104 (palette), 5 and 105 (special colours, parsed
//! and ignored), 10 to 19 and 110 to 119 (dynamic colours; only the
//! foreground, background and cursor are kept).
//!
//! [`parse`] turns the data of one OSC into [`Request`]s exactly as Ghostty's
//! `parseColor` does: values are separated by `;` and empty ones are skipped;
//! a get or set list stops at its first invalid index or colour spec, keeping
//! what came before (as xterm does); a reset list skips invalid indexes. Then
//! [`Core::color_operation`] applies them in order, as Ghostty's stream
//! handler does, and writes the replies to queries in one piece.
//!
//! What Kimbo does differently: nothing in the behaviour. A colour OSC whose
//! data after the first `;` is longer than 2048 bytes (Ghostty's fixed
//! capture buffer) is dropped whole.

use super::palette::Rgb;
use super::Core;
use crate::event::Event;

/// The longest data Ghostty captures after the `;` of a colour OSC.
const MAX_DATA: usize = 2048;

/// One of xterm's special colours (OSC 4 with 256 added, OSC 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Special {
    Bold,
    Underline,
    Blink,
    Reverse,
    Italic,
}

impl Special {
    fn from_int(n: u16) -> Option<Special> {
        Some(match n {
            0 => Special::Bold,
            1 => Special::Underline,
            2 => Special::Blink,
            3 => Special::Reverse,
            4 => Special::Italic,
            _ => return None,
        })
    }
}

/// The dynamic colours, numbered as their OSC (10 to 19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dynamic {
    Foreground = 10,
    Background = 11,
    Cursor = 12,
    PointerForeground = 13,
    PointerBackground = 14,
    TektronixForeground = 15,
    TektronixBackground = 16,
    HighlightBackground = 17,
    TektronixCursor = 18,
    HighlightForeground = 19,
}

impl Dynamic {
    fn from_int(n: u16) -> Option<Dynamic> {
        Some(match n {
            10 => Dynamic::Foreground,
            11 => Dynamic::Background,
            12 => Dynamic::Cursor,
            13 => Dynamic::PointerForeground,
            14 => Dynamic::PointerBackground,
            15 => Dynamic::TektronixForeground,
            16 => Dynamic::TektronixBackground,
            17 => Dynamic::HighlightBackground,
            18 => Dynamic::TektronixCursor,
            19 => Dynamic::HighlightForeground,
            _ => return None,
        })
    }

    /// The colour the next value of a multi-value OSC 10 to 19 is for.
    fn next(self) -> Option<Dynamic> {
        Dynamic::from_int(self as u16 + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Palette(u8),
    Special(Special),
    Dynamic(Dynamic),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Set(Target, Rgb),
    Query(Target),
    Reset(Target),
    ResetPalette,
    ResetSpecial,
}

/// How the program ended the OSC; a reply ends the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Terminator {
    St,
    Bel,
}

impl Terminator {
    /// BEL gets BEL; any other byte gets ST.
    pub(crate) fn from_byte(byte: u8) -> Terminator {
        if byte == 0x07 {
            Terminator::Bel
        } else {
            Terminator::St
        }
    }

    pub(crate) fn as_bytes(self) -> &'static [u8] {
        match self {
            Terminator::St => b"\x1b\\",
            Terminator::Bel => b"\x07",
        }
    }
}

/// The colour operation number `prefix` names (the digits before the first
/// `;`), if it is one: 4, 5, 10 to 19, 104, 105 or 110 to 119.
fn operation(prefix: &[u8]) -> Option<u16> {
    match prefix {
        b"4" => Some(4),
        b"5" => Some(5),
        [b'1', d @ b'0'..=b'9'] => Some(10 + u16::from(d - b'0')),
        b"104" => Some(104),
        b"105" => Some(105),
        [b'1', b'1', d @ b'0'..=b'9'] => Some(110 + u16::from(d - b'0')),
        _ => None,
    }
}

/// The colour operation `payload` (an OSC string without its terminator)
/// holds, with its requests. `None` when it is not one, or when its data is
/// longer than Ghostty captures.
pub(crate) fn parse_payload(payload: &[u8]) -> Option<(u16, Vec<Request>)> {
    let (prefix, data) = match payload.iter().position(|&b| b == b';') {
        Some(i) => (&payload[..i], &payload[i + 1..]),
        None => (payload, &payload[payload.len()..]),
    };
    let op = operation(prefix)?;
    if data.len() > MAX_DATA {
        return None;
    }
    Some((op, parse(op, data)))
}

/// The requests of operation `op` (4, 5, 10 to 19, 104, 105, 110 to 119) for
/// the data after the first `;`.
pub(crate) fn parse(op: u16, data: &[u8]) -> Vec<Request> {
    let mut tokens = data.split(|&b| b == b';').filter(|t| !t.is_empty());
    match op {
        4 | 5 => get_set_ansi(op, &mut tokens),
        104 | 105 => reset_ansi(op, &mut tokens),
        10..=19 => Dynamic::from_int(op).map_or_else(Vec::new, |d| get_set_dynamic(d, &mut tokens)),
        110..=119 => {
            Dynamic::from_int(op - 100).map_or_else(Vec::new, |d| reset_dynamic(d, &mut tokens))
        }
        _ => Vec::new(),
    }
}

/// A decimal index up to 511 (Ghostty's `u9`): digits only, no sign, no
/// separators.
fn parse_u9(token: &[u8]) -> Option<u16> {
    if token.is_empty() {
        return None;
    }
    let mut n: u16 = 0;
    for &b in token {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u16::from(b - b'0');
        if n > 511 {
            return None;
        }
    }
    Some(n)
}

/// The target OSC `op` (4 or 104 take the palette and, past it, the special
/// colours; 5 and 105 take the special colours) gives for index `n`.
fn ansi_target(op: u16, n: u16) -> Option<Target> {
    match op {
        4 | 104 => match u8::try_from(n) {
            Ok(i) => Some(Target::Palette(i)),
            Err(_) => Special::from_int(n - 256).map(Target::Special),
        },
        _ => {
            if n > 7 {
                return None;
            }
            Special::from_int(n).map(Target::Special)
        }
    }
}

/// OSC 4 and 5: `index ; spec` pairs.
fn get_set_ansi<'a>(op: u16, tokens: &mut impl Iterator<Item = &'a [u8]>) -> Vec<Request> {
    let mut out = Vec::new();
    // In any error case the accumulated results are returned (xterm's
    // ChangeAnsiColorRequest).
    while let (Some(color), Some(spec)) = (tokens.next(), tokens.next()) {
        let Some(target) = parse_u9(color).and_then(|n| ansi_target(op, n)) else {
            return out;
        };
        if spec == b"?" {
            out.push(Request::Query(target));
            continue;
        }
        let Some(rgb) = Rgb::parse(spec) else {
            return out;
        };
        out.push(Request::Set(target, rgb));
    }
    out
}

/// OSC 104 and 105: indexes to reset, none meaning all.
fn reset_ansi<'a>(op: u16, tokens: &mut impl Iterator<Item = &'a [u8]>) -> Vec<Request> {
    let mut out = Vec::new();
    // xterm stops at the first error; Ghostty (like Kitty) goes on with the
    // next value.
    for token in tokens {
        let Some(target) = parse_u9(token).and_then(|n| ansi_target(op, n)) else {
            continue;
        };
        out.push(Request::Reset(target));
    }
    if out.is_empty() {
        // Nothing valid to reset: reset the whole table, as Ghostty does
        // for no parameters (and, as a quirk of its loop, for a list of
        // only invalid ones).
        out.push(if op == 104 {
            Request::ResetPalette
        } else {
            Request::ResetSpecial
        });
    }
    out
}

/// OSC 10 to 19: one value per colour, from `start` on.
fn get_set_dynamic<'a>(
    start: Dynamic,
    tokens: &mut impl Iterator<Item = &'a [u8]>,
) -> Vec<Request> {
    let mut out = Vec::new();
    let mut color = start;
    // As xterm's ChangeColorsRequest, any error returns what was gathered.
    for spec in tokens {
        if spec == b"?" {
            out.push(Request::Query(Target::Dynamic(color)));
        } else {
            let Some(rgb) = Rgb::parse(spec) else {
                return out;
            };
            out.push(Request::Set(Target::Dynamic(color), rgb));
        }
        // Each following value is for the next colour, while there is one.
        match color.next() {
            Some(next) => color = next,
            None => return out,
        }
    }
    out
}

/// OSC 110 to 119: any value at all makes the request empty (xterm allows
/// only a trailing `;`, which the tokenizer drops).
fn reset_dynamic<'a>(color: Dynamic, tokens: &mut impl Iterator<Item = &'a [u8]>) -> Vec<Request> {
    if tokens.next().is_some() {
        return Vec::new();
    }
    vec![Request::Reset(Target::Dynamic(color))]
}

impl Core {
    /// Apply the colour operation in `payload` (an OSC string) if it is one,
    /// and answer its queries; `terminator` is the byte that ended the OSC.
    /// Returns whether `payload` was a colour OSC.
    pub(crate) fn color_osc(&mut self, payload: &[u8], terminator: u8) -> bool {
        let Some((_op, requests)) = parse_payload(payload) else {
            return false;
        };
        self.color_operation(&requests, Terminator::from_byte(terminator));
        true
    }

    /// Ghostty's `colorOperation`: apply `requests` in order, writing one
    /// reply per query with the program's terminator, and raise
    /// [`Event::ColorsChanged`] once if a colour in effect changed.
    fn color_operation(&mut self, requests: &[Request], terminator: Terminator) {
        let mut changed = false;
        for request in requests {
            match *request {
                Request::Set(Target::Palette(i), rgb) => changed |= self.palette.set(i, rgb),
                Request::Set(Target::Dynamic(d), rgb) => match d {
                    Dynamic::Foreground => changed |= self.palette.foreground.set(rgb),
                    Dynamic::Background => changed |= self.palette.background.set(rgb),
                    Dynamic::Cursor => changed |= self.palette.cursor.set(rgb),
                    _ => {}
                },
                Request::Reset(Target::Palette(i)) => changed |= self.palette.reset(i),
                Request::Reset(Target::Dynamic(d)) => match d {
                    Dynamic::Foreground => changed |= self.palette.foreground.reset(),
                    Dynamic::Background => changed |= self.palette.background.reset(),
                    Dynamic::Cursor => changed |= self.palette.cursor.reset(),
                    _ => {}
                },
                Request::ResetPalette => changed |= self.palette.reset_all(),
                Request::Query(target) => self.color_report(target, terminator),
                // Special colours are parsed and ignored.
                Request::Set(Target::Special(_), _)
                | Request::Reset(Target::Special(_))
                | Request::ResetSpecial => {}
            }
        }
        if changed {
            self.events.push(Event::ColorsChanged);
        }
    }

    /// The colour a query for `target` reports (xterm's `colorForXterm`):
    /// the cursor colour falls back to the foreground; special and the
    /// other dynamic colours have none.
    fn color_for_query(&self, target: Target) -> Option<Rgb> {
        match target {
            Target::Palette(i) => Some(self.palette.color(i)),
            Target::Dynamic(Dynamic::Foreground) => self.palette.foreground(),
            Target::Dynamic(Dynamic::Background) => self.palette.background(),
            Target::Dynamic(Dynamic::Cursor) => {
                self.palette.cursor().or_else(|| self.palette.foreground())
            }
            Target::Dynamic(_) | Target::Special(_) => None,
        }
    }

    /// Write the reply to a query, if it has one.
    fn color_report(&mut self, target: Target, terminator: Terminator) {
        let Some(rgb) = self.color_for_query(target) else {
            return;
        };
        let number = match target {
            Target::Palette(i) => format!("4;{i}"),
            Target::Dynamic(d @ (Dynamic::Foreground | Dynamic::Background | Dynamic::Cursor)) => {
                format!("{}", d as u16)
            }
            _ => return,
        };
        self.pty_out
            .extend_from_slice(format!("\x1b]{number};{}", rgb.encode_rgb16()).as_bytes());
        self.pty_out.extend_from_slice(terminator.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);

    fn specials() -> [Special; 5] {
        [
            Special::Bold,
            Special::Underline,
            Special::Blink,
            Special::Reverse,
            Special::Italic,
        ]
    }

    const DYNAMICS: [Dynamic; 10] = [
        Dynamic::Foreground,
        Dynamic::Background,
        Dynamic::Cursor,
        Dynamic::PointerForeground,
        Dynamic::PointerBackground,
        Dynamic::TektronixForeground,
        Dynamic::TektronixBackground,
        Dynamic::HighlightBackground,
        Dynamic::TektronixCursor,
        Dynamic::HighlightForeground,
    ];

    // Ghostty: osc/parsers/color.zig "OSC 4: empty param". Dropped: Ghostty
    // checks that a parser without an allocator returns no command; here
    // the sequence is a colour OSC with no requests, which does nothing.
    #[test]
    fn osc_4_empty_param() {
        assert_eq!(parse_payload(b"4;;"), Some((4, vec![])));
    }

    // Ghostty: osc/parsers/color.zig "OSC color indexes reject digit
    // separators".
    #[test]
    fn osc_color_indexes_reject_digit_separators() {
        for op in [4, 5] {
            // Invalid indexes stop get and set requests at the valid prefix.
            assert_eq!(parse(op, b"1;red;0_3;blue;2;green").len(), 1, "OSC {op}");
        }
        for op in [104, 105] {
            // Invalid indexes are skipped in reset requests.
            assert_eq!(parse(op, b"1;0_3;2").len(), 2, "OSC {op}");
        }
    }

    // Ghostty: osc/parsers/color.zig "OSC 4:".
    #[test]
    fn osc_4() {
        // Every palette index (Ghostty's loop stops at 254; this takes 255).
        for idx in 0..=255u8 {
            // printf '\e]4;0;red\\'
            assert_eq!(
                parse(4, format!("{idx};red").as_bytes()),
                vec![Request::Set(Target::Palette(idx), RED)]
            );
            // printf '\e]4;0;?\\'
            assert_eq!(
                parse(4, format!("{idx};?").as_bytes()),
                vec![Request::Query(Target::Palette(idx))]
            );
            // Trailing invalid data produces results up to that point.
            assert_eq!(
                parse(4, format!("{idx};red;").as_bytes()),
                vec![Request::Set(Target::Palette(idx), RED)]
            );
            // Whitespace does not work in xterm; Ghostty allows it because
            // Kitty does.
            assert_eq!(
                parse(4, format!("{idx};red ").as_bytes()),
                vec![Request::Set(Target::Palette(idx), RED)]
            );
        }
        // Every special colour, by adding 256.
        for (i, special) in specials().into_iter().enumerate() {
            assert_eq!(
                parse(4, format!("{};red", 256 + i).as_bytes()),
                vec![Request::Set(Target::Special(special), RED)]
            );
        }
        // Past the last special colour nothing is requested.
        assert_eq!(parse(4, b"261;red"), vec![]);
        assert_eq!(parse(4, b"512;red"), vec![]);
    }

    // Ghostty: osc/parsers/color.zig "OSC 5:".
    #[test]
    fn osc_5() {
        for (i, special) in specials().into_iter().enumerate() {
            assert_eq!(
                parse(5, format!("{i};red").as_bytes()),
                vec![Request::Set(Target::Special(special), RED)]
            );
        }
        assert_eq!(parse(5, b"5;red"), vec![]);
        assert_eq!(parse(5, b"256;red"), vec![]);
    }

    // Ghostty: osc/parsers/color.zig "OSC 4: multiple requests".
    #[test]
    fn osc_4_multiple_requests() {
        assert_eq!(
            parse(4, b"0;red;1;blue"),
            vec![
                Request::Set(Target::Palette(0), RED),
                Request::Set(Target::Palette(1), BLUE),
            ]
        );
        // Requests with the same index both come out; the later one wins
        // when they are applied.
        assert_eq!(
            parse(4, b"0;red;0;blue"),
            vec![
                Request::Set(Target::Palette(0), RED),
                Request::Set(Target::Palette(0), BLUE),
            ]
        );
    }

    // Ghostty: osc/parsers/color.zig "OSC 104:".
    #[test]
    fn osc_104() {
        for idx in 0..=255u8 {
            assert_eq!(
                parse(104, idx.to_string().as_bytes()),
                vec![Request::Reset(Target::Palette(idx))]
            );
        }
        for (i, special) in specials().into_iter().enumerate() {
            assert_eq!(
                parse(104, (256 + i).to_string().as_bytes()),
                vec![Request::Reset(Target::Special(special))]
            );
        }
    }

    // Ghostty: osc/parsers/color.zig "OSC 104: empty index".
    #[test]
    fn osc_104_empty_index() {
        assert_eq!(
            parse(104, b"0;;1"),
            vec![
                Request::Reset(Target::Palette(0)),
                Request::Reset(Target::Palette(1)),
            ]
        );
    }

    // Ghostty: osc/parsers/color.zig "OSC 104: invalid index".
    #[test]
    fn osc_104_invalid_index() {
        assert_eq!(
            parse(104, b"ffff;1"),
            vec![Request::Reset(Target::Palette(1))]
        );
    }

    // Ghostty's loop also resets everything when every index is invalid.
    #[test]
    fn osc_104_only_invalid_indexes_resets_all() {
        assert_eq!(parse(104, b"ffff"), vec![Request::ResetPalette]);
        assert_eq!(parse(105, b"9;x"), vec![Request::ResetSpecial]);
    }

    // Ghostty: osc/parsers/color.zig "OSC 104: reset all".
    #[test]
    fn osc_104_reset_all() {
        assert_eq!(parse(104, b""), vec![Request::ResetPalette]);
    }

    // Ghostty: osc/parsers/color.zig "OSC 105: reset all".
    #[test]
    fn osc_105_reset_all() {
        assert_eq!(parse(105, b""), vec![Request::ResetSpecial]);
    }

    // Ghostty: osc/parsers/color.zig "OSC 10: OSC 11: ... OSC 19: dynamic".
    #[test]
    fn osc_10_to_19_dynamic() {
        for color in DYNAMICS {
            // printf '\e]10;red\e\\'
            assert_eq!(
                parse(color as u16, b"red"),
                vec![Request::Set(Target::Dynamic(color), RED)]
            );
        }
    }

    // Ghostty: osc/parsers/color.zig "OSC 10: OSC 11: ... OSC 19: dynamic
    // multiple".
    #[test]
    fn osc_10_to_19_dynamic_multiple() {
        // printf '\e]11;red;blue\e\\': each value takes the next colour.
        assert_eq!(
            parse(11, b"red;blue"),
            vec![
                Request::Set(Target::Dynamic(Dynamic::Background), RED),
                Request::Set(Target::Dynamic(Dynamic::Cursor), BLUE),
            ]
        );
        // Past OSC 19's colour the extra values are dropped.
        assert_eq!(parse(19, b"red;blue").len(), 1);
        // A bad value stops the list; the values before it stay.
        assert_eq!(
            parse(10, b"red;nosuchcolour;blue"),
            vec![Request::Set(Target::Dynamic(Dynamic::Foreground), RED)]
        );
        assert_eq!(
            parse(10, b"?;red;?"),
            vec![
                Request::Query(Target::Dynamic(Dynamic::Foreground)),
                Request::Set(Target::Dynamic(Dynamic::Background), RED),
                Request::Query(Target::Dynamic(Dynamic::Cursor)),
            ]
        );
    }

    // Ghostty: osc/parsers/color.zig "OSC 110: OSC 111: ... OSC 119: reset
    // dynamic".
    #[test]
    fn osc_110_to_119_reset_dynamic() {
        for color in DYNAMICS {
            let op = 100 + color as u16;
            // printf '\e]110\e\\'
            assert_eq!(parse(op, b""), vec![Request::Reset(Target::Dynamic(color))]);
            // xterm allows a trailing semicolon.
            assert_eq!(
                parse(op, b";"),
                vec![Request::Reset(Target::Dynamic(color))]
            );
            // xterm does not allow whitespace.
            assert_eq!(parse(op, b" "), vec![]);
        }
    }

    // Ghostty: Parser.zig "osc: 112 incomplete sequence".
    #[test]
    fn parser_osc_112_incomplete_sequence() {
        // ESC ] 1 1 2 BEL
        let (op, requests) = parse_payload(b"112").expect("a colour operation");
        assert_eq!(Terminator::from_byte(0x07), Terminator::Bel);
        assert_eq!(op, 112);
        assert_eq!(
            requests,
            vec![Request::Reset(Target::Dynamic(Dynamic::Cursor))]
        );
    }

    // Ghostty: Parser.zig "osc: 104 empty".
    #[test]
    fn parser_osc_104_empty() {
        let (op, requests) = parse_payload(b"104").expect("a colour operation");
        assert_eq!(Terminator::from_byte(0x07), Terminator::Bel);
        assert_eq!(op, 104);
        assert_eq!(requests, vec![Request::ResetPalette]);
    }

    // Ghostty: Parser.zig "osc: 105 empty".
    #[test]
    fn parser_osc_105_empty() {
        let (op, _) = parse_payload(b"105").expect("a colour operation");
        assert_eq!(op, 105);
    }

    #[test]
    fn terminator_follows_the_last_byte() {
        // osc.zig Terminator.init: BEL gets BEL, anything else gets ST.
        assert_eq!(Terminator::from_byte(0x07), Terminator::Bel);
        assert_eq!(Terminator::from_byte(0x1B), Terminator::St);
        assert_eq!(Terminator::from_byte(0x9C), Terminator::St);
        assert_eq!(Terminator::Bel.as_bytes(), b"\x07");
        assert_eq!(Terminator::St.as_bytes(), b"\x1b\\");
    }

    #[test]
    fn only_the_colour_operations_are_taken() {
        for p in [
            "4;1;?", "5;0;?", "10;?", "19;?", "104", "105", "110;", "119",
        ] {
            assert!(parse_payload(p.as_bytes()).is_some(), "{p}");
        }
        // Other numbers, leading zeros and trailing junk are not colour
        // operations (Ghostty's OSC number state machine rejects them).
        for p in [
            "", "0;t", "1;x", "2;t", "9;x", "20", "21;x", "04;1;?", "4x;1;?", "104x", "1040",
            "120", "100",
        ] {
            assert!(parse_payload(p.as_bytes()).is_none(), "{p}");
        }
        // "4" with no data is an operation with no requests.
        assert_eq!(parse_payload(b"4"), Some((4, vec![])));
    }
}
