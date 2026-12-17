// Ported from Ghostty (MIT), src/terminal/osc.zig and
// src/terminal/osc/parsers/*.zig at vt-1.0.2.

//! Ghostty's OSC parser tests, against `kimbo_vt::osc::Parser`.
//!
//! Ghostty's parser fills a `Command` union; kimbo-vt's returns a
//! `Command` enum borrowing from the parser. The tests feed the same bytes
//! and check the same fields. Ghostty's `p.end(null)` reads as ST, as does
//! kimbo-vt's.

use kimbo_vt::osc::{
    Click, ClickEvents, Command, KittyColorKey, KittyColorRequest, KittySpecial, Parser,
    ProgressState, PromptOption, Redraw, SemanticAction, SemanticPrompt, Terminator, MAX_BUF,
};
use kimbo_vt::Rgb;

const CAN: u8 = 0x18;
const SUB: u8 = 0x1A;
const BEL: u8 = 0x07;
const ESC: u8 = 0x1B;

/// Feed `input` byte by byte, end with `term`, hand the command to `f`.
fn parse<R>(input: &[u8], term: Option<u8>, f: impl FnOnce(Option<Command<'_>>) -> R) -> R {
    let mut p = Parser::new();
    for &b in input {
        p.next(b);
    }
    f(p.end(term))
}

fn is_none(input: &[u8], term: Option<u8>) -> bool {
    parse(input, term, |c| c.is_none())
}

fn title(input: &[u8]) -> Option<Vec<u8>> {
    parse(input, None, |c| match c {
        Some(Command::ChangeWindowTitle(t)) => Some(t.to_vec()),
        _ => None,
    })
}

fn semantic(input: &[u8]) -> Option<(SemanticAction, Vec<u8>)> {
    parse(input, None, |c| match c {
        Some(Command::SemanticPrompt(sp)) => Some((sp.action, sp.options.to_vec())),
        _ => None,
    })
}

fn sp(options: &[u8]) -> SemanticPrompt<'_> {
    SemanticPrompt {
        action: SemanticAction::FreshLineNewPrompt,
        options,
    }
}

fn notification_body(input: &[u8]) -> Option<Vec<u8>> {
    parse(input, None, |c| match c {
        Some(Command::ShowDesktopNotification { title, body }) => {
            assert_eq!(title, b"");
            Some(body.to_vec())
        }
        _ => None,
    })
}

// --- osc.zig ---

// Ghostty: osc.zig "Parser end with CAN or SUB cancels the command".
#[test]
fn parser_end_with_can_or_sub_cancels() {
    let mut p = Parser::new();
    p.next_slice(b"2;title");
    assert!(p.end(Some(CAN)).is_none());
    p.reset();
    p.next_slice(b"52;c;Zm9v");
    assert!(p.end(Some(SUB)).is_none());
    p.reset();
    p.next_slice(b"2;title");
    assert_eq!(p.end(Some(BEL)), Some(Command::ChangeWindowTitle(b"title")));
}

// Ghostty: osc.zig "Parser allocating captures have a hard limit".
#[test]
fn parser_allocating_captures_have_a_hard_limit() {
    let limit = MAX_BUF + 1;
    for prefix in [&b"52;"[..], b"66;", b"72;", b"99;", b"5522;"] {
        let mut p = Parser::with_max_allocating_bytes(limit);
        for &b in prefix {
            p.next(b);
        }
        for _ in 0..limit {
            p.next(b'a');
        }
        assert!(!p.is_invalid());
        assert_eq!(p.captured().len(), limit);
        assert_eq!(p.capture_capacity(), limit);
        p.next(b'a');
        assert!(p.is_invalid());
        assert_eq!(p.captured().len(), limit);
        assert_eq!(p.capture_capacity(), limit);
    }
}

// Ghostty: osc.zig "Parser nextSlice allocating captures have a hard limit".
#[test]
fn parser_next_slice_allocating_captures_have_a_hard_limit() {
    let limit = MAX_BUF + 1;
    let mut p = Parser::with_max_allocating_bytes(limit);
    p.next_slice(b"52;");
    p.next_slice(&vec![b'a'; limit]);
    assert!(!p.is_invalid());
    assert_eq!(p.captured().len(), limit);
    assert_eq!(p.capture_capacity(), limit);
    p.next_slice(b"a");
    assert!(p.is_invalid());
    assert_eq!(p.captured().len(), limit);
    assert_eq!(p.capture_capacity(), limit);
    assert!(p.end(None).is_none());
}

// Ghostty: osc.zig "Parser nextSlice overflowing slice is truncated at the limit".
#[test]
fn parser_next_slice_overflow_truncated_at_limit() {
    let mut p = Parser::with_max_allocating_bytes(4);
    p.next_slice(b"52;abcdef");
    assert!(p.is_invalid());
    assert_eq!(p.captured(), b"abcd");
    assert_eq!(p.capture_capacity(), 4);
    assert!(p.end(None).is_none());
}

// Ghostty: osc.zig "Parser nextSlice matches per-byte parsing".
#[test]
fn parser_next_slice_matches_per_byte() {
    let input = b"52;c;aGVsbG8=";
    for split in 0..=input.len() {
        let mut p = Parser::new();
        p.next_slice(&input[..split]);
        p.next_slice(&input[split..]);
        assert_eq!(
            p.end(None),
            Some(Command::ClipboardContents {
                kind: b'c',
                data: b"aGVsbG8=",
                terminator: Terminator::St
            }),
            "split at {split}"
        );
    }
}

// Ghostty: osc.zig "Parser allocating capture limit includes parser-added bytes".
#[test]
fn parser_allocating_limit_includes_parser_added_bytes() {
    let mut p = Parser::with_max_allocating_bytes(4);
    p.next_slice(b"52;abcd");
    assert_eq!(p.captured().len(), 4);
    assert_eq!(p.capture_capacity(), 4);
    // Ghostty appends a NUL for the command, which overflows: no command.
    assert!(p.end(None).is_none());
}

/// A cancelled OSC never dispatches, whatever the command and wherever the
/// cancel lands (the carried requirement).
#[test]
fn cancel_anywhere_dispatches_nothing() {
    for input in [
        &b"0;title"[..],
        b"7;file:///tmp",
        b"8;;http://x",
        b"52;c;Zm9v",
        b"133;A",
        b"10;?",
        b"1",
        b"",
    ] {
        for split in 0..=input.len() {
            for cancel in [CAN, SUB] {
                assert!(
                    is_none(&input[..split], Some(cancel)),
                    "{:?} cancelled after {split} bytes",
                    String::from_utf8_lossy(input)
                );
            }
        }
    }
}

/// Unknown numbers and malformed prefixes are dropped, as are OSC 1337
/// keys Kimbo does not handle (inline images are handled: see
/// `osc1337_inline_images`).
#[test]
fn unknown_and_unhandled_numbers_dispatch_nothing() {
    for input in [
        &b"3;foo"[..],
        b"6;foo",
        b"30;x",
        b"1234;x",
        b"12345;x",
        b"a;b",
        b";",
        b"1337;SetMark",
        b"1337;file=inline=1:AAAA",
        b"55;x",
        b"750;x",
    ] {
        assert!(
            is_none(input, Some(BEL)),
            "{}",
            String::from_utf8_lossy(input)
        );
    }
}

/// A large payload is not kept once the sequence is over.
#[test]
fn reset_frees_a_large_capture() {
    let mut p = Parser::new();
    p.next_slice(b"52;c;");
    p.next_slice(&vec![b'A'; 1 << 20]);
    assert!(p.memory_bytes() >= 1 << 20);
    assert!(p.end(None).is_some());
    p.reset();
    assert!(p.memory_bytes() <= 4096);
}

// --- change_window_title.zig, change_window_icon.zig ---

// Ghostty: change_window_title.zig "OSC 0: change_window_title".
#[test]
fn osc0_change_window_title() {
    assert_eq!(title(b"0;ab").as_deref(), Some(&b"ab"[..]));
}

// Ghostty: change_window_title.zig "OSC 0: longer than buffer".
#[test]
fn osc0_longer_than_buffer() {
    let mut input = b"0;".to_vec();
    input.resize(2 + MAX_BUF + 2, b'a');
    assert!(is_none(&input, None));
}

// Ghostty: change_window_title.zig "OSC 0: one shorter than buffer length".
#[test]
fn osc0_one_shorter_than_buffer() {
    let mut input = b"0;".to_vec();
    input.resize(2 + MAX_BUF - 1, b'a');
    assert_eq!(title(&input).map(|t| t.len()), Some(MAX_BUF - 1));
}

// Ghostty: change_window_title.zig "OSC 0: exactly at buffer length".
#[test]
fn osc0_exactly_at_buffer() {
    let mut input = b"0;".to_vec();
    input.resize(2 + MAX_BUF, b'a');
    assert!(is_none(&input, None));
}

// Ghostty: change_window_title.zig "OSC 2: change_window_title with 2".
#[test]
fn osc2_change_window_title() {
    assert_eq!(title(b"2;ab").as_deref(), Some(&b"ab"[..]));
}

// Ghostty: change_window_title.zig "OSC 2: change_window_title with utf8".
#[test]
fn osc2_change_window_title_utf8() {
    let t = "\u{2014} \u{2010}";
    let input = format!("2;{t}");
    assert_eq!(title(input.as_bytes()).as_deref(), Some(t.as_bytes()));
}

// Ghostty: change_window_title.zig "OSC 2: change_window_title empty".
#[test]
fn osc2_change_window_title_empty() {
    assert_eq!(title(b"2;").as_deref(), Some(&b""[..]));
}

// Ghostty: change_window_icon.zig "OSC 1: change_window_icon".
#[test]
fn osc1_change_window_icon() {
    parse(b"1;ab", None, |c| {
        assert_eq!(c, Some(Command::ChangeWindowIcon(b"ab")));
    });
}

// --- report_pwd.zig ---

// Ghostty: report_pwd.zig "OSC 7: report pwd".
#[test]
fn osc7_report_pwd() {
    parse(b"7;file:///tmp/example", None, |c| {
        assert_eq!(c, Some(Command::ReportPwd(b"file:///tmp/example")));
    });
}

// Ghostty: report_pwd.zig "OSC 7: report pwd empty".
#[test]
fn osc7_report_pwd_empty() {
    parse(b"7;", None, |c| {
        assert_eq!(c, Some(Command::ReportPwd(b"")))
    });
}

// --- hyperlink.zig ---

fn link(input: &[u8]) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    parse(input, Some(ESC), |c| match c {
        Some(Command::HyperlinkStart { id, uri }) => Some((id.map(<[u8]>::to_vec), uri.to_vec())),
        _ => None,
    })
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink".
#[test]
fn osc8_hyperlink() {
    assert_eq!(
        link(b"8;;http://example.com"),
        Some((None, b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with id set".
#[test]
fn osc8_hyperlink_with_id() {
    assert_eq!(
        link(b"8;id=foo;http://example.com"),
        Some((Some(b"foo".to_vec()), b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with empty id".
#[test]
fn osc8_hyperlink_empty_id() {
    assert_eq!(
        link(b"8;id=;http://example.com"),
        Some((None, b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with incomplete key".
#[test]
fn osc8_hyperlink_incomplete_key() {
    assert_eq!(
        link(b"8;id;http://example.com"),
        Some((None, b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with empty key".
#[test]
fn osc8_hyperlink_empty_key() {
    assert_eq!(
        link(b"8;=value;http://example.com"),
        Some((None, b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with empty key and id".
#[test]
fn osc8_hyperlink_empty_key_and_id() {
    assert_eq!(
        link(b"8;=value:id=foo;http://example.com"),
        Some((Some(b"foo".to_vec()), b"http://example.com".to_vec()))
    );
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink with empty uri".
#[test]
fn osc8_hyperlink_empty_uri() {
    assert!(is_none(b"8;id=foo;", Some(ESC)));
}

// Ghostty: hyperlink.zig "OSC 8: hyperlink end".
#[test]
fn osc8_hyperlink_end() {
    parse(b"8;;", Some(ESC), |c| {
        assert_eq!(c, Some(Command::HyperlinkEnd))
    });
}

// --- clipboard_operation.zig ---

fn clip(input: &[u8], term: Option<u8>) -> Option<(u8, Vec<u8>, Terminator)> {
    parse(input, term, |c| match c {
        Some(Command::ClipboardContents {
            kind,
            data,
            terminator,
        }) => Some((kind, data.to_vec(), terminator)),
        _ => None,
    })
}

// Ghostty: clipboard_operation.zig "OSC 52: get/set clipboard".
#[test]
fn osc52_get_set() {
    assert_eq!(
        clip(b"52;s;?", None),
        Some((b's', b"?".to_vec(), Terminator::St))
    );
}

// Ghostty: clipboard_operation.zig "OSC 52: get clipboard with BEL terminator".
#[test]
fn osc52_get_bel() {
    assert_eq!(
        clip(b"52;c;?", Some(BEL)).map(|c| c.2),
        Some(Terminator::Bel)
    );
}

// Ghostty: clipboard_operation.zig "OSC 52: get/set clipboard (optional parameter)".
#[test]
fn osc52_optional_parameter() {
    assert_eq!(
        clip(b"52;;?", None),
        Some((b'c', b"?".to_vec(), Terminator::St))
    );
}

// Ghostty: clipboard_operation.zig "OSC 52: get/set clipboard with allocator".
#[test]
fn osc52_with_allocator() {
    assert_eq!(
        clip(b"52;s;?", None),
        Some((b's', b"?".to_vec(), Terminator::St))
    );
}

// Ghostty: clipboard_operation.zig "OSC 52: clear clipboard".
#[test]
fn osc52_clear() {
    assert_eq!(
        clip(b"52;;", None),
        Some((b'c', b"".to_vec(), Terminator::St))
    );
}

/// OSC 52 payloads may be far larger than a fixed OSC: 1 MiB passes.
#[test]
fn osc52_large_payload() {
    let mut input = b"52;c;".to_vec();
    input.resize(5 + (1 << 20), b'A');
    assert_eq!(clip(&input, Some(BEL)).map(|c| c.1.len()), Some(1 << 20));
}

// --- mouse_shape.zig, rxvt_extension.zig ---

// Ghostty: mouse_shape.zig "OSC 22: pointer cursor".
#[test]
fn osc22_pointer() {
    parse(b"22;pointer", None, |c| {
        assert_eq!(c, Some(Command::MouseShape(b"pointer")));
    });
}

// Ghostty: rxvt_extension.zig "OSC: OSC 777 show desktop notification with title".
#[test]
fn osc777_notification() {
    parse(b"777;notify;Title;Body", Some(ESC), |c| {
        assert_eq!(
            c,
            Some(Command::ShowDesktopNotification {
                title: b"Title",
                body: b"Body"
            })
        );
    });
}

// --- iterm2.zig ---

// Ghostty: iterm2.zig "OSC: 1337: test valid unimplemented key with no value".
// Ghostty: iterm2.zig "OSC: 1337: test valid unimplemented key with empty value".
// Ghostty: iterm2.zig "OSC: 1337: test valid unimplemented key with non-empty value".
// Ghostty: iterm2.zig "OSC: 1337: test valid key with lower case and with no value".
// Ghostty: iterm2.zig "OSC: 1337: test valid key with lower case and with empty value".
// Ghostty: iterm2.zig "OSC: 1337: test valid key with lower case and with non-empty value".
// Ghostty: iterm2.zig "OSC: 1337: test invalid key with no value".
// Ghostty: iterm2.zig "OSC: 1337: test invalid key with empty value".
// Ghostty: iterm2.zig "OSC: 1337: test invalid key with non-empty value".
// Ghostty: iterm2.zig "OSC: 1337: test Copy with no value".
// Ghostty: iterm2.zig "OSC: 1337: test Copy with empty value".
// Ghostty: iterm2.zig "OSC: 1337: test Copy with only prefix colon".
// Ghostty: iterm2.zig "OSC: 1337: test Copy with question mark".
// Ghostty: iterm2.zig "OSC: 1337: test Copy with non-empty value that is valid base64 but not prefixed with a colon".
// Ghostty: iterm2.zig "OSC: 1337: test CurrentDir with no value".
// Ghostty: iterm2.zig "OSC: 1337: test CurrentDir with empty value".
#[test]
fn osc1337_not_commands() {
    for input in [
        &b"1337;SetBadgeFormat"[..],
        b"1337;SetBadgeFormat=",
        b"1337;SetBadgeFormat=abc123",
        b"1337;setbadgeformat",
        b"1337;setbadgeformat=",
        b"1337;setbadgeformat=abc123",
        b"1337;BobrKurwa",
        b"1337;BobrKurwa=",
        b"1337;BobrKurwa=abc123",
        b"1337;Copy",
        b"1337;Copy=",
        b"1337;Copy=:",
        b"1337;Copy=:?",
        b"1337;Copy=YWJjMTIz",
        b"1337;CurrentDir",
        b"1337;CurrentDir=",
    ] {
        assert!(
            is_none(input, Some(ESC)),
            "{}",
            String::from_utf8_lossy(input)
        );
    }
}

/// Kimbo's own: the OSC 1337 inline image keys.
#[test]
fn osc1337_inline_images() {
    use kimbo_vt::osc::ImagePart;
    let image = |input: &[u8]| {
        parse(input, Some(BEL), |c| match c {
            Some(Command::InlineImage {
                part,
                args,
                data,
                too_large,
            }) => Some((part, args.to_vec(), data.to_vec(), too_large)),
            _ => None,
        })
    };
    assert_eq!(
        image(b"1337;File=inline=1:AAAA"),
        Some((
            ImagePart::File,
            b"inline=1".to_vec(),
            b"AAAA".to_vec(),
            false
        ))
    );
    assert_eq!(
        image(b"1337;MultipartFile=inline=1;size=3"),
        Some((
            ImagePart::MultipartFile,
            b"inline=1;size=3".to_vec(),
            vec![],
            false
        ))
    );
    assert_eq!(
        image(b"1337;FilePart=QUJD"),
        Some((ImagePart::FilePart, vec![], b"QUJD".to_vec(), false))
    );
    assert_eq!(
        image(b"1337;FileEnd"),
        Some((ImagePart::FileEnd, vec![], vec![], false))
    );
    // Past MAX_BUF the capture grows for an image only.
    let mut big = b"1337;File=inline=1:".to_vec();
    big.extend(std::iter::repeat_n(b'A', 3 * MAX_BUF));
    assert_eq!(image(&big).map(|i| i.2.len()), Some(3 * MAX_BUF));
    let mut other = b"1337;SetBadgeFormat=".to_vec();
    other.extend(std::iter::repeat_n(b'A', 3 * MAX_BUF));
    assert!(is_none(&other, Some(BEL)));
}

/// An image past MAX_IMAGE_OSC keeps only its arguments and stops growing
/// at the limit.
#[test]
fn osc1337_image_past_the_limit_is_too_large() {
    let mut p = Parser::new();
    p.next_slice(b"1337;File=name=eA==;inline=1:");
    let chunk = vec![b'A'; 1 << 20];
    for _ in 0..16 {
        p.next_slice(&chunk);
        assert!(p.memory_bytes() <= kimbo_vt::osc::MAX_IMAGE_OSC + 64);
    }
    assert!(p.memory_bytes() <= 4096, "freed once too large");
    match p.end(Some(BEL)) {
        Some(Command::InlineImage {
            args,
            data,
            too_large,
            ..
        }) => {
            assert_eq!(args, b"name=eA==;inline=1");
            assert!(data.is_empty());
            assert!(too_large);
        }
        other => panic!("{other:?}"),
    }
}

/// A `FilePart` past MAX_IMAGE_OSC reports no data at all.
#[test]
fn osc1337_file_part_past_the_limit_has_no_data() {
    let mut p = Parser::new();
    p.next_slice(b"1337;FilePart=");
    p.next_slice(&vec![b'A'; kimbo_vt::osc::MAX_IMAGE_OSC + 1]);
    match p.end(Some(BEL)) {
        Some(Command::InlineImage {
            data, too_large, ..
        }) => {
            assert!(data.is_empty(), "{} bytes", data.len());
            assert!(too_large);
        }
        other => panic!("{other:?}"),
    }
}

// Ghostty: iterm2.zig "OSC: 1337: test Copy with non-empty value that is valid base64".
#[test]
fn osc1337_copy() {
    assert_eq!(
        clip(b"1337;Copy=:YWJjMTIz", Some(ESC)).map(|c| (c.0, c.1)),
        Some((b'c', b"YWJjMTIz".to_vec()))
    );
}

// Ghostty: iterm2.zig "OSC: 1337: test CurrentDir with non-empty value".
#[test]
fn osc1337_current_dir() {
    parse(b"1337;CurrentDir=abc123", Some(ESC), |c| {
        assert_eq!(c, Some(Command::ReportPwd(b"abc123")));
    });
}

// --- osc9.zig ---

// Ghostty: osc9.zig "OSC 9: numeric fields reject digit separators".
#[test]
fn osc9_numeric_fields_reject_separators() {
    parse(b"9;1;4_2", None, |c| {
        assert_eq!(c, Some(Command::ConEmuSleep { duration_ms: 100 }));
    });
    parse(b"9;4;1;4_2", None, |c| match c {
        Some(Command::ConEmuProgressReport(r)) => assert_eq!(r.progress, None),
        other => panic!("{other:?}"),
    });
}

#[test]
fn osc9_notifications() {
    let cases: &[(&[u8], &[u8])] = &[
        // Ghostty: osc9.zig "OSC 9: show desktop notification".
        (b"9;Hello world", b"Hello world"),
        // Ghostty: osc9.zig "OSC 9: show single character desktop notification".
        (b"9;H", b"H"),
        // Ghostty: osc9.zig "OSC 9;1: conemu sleep -> desktop notification 1".
        (b"9;1", b"1"),
        // Ghostty: osc9.zig "OSC 9;1: conemu sleep -> desktop notification 2".
        (b"9;1a", b"1a"),
        // Ghostty: osc9.zig "OSC 9;2: ConEmu message box invalid input".
        // Ghostty: osc9.zig "OSC 9;2: message box -> desktop notification 1".
        (b"9;2", b"2"),
        // Ghostty: osc9.zig "OSC 9;2: message box -> desktop notification 2".
        (b"9;2a", b"2a"),
        // Ghostty: osc9.zig "OSC 9;3: change tab title -> desktop notification 1".
        (b"9;3", b"3"),
        // Ghostty: osc9.zig "OSC 9;3: message box -> desktop notification 2".
        (b"9;3a", b"3a"),
        // Ghostty: osc9.zig "OSC 9;4: progress -> desktop notification 1".
        (b"9;4", b"4"),
        // Ghostty: osc9.zig "OSC 9;4: progress -> desktop notification 2".
        (b"9;4;", b"4;"),
        // Ghostty: osc9.zig "OSC 9;4: progress -> desktop notification 3".
        (b"9;4;5", b"4;5"),
        // Ghostty: osc9.zig "OSC 9;4: progress -> desktop notification 4".
        (b"9;4;5a", b"4;5a"),
        // Ghostty: osc9.zig "OSC: 9;6: ConEmu guimacro 3 incomplete -> desktop notification".
        (b"9;6", b"6"),
        // Ghostty: osc9.zig "OSC: 9;7: ConEmu run process incomplete -> desktop notification".
        (b"9;7", b"7"),
        // Ghostty: osc9.zig "OSC: 9;8: ConEmu output environment variable incomplete -> desktop notification".
        (b"9;8", b"8"),
        // Ghostty: osc9.zig "OSC: 9;9: ConEmu set current working directory incomplete -> desktop notification".
        (b"9;9", b"9"),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 6".
        (b"9;10;4", b"10;4"),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 7".
        (b"9;10;", b"10;"),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 8".
        (b"9;10;abc", b"10;abc"),
        // Ghostty: osc9.zig "OSC: 9;11: ConEmu comment incomplete -> desktop notification".
        (b"9;11", b"11"),
    ];
    for &(input, body) in cases {
        assert_eq!(
            notification_body(input).as_deref(),
            Some(body),
            "{}",
            String::from_utf8_lossy(input)
        );
    }
}

#[test]
fn osc9_conemu() {
    use Command::*;
    let set = |p| {
        ConEmuProgressReport(kimbo_vt::osc::ProgressReport {
            state: ProgressState::Set,
            progress: p,
        })
    };
    let report =
        |state, progress| ConEmuProgressReport(kimbo_vt::osc::ProgressReport { state, progress });
    let cases: Vec<(&[u8], Command<'static>)> = vec![
        // Ghostty: osc9.zig "OSC 9;1: ConEmu sleep".
        (b"9;1;420", ConEmuSleep { duration_ms: 420 }),
        // Ghostty: osc9.zig "OSC 9;1: ConEmu sleep with no value default to 100ms".
        (b"9;1;", ConEmuSleep { duration_ms: 100 }),
        // Ghostty: osc9.zig "OSC 9;1: conemu sleep cannot exceed 10000ms".
        (b"9;1;12345", ConEmuSleep { duration_ms: 10000 }),
        // Ghostty: osc9.zig "OSC 9;1: conemu sleep invalid input".
        (b"9;1;foo", ConEmuSleep { duration_ms: 100 }),
        // Ghostty: osc9.zig "OSC 9;2: ConEmu message box".
        (b"9;2;hello world", ConEmuShowMessageBox(b"hello world")),
        // Ghostty: osc9.zig "OSC 9;2: ConEmu message box empty message".
        (b"9;2;", ConEmuShowMessageBox(b"")),
        // Ghostty: osc9.zig "OSC 9;2: ConEmu message box spaces only message".
        (b"9;2;   ", ConEmuShowMessageBox(b"   ")),
        // Ghostty: osc9.zig "OSC 9;3: ConEmu change tab title".
        (b"9;3;foo bar", ConEmuChangeTabTitle(Some(b"foo bar"))),
        // Ghostty: osc9.zig "OSC 9;3: ConEmu change tab title reset".
        (b"9;3;", ConEmuChangeTabTitle(None)),
        // Ghostty: osc9.zig "OSC 9;3: ConEmu change tab title spaces only".
        (b"9;3;   ", ConEmuChangeTabTitle(Some(b"   "))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress set".
        (b"9;4;1;100", set(Some(100))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress set overflow".
        (b"9;4;1;900", set(Some(100))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress set single digit".
        (b"9;4;1;9", set(Some(9))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress set double digit".
        (b"9;4;1;94", set(Some(94))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress set extra semicolon ignored".
        (b"9;4;1;100", set(Some(100))),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress remove with no progress".
        (b"9;4;0;", report(ProgressState::Remove, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress remove with double semicolon".
        (b"9;4;0;;", report(ProgressState::Remove, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress remove ignores progress".
        (b"9;4;0;100", report(ProgressState::Remove, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress remove extra semicolon".
        (b"9;4;0;100;", report(ProgressState::Remove, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress error".
        (b"9;4;2", report(ProgressState::Error, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress error with progress".
        (b"9;4;2;100", report(ProgressState::Error, Some(100))),
        // Ghostty: osc9.zig "OSC 9;4: progress pause".
        (b"9;4;4", report(ProgressState::Pause, None)),
        // Ghostty: osc9.zig "OSC 9;4: ConEmu progress pause with progress".
        (b"9;4;4;100", report(ProgressState::Pause, Some(100))),
        // Ghostty: osc9.zig "OSC 9;5: ConEmu wait input".
        (b"9;5", ConEmuWaitInput),
        // Ghostty: osc9.zig "OSC 9;5: ConEmu wait ignores trailing characters".
        (b"9;5;foo", ConEmuWaitInput),
        // Ghostty: osc9.zig "OSC 9;6: ConEmu guimacro 1".
        (b"9;6;a", ConEmuGuiMacro(b"a")),
        // Ghostty: osc9.zig "OSC: 9;6: ConEmu guimacro 2".
        (b"9;6;ab", ConEmuGuiMacro(b"ab")),
        // Ghostty: osc9.zig "OSC: 9;7: ConEmu run process 1".
        (b"9;7;ab", ConEmuRunProcess(b"ab")),
        // Ghostty: osc9.zig "OSC: 9;7: ConEmu run process 2".
        (b"9;7;", ConEmuRunProcess(b"")),
        // Ghostty: osc9.zig "OSC: 9;8: ConEmu output environment variable 1".
        (b"9;8;ab", ConEmuOutputEnvironmentVariable(b"ab")),
        // Ghostty: osc9.zig "OSC: 9;8: ConEmu output environment variable 2".
        (b"9;8;", ConEmuOutputEnvironmentVariable(b"")),
        // Ghostty: osc9.zig "OSC: 9;9: ConEmu set current working directory".
        (b"9;9;ab", ReportPwd(b"ab")),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 1".
        (
            b"9;10",
            ConEmuXtermEmulation {
                keyboard: Some(true),
                output: Some(true),
            },
        ),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 2".
        (
            b"9;10;0",
            ConEmuXtermEmulation {
                keyboard: Some(false),
                output: Some(false),
            },
        ),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 3".
        (
            b"9;10;1",
            ConEmuXtermEmulation {
                keyboard: Some(true),
                output: Some(true),
            },
        ),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 4".
        (
            b"9;10;2",
            ConEmuXtermEmulation {
                keyboard: None,
                output: Some(false),
            },
        ),
        // Ghostty: osc9.zig "OSC: 9;10: ConEmu xterm keyboard and output emulation 5".
        (
            b"9;10;3",
            ConEmuXtermEmulation {
                keyboard: None,
                output: Some(true),
            },
        ),
        // Ghostty: osc9.zig "OSC: 9;11: ConEmu comment".
        (b"9;11;ab", ConEmuComment(b"ab")),
        // Ghostty: osc9.zig "OSC: 9;12: ConEmu mark prompt start 1".
        (
            b"9;12",
            SemanticPrompt(kimbo_vt::osc::SemanticPrompt::new(
                SemanticAction::FreshLineNewPrompt,
            )),
        ),
        // Ghostty: osc9.zig "OSC: 9;12: ConEmu mark prompt start 2".
        (
            b"9;12;abc",
            SemanticPrompt(kimbo_vt::osc::SemanticPrompt::new(
                SemanticAction::FreshLineNewPrompt,
            )),
        ),
    ];
    for (input, want) in cases {
        parse(input, None, |c| {
            assert_eq!(c, Some(want), "{}", String::from_utf8_lossy(input));
        });
    }
}

// --- semantic_prompt.zig ---

#[test]
fn osc133_actions() {
    use SemanticAction::*;
    type Case<'a> = (&'a [u8], Option<(SemanticAction, &'a [u8])>);
    let cases: &[Case] = &[
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output".
        (b"133;C", Some((EndInputStartOutput, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output extra contents".
        (b"133;Cextra", None),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with options".
        (b"133;C;aid=foo", Some((EndInputStartOutput, b"aid=foo"))),
        // Ghostty: semantic_prompt.zig "OSC 133: fresh_line".
        (b"133;L", Some((FreshLine, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: fresh_line extra contents".
        (b"133;Lol", None),
        (b"133;L;aid=foo", None),
        // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt".
        (b"133;A", Some((FreshLineNewPrompt, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with trailing ;".
        (b"133;A;", Some((FreshLineNewPrompt, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: prompt_start".
        (b"133;P", Some((PromptStart, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: prompt_start extra contents".
        (b"133;Pextra", None),
        // Ghostty: semantic_prompt.zig "OSC 133: new_command".
        (b"133;N", Some((NewCommand, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: new_command extra contents".
        (b"133;Nextra", None),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input".
        (b"133;B", Some((EndPromptStartInput, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input extra contents".
        (b"133;Bextra", None),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input with options".
        (b"133;B;aid=foo", Some((EndPromptStartInput, b"aid=foo"))),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input_terminate_eol".
        (b"133;I", Some((EndPromptStartInputTerminateEol, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input_terminate_eol extra contents".
        (b"133;Iextra", None),
        // Ghostty: semantic_prompt.zig "OSC 133: end_prompt_start_input_terminate_eol with options".
        (
            b"133;I;aid=foo",
            Some((EndPromptStartInputTerminateEol, b"aid=foo")),
        ),
        // Ghostty: semantic_prompt.zig "OSC 133: end_command".
        (b"133;D", Some((EndCommand, b""))),
        // Ghostty: semantic_prompt.zig "OSC 133: end_command extra contents".
        (b"133;Dextra", None),
        (b"133;", None),
        (b"133;X", None),
    ];
    for &(input, want) in cases {
        assert_eq!(
            semantic(input),
            want.map(|(a, o)| (a, o.to_vec())),
            "{}",
            String::from_utf8_lossy(input)
        );
    }
}

/// Read one option from a parsed `133;` sequence.
fn opts<R>(input: &[u8], f: impl FnOnce(&SemanticPrompt<'_>) -> R) -> R {
    parse(input, None, |c| match c {
        Some(Command::SemanticPrompt(sp)) => f(&sp),
        other => panic!("{other:?}"),
    })
}

#[test]
fn osc133_options() {
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt".
    opts(b"133;A", |s| assert_eq!((s.aid(), s.click()), (None, None)));
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with aid".
    opts(b"133;A;aid=14", |s| assert_eq!(s.aid(), Some(&b"14"[..])));
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with '=' in aid".
    opts(b"133;A;aid=a=b", |s| assert_eq!(s.aid(), Some(&b"a=b"[..])));
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with cl=line".
    opts(b"133;A;cl=line", |s| {
        assert_eq!(s.click(), Some(Click::Line))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with cl=m".
    opts(b"133;A;cl=m", |s| {
        assert_eq!(s.click(), Some(Click::Multiple))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with invalid cl".
    opts(b"133;A;cl=invalid", |s| assert_eq!(s.click(), None));
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with bare key".
    opts(b"133;A;barekey", |s| {
        assert_eq!((s.aid(), s.click()), (None, None))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with multiple options".
    opts(b"133;A;aid=foo;cl=line", |s| {
        assert_eq!((s.aid(), s.click()), (Some(&b"foo"[..]), Some(Click::Line)));
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt default redraw".
    opts(b"133;A", |s| assert_eq!(s.redraw(), None));
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with redraw=0".
    opts(b"133;A;redraw=0", |s| {
        assert_eq!(s.redraw(), Some(Redraw::False))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with redraw=1".
    opts(b"133;A;redraw=1", |s| {
        assert_eq!(s.redraw(), Some(Redraw::True))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: fresh_line_new_prompt with invalid redraw".
    opts(b"133;A;redraw=x", |s| assert_eq!(s.redraw(), None));
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start".
    opts(b"133;P", |s| assert_eq!(s.prompt_kind(), None));
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start with k=i".
    opts(b"133;P;k=i", |s| {
        assert_eq!(s.prompt_kind(), Some(PromptOption::Initial))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start with k=r".
    opts(b"133;P;k=r", |s| {
        assert_eq!(s.prompt_kind(), Some(PromptOption::Right))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start with k=c".
    opts(b"133;P;k=c", |s| {
        assert_eq!(s.prompt_kind(), Some(PromptOption::Continuation))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start with k=s".
    opts(b"133;P;k=s", |s| {
        assert_eq!(s.prompt_kind(), Some(PromptOption::Secondary))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: prompt_start with invalid k".
    opts(b"133;P;k=x", |s| assert_eq!(s.prompt_kind(), None));
    // Ghostty: semantic_prompt.zig "OSC 133: new_command".
    opts(b"133;N", |s| assert_eq!((s.aid(), s.click()), (None, None)));
    // Ghostty: semantic_prompt.zig "OSC 133: new_command with aid".
    opts(b"133;N;aid=foo", |s| assert_eq!(s.aid(), Some(&b"foo"[..])));
    // Ghostty: semantic_prompt.zig "OSC 133: new_command with cl=line".
    opts(b"133;N;cl=line", |s| {
        assert_eq!(s.click(), Some(Click::Line))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: new_command with multiple options".
    opts(b"133;N;aid=foo;cl=line", |s| {
        assert_eq!((s.aid(), s.click()), (Some(&b"foo"[..]), Some(Click::Line)));
    });
    // Ghostty: semantic_prompt.zig "OSC 133: end_command".
    opts(b"133;D", |s| {
        assert_eq!((s.exit_code(), s.aid(), s.err()), (None, None, None))
    });
    // Ghostty: semantic_prompt.zig "OSC 133: end_command with exit code 0".
    opts(b"133;D;0", |s| assert_eq!(s.exit_code(), Some(0)));
    // Ghostty: semantic_prompt.zig "OSC 133: end_command with exit code and aid".
    opts(b"133;D;12;aid=foo", |s| {
        assert_eq!((s.exit_code(), s.aid()), (Some(12), Some(&b"foo"[..])));
    });
    // Ghostty: semantic_prompt.zig "OSC 133: exit codes reject digit separators".
    opts(b"133;D;-4_2;aid=foo", |s| assert_eq!(s.exit_code(), None));
}

#[test]
fn osc133_command_lines() {
    let ok: &[(&[u8], &[u8])] = &[
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline".
        (b"133;C;cmdline=echo bobr kurwa", b"echo bobr kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 3".
        (b"133;C;cmdline=echo bobr\\nkurwa", b"echo bobr\nkurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 4".
        (b"133;C;cmdline=$'echo bobr kurwa'", b"echo bobr kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 5".
        (b"133;C;cmdline='echo bobr kurwa'", b"echo bobr kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 9".
        (b"133;C;cmdline=", b""),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 1".
        (b"133;C;cmdline_url=echo bobr kurwa", b"echo bobr kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 2".
        (b"133;C;cmdline_url=echo bobr%20kurwa", b"echo bobr kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 3".
        (b"133;C;cmdline_url=echo bobr%3bkurwa", b"echo bobr;kurwa"),
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 6".
        (b"133;C;cmdline_url=echo bobr kurwa%20", b"echo bobr kurwa "),
    ];
    for &(input, want) in ok {
        opts(input, |s| {
            assert_eq!(s.action, SemanticAction::EndInputStartOutput);
            assert_eq!(s.command_line(), Ok(Some(want.to_vec())));
        });
    }
    let bad: &[&[u8]] = &[
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 6".
        b"133;C;cmdline='echo bobr kurwa",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 7".
        b"133;C;cmdline=$'echo bobr kurwa",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline 8".
        b"133;C;cmdline=$'",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 4".
        b"133;C;cmdline_url=echo bobr%3kurwa",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 5".
        b"133;C;cmdline_url=echo bobr%kurwa",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 7".
        b"133;C;cmdline_url=echo bobr kurwa%2",
        // Ghostty: semantic_prompt.zig "OSC 133: end_input_start_output with cmdline_url 8".
        b"133;C;cmdline_url=echo bobr kurwa%",
    ];
    for &input in bad {
        opts(input, |s| {
            assert_eq!(
                s.command_line(),
                Err(kimbo_vt::osc::DecodeError),
                "{}",
                String::from_utf8_lossy(input)
            )
        });
    }
    opts(b"133;C", |s| assert_eq!(s.command_line(), Ok(None)));
}

// Ghostty: semantic_prompt.zig "Option.read aid".
#[test]
fn option_read_aid() {
    assert_eq!(sp(b"aid=test123").aid(), Some(&b"test123"[..]));
    assert_eq!(sp(b"cl=line;aid=myaid;k=i").aid(), Some(&b"myaid"[..]));
    assert_eq!(sp(b"cl=line;k=i").aid(), None);
    assert_eq!(sp(b"aid=").aid(), Some(&b""[..]));
    assert_eq!(sp(b"k=i;aid=last").aid(), Some(&b"last"[..]));
    assert_eq!(sp(b"aid=first;k=i").aid(), Some(&b"first"[..]));
    assert_eq!(sp(b"").aid(), None);
    assert_eq!(sp(b"aid").aid(), None);
    assert_eq!(sp(b";;aid=value;;").aid(), Some(&b"value"[..]));
}

// Ghostty: semantic_prompt.zig "Option.read cl".
#[test]
fn option_read_cl() {
    assert_eq!(sp(b"cl=line").click(), Some(Click::Line));
    assert_eq!(sp(b"cl=m").click(), Some(Click::Multiple));
    assert_eq!(sp(b"cl=v").click(), Some(Click::ConservativeVertical));
    assert_eq!(sp(b"cl=w").click(), Some(Click::SmartVertical));
    assert_eq!(sp(b"cl=invalid").click(), None);
    assert_eq!(sp(b"aid=foo").click(), None);
}

// Ghostty: semantic_prompt.zig "Option.read prompt_kind".
#[test]
fn option_read_prompt_kind() {
    assert_eq!(sp(b"k=i").prompt_kind(), Some(PromptOption::Initial));
    assert_eq!(sp(b"k=r").prompt_kind(), Some(PromptOption::Right));
    assert_eq!(sp(b"k=c").prompt_kind(), Some(PromptOption::Continuation));
    assert_eq!(sp(b"k=s").prompt_kind(), Some(PromptOption::Secondary));
    assert_eq!(sp(b"k=x").prompt_kind(), None);
    assert_eq!(sp(b"k=ii").prompt_kind(), None);
    assert_eq!(sp(b"k=").prompt_kind(), None);
}

// Ghostty: semantic_prompt.zig "Option.read err".
#[test]
fn option_read_err() {
    assert_eq!(sp(b"err=some_error").err(), Some(&b"some_error"[..]));
    assert_eq!(sp(b"aid=foo").err(), None);
}

// Ghostty: semantic_prompt.zig "Option.read redraw".
#[test]
fn option_read_redraw() {
    assert_eq!(sp(b"redraw=1").redraw(), Some(Redraw::True));
    assert_eq!(sp(b"redraw=0").redraw(), Some(Redraw::False));
    assert_eq!(sp(b"redraw=last").redraw(), Some(Redraw::Last));
    assert_eq!(sp(b"redraw=2").redraw(), None);
    assert_eq!(sp(b"redraw=10").redraw(), None);
    assert_eq!(sp(b"redraw=").redraw(), None);
}

// Ghostty: semantic_prompt.zig "Option.read special_key".
#[test]
fn option_read_special_key() {
    assert_eq!(sp(b"special_key=1").special_key(), Some(true));
    assert_eq!(sp(b"special_key=0").special_key(), Some(false));
    assert_eq!(sp(b"special_key=x").special_key(), None);
}

// Ghostty: semantic_prompt.zig "Option.read click_events".
#[test]
fn option_read_click_events() {
    assert_eq!(sp(b"click_events=yes").click_events(), None);
    assert_eq!(sp(b"click_events=0").click_events(), None);
    assert_eq!(
        sp(b"click_events=1").click_events(),
        Some(ClickEvents::Absolute)
    );
    assert_eq!(
        sp(b"click_events=2").click_events(),
        Some(ClickEvents::Relative)
    );
}

// Ghostty: semantic_prompt.zig "Option.read exit_code".
#[test]
fn option_read_exit_code() {
    assert_eq!(sp(b"42").exit_code(), Some(42));
    assert_eq!(sp(b"0").exit_code(), Some(0));
    assert_eq!(sp(b"-1").exit_code(), Some(-1));
    assert_eq!(sp(b"abc").exit_code(), None);
    assert_eq!(sp(b"127;aid=foo").exit_code(), Some(127));
}

// --- OSC 21: kitty colour protocol ---

const KITTY_INPUT: &[u8] = b"21;foreground=?;background=rgb:f0/f8/ff;cursor=aliceblue;cursor_text;visual_bell=;selection_foreground=#xxxyyzz;selection_background=?;selection_background=#aabbcc;2=?;3=rgbi:1.0/1.0/1.0";

// Ghostty: kitty_color.zig "OSC 21: kitty color protocol".
#[test]
fn osc21_kitty_color_protocol() {
    use KittyColorKey::{Palette, Special};
    use KittyColorRequest::{Query, Reset, Set};
    parse(KITTY_INPUT, Some(ESC), |c| {
        let Some(Command::KittyColorProtocol {
            requests,
            terminator,
        }) = c
        else {
            panic!("{c:?}");
        };
        assert_eq!(terminator, Terminator::St);
        assert_eq!(
            requests,
            vec![
                Query(Special(KittySpecial::Foreground)),
                Set(
                    Special(KittySpecial::Background),
                    Rgb::new(0xf0, 0xf8, 0xff)
                ),
                Set(Special(KittySpecial::Cursor), Rgb::new(0xf0, 0xf8, 0xff)),
                Reset(Special(KittySpecial::CursorText)),
                Reset(Special(KittySpecial::VisualBell)),
                Query(Special(KittySpecial::SelectionBackground)),
                Set(
                    Special(KittySpecial::SelectionBackground),
                    Rgb::new(0xaa, 0xbb, 0xcc)
                ),
                Query(Palette(2)),
                Set(Palette(3), Rgb::new(0xff, 0xff, 0xff)),
            ]
        );
    });
}

// Ghostty: kitty_color.zig "OSC 21: kitty color protocol double reset".
#[test]
fn osc21_double_reset() {
    let mut p = Parser::new();
    p.next_slice(KITTY_INPUT);
    assert!(matches!(
        p.end(Some(ESC)),
        Some(Command::KittyColorProtocol { .. })
    ));
    p.reset();
    p.reset();
}

// Ghostty: kitty_color.zig "OSC 21: kitty color protocol reset after invalid".
#[test]
fn osc21_reset_after_invalid() {
    let mut p = Parser::new();
    p.next_slice(KITTY_INPUT);
    assert!(matches!(
        p.end(Some(ESC)),
        Some(Command::KittyColorProtocol { .. })
    ));
    p.reset();
    assert!(!p.is_invalid());
    p.next(b'X');
    assert!(p.is_invalid());
    p.reset();
}

// Ghostty: kitty_color.zig "OSC 21: kitty color protocol no key".
#[test]
fn osc21_no_key() {
    parse(b"21;", Some(ESC), |c| {
        assert_eq!(
            c,
            Some(Command::KittyColorProtocol {
                requests: vec![],
                terminator: Terminator::St
            })
        );
    });
}

// kimbo-vt: Ghostty's limits: no `;` is no command, palette indexes are
// decimal u8 without separators, values are trimmed of spaces, and more
// than 526 requests (twice the number of keys) make the whole OSC invalid.
#[test]
fn osc21_limits() {
    assert!(is_none(b"21", Some(ESC)));
    parse(
        b"21;256=?;1_0=?;0x1=?;=red; 1=?;7= rgb:01/02/03 ;9",
        Some(BEL),
        |c| {
            let Some(Command::KittyColorProtocol {
                requests,
                terminator,
            }) = c
            else {
                panic!("{c:?}");
            };
            assert_eq!(terminator, Terminator::Bel);
            assert_eq!(
                requests,
                vec![
                    KittyColorRequest::Set(KittyColorKey::Palette(7), Rgb::new(1, 2, 3)),
                    KittyColorRequest::Reset(KittyColorKey::Palette(9)),
                ]
            );
        },
    );
    // Ghostty checks the count before each `;`-separated item, even an
    // empty one, so 526 requests fit only without a trailing `;`. OSC 21
    // uses the 2048-byte fixed capture, so the requests are short resets.
    let many = format!("21;{}1", "1;".repeat(525));
    parse(many.as_bytes(), Some(ESC), |c| assert!(c.is_some()));
    let too_many = format!("21;{}1", "1;".repeat(526));
    assert!(is_none(too_many.as_bytes(), Some(ESC)));
}
