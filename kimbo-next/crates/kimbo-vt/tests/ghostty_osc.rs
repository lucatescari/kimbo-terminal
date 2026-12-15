// Ported from Ghostty (MIT), src/terminal/Terminal.zig, Screen.zig,
// Parser.zig, stream.zig and stream_terminal.zig at vt-1.0.2.

//! OSC handling end to end: titles, the working directory, hyperlinks,
//! clipboard, notifications and semantic prompts, fed as bytes and read
//! back from the dump, the events and the terminal's accessors.
//!
//! Ghostty's tests call `startHyperlink`, `semanticPrompt` and friends;
//! these send the OSC each call stands for (`ESC ] 8 ; ; uri BEL`,
//! `ESC ] 133 ; A BEL`, ...). Ghostty checks a cell's hyperlink by its
//! per-page id; kimbo-vt reads the link itself (`Terminal::active_hyperlink`),
//! whose identity is the URI plus the explicit or implicit id.

mod common;

use common::*;
use kimbo_vt::osc::{Click, ClickEvents, ProgressReport, ProgressState, Terminator};
use kimbo_vt::HyperlinkId;
use kimbo_vt::PromptKind;
use kimbo_vt::SemanticContent;
use kimbo_vt::{
    ClipboardTarget, Event, MouseShape, PromptClick, PromptEvent, PromptStart, Terminal,
};

fn events(t: &mut Terminal) -> Vec<Event> {
    t.drain_events().collect()
}

fn link(uri: &str) -> Vec<u8> {
    format!("\x1b]8;;{uri}\x07").into_bytes()
}

const END_LINK: &[u8] = b"\x1b]8;;\x07";

/// The URI on active cell (x, y).
fn uri_at(t: &Terminal, x: u16, y: u16) -> Option<String> {
    t.active_hyperlink(x, y).map(|h| h.uri.clone())
}

fn prompt_row(t: &Terminal, y: usize) -> PromptKind {
    t.dump().active[y].prompt
}

fn cell_content(t: &Terminal, x: usize, y: usize) -> SemanticContent {
    t.dump().active[y].cells[x].semantic
}

// --- Titles ---

// Ghostty: Parser.zig "osc: change window title".
#[test]
fn osc_change_window_title() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]0;abc\x07");
    assert_eq!(t.title(), "abc");
    assert_eq!(events(&mut t), [Event::Title("abc".into())]);
}

// Ghostty: Parser.zig "osc: change window title (end in esc)".
#[test]
fn osc_change_window_title_end_in_esc() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]0;abc\x1b\\");
    assert_eq!(t.title(), "abc");
    assert_eq!(t.dump().title, "abc");
}

// Ghostty: stream.zig "stream: change window title with invalid utf-8".
#[test]
fn change_window_title_with_invalid_utf8() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]2;abc\x1b\\");
    assert_eq!(events(&mut t), [Event::Title("abc".into())]);
    t.feed(b"\x1b]2;abc\xc0\x1b\\");
    assert_eq!(events(&mut t), []);
    assert_eq!(t.title(), "abc");
}

/// OSC 1 (icon name) is parsed and ignored; OSC 2 sets the title each
/// time, even to the same value; the title is cut at 1024 bytes.
#[test]
fn title_details() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]1;icon\x07\x1b]2;x\x07\x1b]2;x\x07");
    assert_eq!(
        events(&mut t),
        [Event::Title("x".into()), Event::Title("x".into())]
    );
    let long = "a".repeat(2000);
    t.feed(format!("\x1b]2;{long}\x07").as_bytes());
    assert_eq!(t.title().len(), 1024);
    // Ghostty cuts bytes: a character split by the cut reads as U+FFFD.
    t.feed(format!("\x1b]2;{}\u{e9}\x07", "a".repeat(1023)).as_bytes());
    assert_eq!(t.title(), format!("{}\u{fffd}", "a".repeat(1023)));
}

/// OSC 0 and 2 dispatch only at their terminator: a CAN or SUB inside
/// cancels them, and the text after is printed.
#[test]
fn cancelled_osc_never_dispatches() {
    for cancel in *b"\x18\x1a" {
        let mut t = term(10, 3);
        let mut input = b"\x1b]2;abc".to_vec();
        input.push(cancel);
        input.extend_from_slice(b"ok");
        t.feed(&input);
        assert_eq!(t.title(), "");
        assert_eq!(events(&mut t), []);
        assert_eq!(plain(&t), "ok");
        // Cancelled clipboard and hyperlink too.
        let mut input = b"\x1b]52;c;aGk=".to_vec();
        input.push(cancel);
        input.extend_from_slice(b"\x1b]8;;http://x");
        input.push(cancel);
        input.extend_from_slice(b"z");
        t.feed(&input);
        assert_eq!(events(&mut t), []);
        assert_eq!(uri_at(&t, 2, 0), None);
    }
}

/// The brief's oversized-OSC case: a 10 MB OSC 52 is over Ghostty's 8 MiB
/// limit, so nothing is dispatched, nothing stays allocated, and the text
/// after it prints normally.
#[test]
fn oversized_osc_is_dropped_not_buffered() {
    let mut t = term(10, 3);
    let before = t.memory_bytes();
    t.feed(b"\x1b]52;c;");
    let chunk = vec![b'A'; 1 << 20];
    for _ in 0..10 {
        t.feed(&chunk);
    }
    t.feed(b"\x07ok");
    assert_eq!(events(&mut t), []);
    assert_eq!(plain(&t), "ok");
    let after = t.memory_bytes();
    assert!(
        after <= before + (1 << 20),
        "memory grew from {before} to {after}"
    );
}

/// Fixed-size OSCs stop at 2048 bytes of payload: a longer title is
/// dropped whole.
#[test]
fn over_limit_title_dispatches_nothing() {
    let mut t = term(10, 3);
    t.feed(format!("\x1b]2;{}\x07ok", "a".repeat(3000)).as_bytes());
    assert_eq!(t.title(), "");
    assert_eq!(events(&mut t), []);
    assert_eq!(plain(&t), "ok");
}

// --- Working directory ---

#[test]
fn osc7_reports_cwd() {
    let mut t = term(10, 3);
    assert_eq!(t.cwd(), None);
    t.feed(b"\x1b]7;file://host/Users/me/src\x07");
    assert_eq!(t.cwd(), Some("file://host/Users/me/src"));
    assert_eq!(t.dump().cwd.as_deref(), Some("file://host/Users/me/src"));
    assert_eq!(
        events(&mut t),
        [Event::Cwd("file://host/Users/me/src".into())]
    );
    // ConEmu's OSC 9;9 and iTerm2's CurrentDir report it too.
    t.feed(b"\x1b]9;9;/tmp\x1b\\");
    assert_eq!(t.cwd(), Some("/tmp"));
    t.feed(b"\x1b]1337;CurrentDir=/var\x07");
    assert_eq!(t.cwd(), Some("/var"));
    // An empty one clears it, and is still reported.
    events(&mut t);
    t.feed(b"\x1b]7;\x07");
    assert_eq!(t.cwd(), None);
    assert_eq!(events(&mut t), [Event::Cwd(String::new())]);
    t.feed(b"\x1b]1337;CurrentDir=/var\x07");
    // Cut at 4096 bytes.
    t.feed(format!("\x1b]7;file://h/{}\x07", "d".repeat(2000)).as_bytes());
    assert_eq!(t.cwd().map(str::len), Some(2000 + 9));
}

// --- Clipboard ---

#[test]
fn osc52_write_read_and_clear() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07");
    t.feed(b"\x1b]52;s;aGk\x07");
    t.feed(b"\x1b]52;p;\x07");
    t.feed(b"\x1b]52;c;?\x1b\\");
    t.feed(b"\x1b]52;;?\x07");
    // Not base64: ignored whole. Other kinds are the standard clipboard.
    t.feed(b"\x1b]52;c;a$b=\x07");
    t.feed(b"\x1b]52;0;aGk=\x07");
    assert_eq!(
        events(&mut t),
        [
            Event::Clipboard {
                target: ClipboardTarget::Standard,
                data: b"hello".to_vec()
            },
            Event::Clipboard {
                target: ClipboardTarget::Selection,
                data: b"hi".to_vec()
            },
            Event::Clipboard {
                target: ClipboardTarget::Primary,
                data: vec![]
            },
            Event::ClipboardRequest {
                target: ClipboardTarget::Standard,
                terminator: Terminator::St
            },
            Event::ClipboardRequest {
                target: ClipboardTarget::Standard,
                terminator: Terminator::Bel
            },
            Event::Clipboard {
                target: ClipboardTarget::Standard,
                data: b"hi".to_vec()
            },
        ]
    );
    // The app answers a read in Ghostty's format.
    assert_eq!(
        kimbo_vt::clipboard_reply(ClipboardTarget::Selection, b"hi", Terminator::Bel),
        b"\x1b]52;s;aGk=\x07"
    );
    assert_eq!(
        kimbo_vt::clipboard_reply(ClipboardTarget::Standard, b"", Terminator::St),
        b"\x1b]52;c;\x1b\\"
    );
    // iTerm2's Copy writes the standard clipboard.
    t.feed(b"\x1b]1337;Copy=:aGk=\x07");
    assert_eq!(
        events(&mut t),
        [Event::Clipboard {
            target: ClipboardTarget::Standard,
            data: b"hi".to_vec()
        }]
    );
}

// Ghostty: stream.zig "stream: osc 52 large payload in chunks".
#[test]
fn osc52_large_payload_in_chunks() {
    let data: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let b64 = kimbo_vt::osc::encode_base64(&data);
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend_from_slice(&b64);
    input.extend_from_slice(b"\x1b\\");
    for chunk in [1, 7, 4096, 65536] {
        let mut t = term(10, 3);
        for part in input.chunks(chunk) {
            t.feed(part);
        }
        assert_eq!(
            events(&mut t),
            [Event::Clipboard {
                target: ClipboardTarget::Standard,
                data: data.clone()
            }],
            "chunk {chunk}"
        );
    }
}

// Ghostty: stream.zig "stream: osc bulk path matches per-byte path".
#[test]
fn osc_bulk_path_matches_per_byte_path() {
    let input: &[u8] = b"a\x1b]0;title\x07b\x1b]8;id=x;http://e\x1b\\link\x1b]8;;\x07\
        \x1b]52;c;aGk=\x07\x1b]7;file:///t\x1b\\\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n";
    let mut whole = term(20, 5);
    whole.feed(input);
    let mut bytes = term(20, 5);
    for &b in input {
        bytes.feed(&[b]);
    }
    assert_eq!(events(&mut whole), events(&mut bytes));
    assert!(whole.dump().diff(&bytes.dump()).is_empty());
}

// --- Notifications, progress, mouse shape, unknown OSCs ---

#[test]
fn notifications_progress_and_mouse_shape() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]9;Hello world\x07");
    t.feed(b"\x1b]777;notify;Title;Body\x07");
    t.feed(b"\x1b]9;4;1;42\x07");
    t.feed(b"\x1b]22;pointer\x07\x1b]22;hand\x07\x1b]22;nonsense\x07");
    assert_eq!(t.mouse_shape(), MouseShape::Pointer);
    t.feed(b"\x1b]22;\x07");
    assert_eq!(
        events(&mut t),
        [
            Event::Notification {
                title: String::new(),
                body: "Hello world".into()
            },
            Event::Notification {
                title: "Title".into(),
                body: "Body".into()
            },
            Event::Progress(ProgressReport {
                state: ProgressState::Set,
                progress: Some(42)
            }),
            Event::MouseShape(MouseShape::Pointer),
            Event::MouseShape(MouseShape::Pointer),
            Event::MouseShape(MouseShape::Text),
        ]
    );
    assert_eq!(t.mouse_shape(), MouseShape::Text);
}

/// OSCs Ghostty does not act on are dropped and what follows prints. An
/// OSC 1337 inline image is reported (Kimbo's own) and, sized neither in
/// cells nor measured by the app here, leaves the cursor where it was.
#[test]
fn unknown_and_app_handled_oscs_are_ignored() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]1337;File=inline=1;size=4:AAAA\x07a");
    let ev = events(&mut t);
    assert!(
        matches!(&ev[..], [Event::InlineImage(img)] if img.data == b"AAAA"),
        "{ev:?}"
    );
    t.feed(b"\x1b]1234;whatever\x1b\\b\x1b]3;x\x07c\x1b]133;X\x07d");
    assert_eq!(events(&mut t), []);
    assert_eq!(plain(&t), "abcd");
}

// --- OSC 21: kitty colour protocol ---

// Ghostty: stream_terminal.zig "kitty color protocol set palette".
#[test]
fn kitty_color_set_palette() {
    let mut t = term(10, 10);
    t.feed(b"\x1b]21;5=rgb:ff/00/ff\x1b\\");
    assert_eq!(t.palette().color(5), kimbo_vt::Rgb::new(0xff, 0, 0xff));
    assert!(t.palette().is_modified(5));
    assert!(events(&mut t).contains(&Event::ColorsChanged));
}

// Ghostty: stream_terminal.zig "kitty color protocol reset palette".
#[test]
fn kitty_color_reset_palette() {
    let mut t = term(10, 10);
    let original = t.palette().defaults()[7];
    t.feed(b"\x1b]21;7=rgb:aa/bb/cc\x1b\\");
    assert!(t.palette().is_modified(7));
    t.feed(b"\x1b]21;7=\x1b\\");
    assert_eq!(t.palette().color(7), original);
    assert!(!t.palette().is_modified(7));
}

// Ghostty: stream_terminal.zig "kitty color protocol set foreground",
// "set background", "set cursor" and "reset foreground".
#[test]
fn kitty_color_dynamic_colors() {
    let mut t = term(10, 10);
    t.feed(b"\x1b]21;foreground=rgb:12/34/56\x1b\\");
    assert_eq!(
        t.palette().foreground(),
        Some(kimbo_vt::Rgb::new(0x12, 0x34, 0x56))
    );
    t.feed(b"\x1b]21;background=rgb:78/9a/bc\x1b\\");
    assert_eq!(
        t.palette().background(),
        Some(kimbo_vt::Rgb::new(0x78, 0x9a, 0xbc))
    );
    t.feed(b"\x1b]21;cursor=rgb:de/f0/12\x1b\\");
    assert_eq!(
        t.palette().cursor(),
        Some(kimbo_vt::Rgb::new(0xde, 0xf0, 0x12))
    );
    t.feed(b"\x1b]21;foreground=\x1b\\");
    assert_eq!(t.palette().foreground(), None);
}

// Ghostty: stream_terminal.zig "kitty color protocol query responses".
#[test]
fn kitty_color_query_responses() {
    let mut t = term(10, 10);
    t.feed(b"\x1b]21;background=?\x1b\\");
    assert_eq!(t.take_pty_output(), b"\x1b]21;background=\x1b\\");
    t.feed(b"\x1b]21;foreground=rgb:12/34/56;2=rgb:aa/bb/cc\x1b\\");
    assert!(t.take_pty_output().is_empty());
    t.feed(b"\x1b]21;foreground=?;background=?;2=?\x1b\\");
    assert_eq!(
        t.take_pty_output(),
        b"\x1b]21;foreground=rgb:12/34/56;background=;2=rgb:aa/bb/cc\x1b\\"
    );
    // Keys with no terminal colour are not reported; BEL gets BEL.
    t.feed(b"\x1b]21;selection_background=?;cursor_text=?\x07");
    assert!(t.take_pty_output().is_empty());
    t.feed(b"\x1b]21;cursor=?\x07");
    assert_eq!(t.take_pty_output(), b"\x1b]21;cursor=\x07");
}

// --- Hyperlinks ---

/// The brief's case: link text over three cells shows the URI on exactly
/// those cells.
#[test]
fn osc8_spans_cells() {
    let mut t = term(10, 2);
    t.feed(b"a");
    t.feed(&link("https://example.com"));
    t.feed(b"bcd");
    t.feed(END_LINK);
    t.feed(b"e");
    let d = t.dump();
    let uris: Vec<Option<&str>> = d.active[0].cells[..6]
        .iter()
        .map(|c| c.hyperlink.as_deref())
        .collect();
    let l = Some("https://example.com");
    assert_eq!(uris, [None, l, l, l, None, None]);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: print with hyperlink".
#[test]
fn print_with_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://example.com"));
    t.feed(b"123456");
    let first = t.active_hyperlink(0, 0).cloned().expect("linked");
    for x in 0..6 {
        assert_eq!(t.active_hyperlink(x, 0), Some(&first));
    }
    assert_eq!(first.uri, "http://example.com");
    assert_eq!(first.id, HyperlinkId::Implicit(0));
}

// Ghostty: Terminal.zig "Terminal: print over cell with same hyperlink".
#[test]
fn print_over_cell_with_same_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://example.com"));
    t.feed(b"123456");
    pos(&mut t, 1, 1);
    t.feed(b"123456");
    for x in 0..6 {
        assert_eq!(uri_at(&t, x, 0).as_deref(), Some("http://example.com"));
    }
    t.assert_consistent();
    assert_eq!(t.hyperlink_count(), 1);
}

// Ghostty: Terminal.zig "Terminal: print and end hyperlink".
#[test]
fn print_and_end_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://example.com"));
    t.feed(b"123");
    t.feed(END_LINK);
    t.feed(b"456");
    for x in 0..3 {
        assert_eq!(uri_at(&t, x, 0).as_deref(), Some("http://example.com"));
    }
    for x in 3..6 {
        assert_eq!(uri_at(&t, x, 0), None);
    }
}

// Ghostty: Terminal.zig "Terminal: print and change hyperlink".
#[test]
fn print_and_change_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://one.example.com"));
    t.feed(b"123");
    t.feed(&link("http://two.example.com"));
    t.feed(b"456");
    for x in 0..3 {
        assert_eq!(uri_at(&t, x, 0).as_deref(), Some("http://one.example.com"));
    }
    for x in 3..6 {
        assert_eq!(uri_at(&t, x, 0).as_deref(), Some("http://two.example.com"));
    }
    assert_eq!(t.hyperlink_count(), 2);
}

// Ghostty: Terminal.zig "Terminal: overwrite hyperlink".
#[test]
fn overwrite_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://one.example.com"));
    t.feed(b"123");
    pos(&mut t, 1, 1);
    t.feed(END_LINK);
    t.feed(b"456");
    for x in 0..3 {
        assert_eq!(uri_at(&t, x, 0), None);
    }
    assert_eq!(t.hyperlink_count(), 0);
}

// Ghostty: Terminal.zig "Terminal: print wide char at right edge with hyperlink".
#[test]
fn print_wide_char_at_right_edge_with_hyperlink() {
    let mut t = term(10, 5);
    t.feed(&link("http://example.com"));
    pos(&mut t, 1, 10);
    t.feed("\u{4E2D}".as_bytes());
    assert_eq!(cursor(&t), (2, 1));
    let d = t.dump();
    // The spacer head, the character and its spacer tail are all linked.
    assert_eq!(d.active[0].cells[9].width, 0);
    assert!(d.active[0].soft_wrapped);
    for (x, y) in [(9, 0), (0, 1), (1, 1)] {
        assert_eq!(uri_at(&t, x, y).as_deref(), Some("http://example.com"));
    }
    assert_eq!(d.active[1].cells[0].text, "\u{4E2D}");
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: VS16 to make wide character on next line with hyperlink".
#[test]
fn vs16_wide_character_on_next_line_with_hyperlink() {
    let mut t = Terminal::new(3, 5, kimbo_vt::Config::default());
    t.feed(&link("http://example.com"));
    t.feed(b"\x1b[2C#");
    assert_eq!(cursor(&t), (2, 0));
    t.feed("\u{FE0F}".as_bytes());
    assert_eq!(cursor(&t), (2, 1));
    let d = t.dump();
    assert_eq!(d.active[0].cells[2].text, "");
    assert_eq!(d.active[0].cells[2].width, 0);
    assert!(d.active[0].soft_wrapped);
    assert_eq!(d.active[1].cells[0].text, "#\u{FE0F}");
    assert_eq!(d.active[1].cells[0].width, 2);
    for (x, y) in [(2, 0), (0, 1), (1, 1)] {
        assert_eq!(uri_at(&t, x, y).as_deref(), Some("http://example.com"));
    }
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: VS16 widening when the spacer tail grows the page".
#[test]
fn vs16_widening_with_hyperlink_mid_row() {
    // Ghostty fills the page's hyperlink map until one slot is left; kimbo's
    // tables grow without a fixed map, so this checks the result only.
    let mut t = Terminal::new(20, 10, kimbo_vt::Config::default());
    t.feed(&link("http://example.com"));
    t.feed(b"xxxx#");
    t.feed("\u{FE0F}".as_bytes());
    let d = t.dump();
    assert_eq!(d.active[0].cells[4].text, "#\u{FE0F}");
    assert_eq!(d.active[0].cells[4].width, 2);
    assert_eq!(d.active[0].cells[5].width, 0);
    assert_eq!(uri_at(&t, 5, 0).as_deref(), Some("http://example.com"));
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: index scrolling with hyperlink".
#[test]
fn index_scrolling_with_hyperlink() {
    let mut t = term(2, 5);
    pos(&mut t, 5, 1);
    t.feed(&link("http://example.com"));
    t.feed(b"A");
    t.feed(END_LINK);
    t.feed(b"\x08\x1bDB");
    assert_eq!(plain(&t), "\n\n\nA\nB");
    assert_eq!(uri_at(&t, 0, 3).as_deref(), Some("http://example.com"));
    assert_eq!(uri_at(&t, 0, 4), None);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region with hyperlinks".
#[test]
fn index_bottom_of_scroll_region_with_hyperlinks() {
    let mut t = term(5, 5);
    tb(&mut t, 1, 2);
    t.feed(b"A\x1bD\r");
    t.feed(&link("http://example.com"));
    t.feed(b"B");
    t.feed(END_LINK);
    t.feed(b"\x1bD\rC");
    assert_eq!(plain(&t), "B\nC");
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://example.com"));
    assert_eq!(uri_at(&t, 0, 1), None);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: index bottom of scroll region clear hyperlinks".
#[test]
fn index_bottom_of_scroll_region_clear_hyperlinks() {
    let mut t = term_no_scrollback(5, 5);
    tb(&mut t, 2, 3);
    pos(&mut t, 2, 1);
    t.feed(&link("http://example.com"));
    t.feed(b"A");
    t.feed(END_LINK);
    t.feed(b"\x1bD\rB\x1bD\rC");
    assert_eq!(plain(&t), "\nB\nC");
    for y in 1..3 {
        assert_eq!(uri_at(&t, 0, y), None);
    }
    assert_eq!(t.hyperlink_count(), 0);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: saveCursor doesn't modify hyperlink state".
#[test]
fn save_cursor_does_not_modify_hyperlink_state() {
    let mut t = term(3, 3);
    t.feed(&link("http://example.com"));
    t.feed(b"\x1b7");
    t.feed(b"\x1b8a");
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://example.com"));
}

// Ghostty: Terminal.zig "Terminal: fullReset hyperlink".
#[test]
fn full_reset_hyperlink() {
    let mut t = term(80, 80);
    t.feed(&link("http://example.com"));
    t.feed(b"\x1bca");
    assert_eq!(uri_at(&t, 0, 0), None);
    // The implicit id counter starts again too.
    t.feed(&link("http://example.com"));
    t.feed(b"b");
    assert_eq!(
        t.active_hyperlink(1, 0).map(|h| h.id.clone()),
        Some(HyperlinkId::Implicit(0))
    );
}

// Ghostty: Screen.zig "Screen: hyperlink start/end".
// Ghostty: Screen.zig "Screen: hyperlink reuse".
#[test]
fn hyperlink_start_end_and_reuse() {
    let mut t = term_no_scrollback(10, 5);
    t.feed(&link("http://example.com"));
    t.feed(b"a");
    // An OSC 8 with the same URI and no id is a new link (a new implicit
    // id), as in Ghostty.
    t.feed(&link("http://example.com"));
    t.feed(b"b");
    t.feed(END_LINK);
    t.feed(b"c");
    let a = t.active_hyperlink(0, 0).cloned().unwrap();
    let b = t.active_hyperlink(1, 0).cloned().unwrap();
    assert_eq!(a.id, HyperlinkId::Implicit(0));
    assert_eq!(b.id, HyperlinkId::Implicit(1));
    assert_eq!(uri_at(&t, 2, 0), None);
    // An explicit id is the link's identity: the same id is the same link.
    t.feed(b"\x1b]8;id=x;http://e\x07de\x1b]8;id=x;http://e\x07f");
    assert_eq!(t.active_hyperlink(3, 0), t.active_hyperlink(5, 0));
    assert_eq!(
        t.active_hyperlink(3, 0).map(|h| h.id.clone()),
        Some(HyperlinkId::Explicit("x".into()))
    );
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: implicit hyperlink ID wraps".
#[test]
fn implicit_hyperlink_id_wraps() {
    // Ghostty sets the counter directly; kimbo-vt has the same counter,
    // a u32, but no way to set it from outside, so this checks it counts
    // per link and per terminal (two instances share nothing).
    let mut a = term(5, 5);
    let mut b = term(5, 5);
    a.feed(&link("http://e"));
    a.feed(b"x");
    a.feed(&link("http://e"));
    a.feed(b"x");
    b.feed(&link("http://e"));
    b.feed(b"x");
    assert_eq!(
        a.active_hyperlink(1, 0).unwrap().id,
        HyperlinkId::Implicit(1)
    );
    assert_eq!(
        b.active_hyperlink(0, 0).unwrap().id,
        HyperlinkId::Implicit(0)
    );
}

// Ghostty: Screen.zig "Screen: hyperlink cursor state on resize".
#[test]
fn hyperlink_cursor_state_on_resize() {
    let mut t = term_no_scrollback(5, 10);
    t.feed(&link("http://example.com"));
    t.feed(b"a");
    t.resize(10, 10);
    t.feed(b"b");
    // Still linked after the resize, with a new implicit id as Ghostty's
    // startHyperlink gives it.
    assert_eq!(uri_at(&t, 1, 0).as_deref(), Some("http://example.com"));
    assert_eq!(
        t.active_hyperlink(1, 0).unwrap().id,
        HyperlinkId::Implicit(1)
    );
    t.feed(END_LINK);
    t.feed(b"c");
    assert_eq!(uri_at(&t, 2, 0), None);
    t.assert_consistent();
}

/// Links move with their cells through reflow both ways, and the intern
/// counts stay exact.
#[test]
fn hyperlinks_survive_reflow() {
    let mut t = term(10, 4);
    t.feed(b"ab");
    t.feed(&link("http://x"));
    t.feed(b"cdefghijkl");
    t.feed(END_LINK);
    t.feed(b"mn");
    for (cols, rows) in [(4, 4), (3, 6), (20, 4), (7, 3), (10, 4)] {
        t.resize(cols, rows);
        t.assert_consistent();
        let d = t.dump();
        let linked: String = d
            .scrollback
            .iter()
            .chain(&d.active)
            .flat_map(|r| &r.cells)
            .filter(|c| c.hyperlink.as_deref() == Some("http://x"))
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(linked, "cdefghijkl", "{cols}x{rows}");
    }
}

/// Switching screens ends the hyperlink of the screen that is left
/// (Ghostty's `switchScreen`), and the alternate screen starts without the
/// primary's link (`cursorCopy` with `hyperlink = false`). So after a round
/// trip through the alternate screen, with any of the three modes, text is
/// printed without the link.
#[test]
fn alt_screen_does_not_carry_hyperlink() {
    for mode in ["47", "1047", "1049"] {
        let mut t = term(10, 3);
        t.feed(&link("http://e"));
        t.feed(format!("\x1b[?{mode}ha").as_bytes());
        assert_eq!(uri_at(&t, 0, 0), None, "{mode}");
        t.feed(format!("\x1b[?{mode}l").as_bytes());
        t.feed(b"\x1b[3Gb");
        assert_eq!(uri_at(&t, 2, 0), None, "{mode}");
        t.assert_consistent();
    }
}

/// Which of cells `xs` of active row `y` carry the link `uri`.
fn assert_linked(t: &Terminal, y: u16, xs: std::ops::Range<u16>, uri: Option<&str>) {
    for x in xs {
        assert_eq!(uri_at(t, x, y).as_deref(), uri, "cell {x},{y}");
    }
}

// Ghostty: Terminal.zig "Terminal: scrollUp moves hyperlink".
#[test]
fn scroll_up_moves_hyperlink() {
    let mut t = term(5, 5);
    t.feed(b"ABC\r\n");
    t.feed(&link("http://example.com"));
    t.feed(b"DEF");
    t.feed(END_LINK);
    t.feed(b"\r\nGHI\x1b[2;2H\x1b[S");
    assert_eq!(plain(&t), "DEF\nGHI");
    assert_linked(&t, 0, 0..3, Some("http://example.com"));
    assert_eq!(t.hyperlink_count(), 1);
    assert_linked(&t, 1, 0..3, None);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: scrollUp clears hyperlink".
#[test]
fn scroll_up_clears_hyperlink() {
    let mut t = term(5, 5);
    t.feed(&link("http://example.com"));
    t.feed(b"ABC");
    t.feed(END_LINK);
    t.feed(b"\r\nDEF\r\nGHI\x1b[2;2H\x1b[S");
    assert_eq!(plain(&t), "DEF\nGHI");
    assert_linked(&t, 0, 0..3, None);
    // The scrolled-off row went into history with its link.
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: scrollUp left/right scroll region hyperlink".
#[test]
fn scroll_up_left_right_region_hyperlink() {
    let mut t = term(10, 10);
    t.feed(b"ABC123\r\n");
    t.feed(&link("http://example.com"));
    t.feed(b"DEF456");
    t.feed(END_LINK);
    t.feed(b"\r\nGHI789\x1b[?69h\x1b[2;4s\x1b[2;2H\x1b[S");
    assert_eq!(plain(&t), "AEF423\nDHI756\nG   89");
    assert_linked(&t, 0, 0..1, None);
    assert_linked(&t, 0, 1..4, Some("http://example.com"));
    assert_linked(&t, 0, 4..6, None);
    assert_linked(&t, 1, 0..1, Some("http://example.com"));
    assert_linked(&t, 1, 1..4, None);
    assert_linked(&t, 1, 4..6, Some("http://example.com"));
    assert_eq!(t.hyperlink_count(), 1);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: scrollDown hyperlink moves".
#[test]
fn scroll_down_hyperlink_moves() {
    let mut t = term(5, 5);
    t.feed(&link("http://example.com"));
    t.feed(b"ABC");
    t.feed(END_LINK);
    t.feed(b"\r\nDEF\r\nGHI\x1b[2;2H\x1b[T");
    assert_eq!(plain(&t), "\nABC\nDEF\nGHI");
    assert_linked(&t, 1, 0..3, Some("http://example.com"));
    assert_eq!(t.hyperlink_count(), 1);
    assert_linked(&t, 0, 0..3, None);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: scrollDown left/right scroll region hyperlink".
#[test]
fn scroll_down_left_right_region_hyperlink() {
    let mut t = term(10, 10);
    t.feed(&link("http://example.com"));
    t.feed(b"ABC123");
    t.feed(END_LINK);
    t.feed(b"\r\nDEF456\r\nGHI789\x1b[?69h\x1b[2;4s\x1b[2;2H\x1b[T");
    assert_eq!(plain(&t), "A   23\nDBC156\nGEF489\n HI7");
    assert_linked(&t, 0, 0..1, Some("http://example.com"));
    assert_linked(&t, 0, 1..4, None);
    assert_linked(&t, 0, 4..6, Some("http://example.com"));
    assert_linked(&t, 1, 0..1, None);
    assert_linked(&t, 1, 1..4, Some("http://example.com"));
    assert_linked(&t, 1, 4..6, None);
    assert_eq!(t.hyperlink_count(), 1);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: insertBlanks shifts hyperlinks".
#[test]
fn insert_blanks_shifts_hyperlinks() {
    let mut t = term(10, 2);
    t.feed(&link("http://example.com"));
    t.feed(b"ABC\x1b[1;1H\x1b[2@");
    assert_eq!(plain(&t), "  ABC");
    assert_linked(&t, 0, 2..5, Some("http://example.com"));
    assert_linked(&t, 0, 0..2, None);
    t.assert_consistent();
}

// Ghostty: Terminal.zig "Terminal: insertBlanks pushes hyperlink off end completely".
#[test]
fn insert_blanks_pushes_hyperlink_off_the_end() {
    let mut t = term(3, 2);
    t.feed(&link("http://example.com"));
    t.feed(b"ABC\x1b[1;1H\x1b[3@");
    assert_eq!(plain(&t), "");
    assert_linked(&t, 0, 0..3, None);
    t.assert_consistent();
}

// Ghostty: Screen.zig "Screen: hyperlink accepts its current values".
#[test]
fn hyperlink_accepts_its_current_values() {
    let mut t = term(5, 5);
    t.feed(b"\x1b]8;id=current;http://example.com\x07");
    t.feed(b"\x1b]8;id=current;http://example.com\x07a");
    let link = t.active_hyperlink(0, 0).unwrap();
    assert_eq!(link.uri, "http://example.com");
    assert_eq!(link.id, HyperlinkId::Explicit("current".into()));
}

// Ghostty: Terminal.zig "Terminal: setTitle accepts its current value".
#[test]
fn set_title_accepts_its_current_value() {
    let mut t = term(5, 1);
    t.feed(b"\x1b]2;Ghostty\x07");
    let current = t.title().to_string();
    t.feed(format!("\x1b]2;{current}\x07").as_bytes());
    assert_eq!(t.title(), "Ghostty");
}

// Ghostty: Terminal.zig "Terminal: setPwd accepts its current value".
#[test]
fn set_pwd_accepts_its_current_value() {
    let mut t = term(5, 1);
    t.feed(b"\x1b]7;file:///tmp\x07");
    let current = t.cwd().unwrap().to_string();
    t.feed(format!("\x1b]7;{current}\x07").as_bytes());
    assert_eq!(t.cwd(), Some("file:///tmp"));
}

// --- Semantic prompts ---

// Ghostty: Terminal.zig "Terminal: soft wrap with semantic prompt".
#[test]
fn soft_wrap_with_semantic_prompt() {
    let mut t = term(3, 80);
    t.feed(b"\x1b]133;P\x07");
    assert_eq!(t.take_damage(), kimbo_vt::Damage::Full);
    t.feed(b"\x1b]133;P\x07");
    assert_eq!(t.take_damage(), kimbo_vt::Damage::Rows(vec![]));
    t.feed(b"hello");
    assert_eq!(prompt_row(&t, 0), PromptKind::Prompt);
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
}

// Ghostty: Terminal.zig "Terminal: semantic prompt".
#[test]
fn semantic_prompt() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;A\x07hello");
    assert_eq!(cursor(&t), (5, 0));
    assert_eq!(cell_content(&t, 4, 0), SemanticContent::Prompt);
    assert_eq!(prompt_row(&t, 0), PromptKind::Prompt);
    t.feed(b"\x1b]133;I\x07\r\n");
    assert_eq!(cursor(&t), (0, 1));
    t.feed(b"world");
    assert_eq!(cell_content(&t, 4, 1), SemanticContent::Output);
    assert_eq!(prompt_row(&t, 1), PromptKind::None);
}

// Ghostty: Terminal.zig "Terminal: semantic prompt continuations".
#[test]
fn semantic_prompt_continuations() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;A\x07hello");
    assert_eq!(cell_content(&t, 4, 0), SemanticContent::Prompt);
    assert_eq!(prompt_row(&t, 0), PromptKind::Prompt);
    t.feed(b"\r\n\x1b]133;P;k=c\x07");
    assert_eq!(cursor(&t), (0, 1));
    t.feed(b"world");
    assert_eq!(cell_content(&t, 4, 1), SemanticContent::Prompt);
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
}

// Ghostty: Terminal.zig "Terminal: index in prompt mode marks new row as prompt continuation".
#[test]
fn index_in_prompt_mode_marks_continuation() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07hello");
    assert_eq!(prompt_row(&t, 0), PromptKind::Prompt);
    t.feed(b"\r\n");
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
    assert_eq!(t.cursor_semantic_content(), SemanticContent::Prompt);
}

// Ghostty: Terminal.zig "Terminal: index in input mode does not mark new row as prompt".
#[test]
fn index_in_input_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07$ \x1b]133;B\x07echo \\\r\n");
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
    assert_eq!(t.cursor_semantic_content(), SemanticContent::Input);
}

// Ghostty: Terminal.zig "Terminal: index in output mode does not mark new row as prompt".
#[test]
fn index_in_output_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07$ \x1b]133;C\x07out\r\n");
    assert_eq!(prompt_row(&t, 1), PromptKind::None);
    assert_eq!(t.cursor_semantic_content(), SemanticContent::Output);
}

// Ghostty: Terminal.zig "Terminal: OSC133C at x=0 on prompt row clears prompt mark".
#[test]
fn osc133c_at_x0_clears_prompt_mark() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07$ echo \\\r\n");
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
    t.feed(b"\x1b]133;C\x07");
    assert_eq!(prompt_row(&t, 1), PromptKind::None);
}

// Ghostty: Terminal.zig "Terminal: OSC133C at x>0 on prompt row does not clear prompt mark".
#[test]
fn osc133c_past_x0_keeps_prompt_mark() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07$ \r\n\x1b]133;P;k=c\x07> ");
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
    t.feed(b"\x1b]133;C\x07");
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
}

// Ghostty: Terminal.zig "Terminal: multiple newlines in prompt mode marks all rows".
#[test]
fn multiple_newlines_in_prompt_mode() {
    let mut t = term(10, 5);
    t.feed(b"\x1b]133;P\x07line1\r\nline2\r\nline3");
    assert_eq!(prompt_row(&t, 0), PromptKind::Prompt);
    assert_eq!(prompt_row(&t, 1), PromptKind::PromptContinuation);
    assert_eq!(prompt_row(&t, 2), PromptKind::PromptContinuation);
}

#[test]
fn osc133a_click_options() {
    let cases: &[(&str, PromptClick)] = &[
        // Ghostty: Terminal.zig "Terminal: OSC133A click_events=1 sets click to click_events".
        (
            "click_events=1",
            PromptClick::ClickEvents(ClickEvents::Absolute),
        ),
        // Ghostty: Terminal.zig "Terminal: OSC133A click_events=2 sets click to click_events (relative)".
        (
            "click_events=2",
            PromptClick::ClickEvents(ClickEvents::Relative),
        ),
        // Ghostty: Terminal.zig "Terminal: OSC133A click_events=0 does not set click_events".
        ("click_events=0", PromptClick::None),
        // Ghostty: Terminal.zig "Terminal: OSC133A cl option sets click to cl value".
        ("cl=m", PromptClick::Cl(Click::Multiple)),
        // Ghostty: Terminal.zig "Terminal: OSC133A cl=line sets click to line".
        ("cl=line", PromptClick::Cl(Click::Line)),
        // Ghostty: Terminal.zig "Terminal: OSC133A click_events=1 takes priority over cl".
        (
            "click_events=1;cl=m",
            PromptClick::ClickEvents(ClickEvents::Absolute),
        ),
        // Ghostty: Terminal.zig "Terminal: OSC133A click_events=0 falls back to cl".
        ("click_events=0;cl=line", PromptClick::Cl(Click::Line)),
        // Ghostty: Terminal.zig "Terminal: OSC133A no click options leaves click as none".
        ("", PromptClick::None),
    ];
    for (options, want) in cases {
        let mut t = term(10, 5);
        t.feed(format!("\x1b]133;A;{options}\x07").as_bytes());
        assert_eq!(t.prompt_click(), *want, "{options}");
    }
}

// Ghostty: Terminal.zig "Terminal: cursorIsAtPrompt".
#[test]
fn cursor_is_at_prompt() {
    let mut t = term(10, 3);
    assert!(!t.cursor_is_at_prompt());
    t.feed(b"\x1b]133;P\x07");
    assert!(t.cursor_is_at_prompt());
    t.feed(b"$ \x1b]133;B\x07");
    assert!(t.cursor_is_at_prompt());
    t.feed(b"ls\x1b]133;C\x07");
    assert!(t.cursor_is_at_prompt());
    t.feed(b"\n");
    assert!(!t.cursor_is_at_prompt());
    t.feed(b"\n\x1b]133;P\x07");
    assert!(t.cursor_is_at_prompt());
}

// Ghostty: Terminal.zig "Terminal: cursorIsAtPrompt alternate screen".
#[test]
fn cursor_is_at_prompt_alternate_screen() {
    let mut t = term(3, 2);
    assert!(!t.cursor_is_at_prompt());
    t.feed(b"\x1b]133;P\x07");
    assert!(t.cursor_is_at_prompt());
    t.feed(b"\x1b[?1049h");
    assert!(!t.cursor_is_at_prompt());
    t.feed(b"\x1b]133;P\x07");
    assert!(!t.cursor_is_at_prompt());
}

/// The prompt events Ghostty's handler reports, with the decoded command
/// line and the exit code.
#[test]
fn prompt_events() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n");
    t.feed(b"\x1b]133;C;cmdline_url=ls%20-l\x07out\r\n\x1b]133;D;2;err=x\x07");
    t.feed(b"\x1b]133;P;k=r\x07\x1b]133;C;cmdline='bad\x07\x1b]133;L\x07");
    assert_eq!(
        events(&mut t),
        [
            Event::Prompt(PromptEvent::PromptStart(PromptStart::Primary)),
            Event::Prompt(PromptEvent::InputStart),
            Event::Prompt(PromptEvent::OutputStart {
                command: "ls -l".into()
            }),
            Event::Prompt(PromptEvent::CommandEnd {
                exit_code: Some(2),
                err: "x".into()
            }),
            Event::Prompt(PromptEvent::PromptStart(PromptStart::Right)),
            Event::Prompt(PromptEvent::OutputStart {
                command: String::new()
            }),
        ]
    );
}

/// OSC 133;A and 133;L start a fresh line unless the cursor is already at
/// the start of one.
#[test]
fn fresh_line() {
    let mut t = term(10, 5);
    t.feed(b"out\x1b]133;A\x07$ ");
    assert_eq!(plain(&t), "out\n$");
    t.feed(b"\r\x1b]133;L\x07x");
    assert_eq!(plain(&t), "out\nx");
}

/// Kimbo's prompt jumping needs the rows a prompt starts on to stay
/// marked when the shell's output scrolls them into history.
#[test]
fn prompt_rows_scroll_into_history() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07a\r\nb\r\nc\r\n");
    t.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    let d = t.dump();
    let marks: Vec<PromptKind> = d
        .scrollback
        .iter()
        .chain(&d.active)
        .map(|r| r.prompt)
        .collect();
    assert_eq!(marks[0], PromptKind::Prompt);
    assert_eq!(marks[1..4], [PromptKind::None; 3]);
    assert_eq!(*marks.last().unwrap(), PromptKind::Prompt);
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete at prompt not on last row scrolls".
#[test]
fn erase_display_complete_at_prompt_scrolls() {
    let mut t = term(10, 15);
    for _ in 0..10 {
        t.feed(b"x\r\n");
    }
    t.feed(b"\x1b]133;P\x07$ \x1b]133;B\x07");
    t.feed(b"\x1b[1;1H\x1b[2J");
    assert!(!t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete ignores stale prompt on recycled row".
#[test]
fn erase_display_complete_ignores_stale_prompt() {
    let mut t = term(10, 3);
    // OSC 133 seen, then a prompt row scrolled out of a region.
    t.feed(b"\x1b]133;P\x07\x1b]133;C\x07\x1b[2;1H\x1b]133;P\x07\x1b[2;2H\x1b]133;C\x07");
    assert_eq!(prompt_row(&t, 1), PromptKind::Prompt);
    t.feed(b"\x1b[1;1Hhello");
    tb(&mut t, 2, 3);
    pos(&mut t, 3, 1);
    t.feed(b"\n");
    tb(&mut t, 0, 0);
    t.feed(b"\x1b[2J");
    assert!(t.dump().scrollback.is_empty());
}

/// Without any OSC 133, ED 2 never scrolls the screen into history.
#[test]
fn erase_display_complete_without_prompts_does_not_scroll() {
    let mut t = term(10, 3);
    t.feed(b"a\r\nb\x1b[2J");
    assert!(t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: insertLines and deleteLines in margins keep semantic prompt".
#[test]
fn insert_and_delete_lines_in_margins_keep_semantic_prompt() {
    // (sequence, left/right margins, prompt row, row checked after)
    let cases = [
        ("\x1b[L", "\x1b[3;10s", 3, 3),
        ("\x1b[L", "\x1b[1;8s", 2, 3),
        ("\x1b[M", "\x1b[3;10s", 2, 2),
        ("\x1b[M", "\x1b[1;8s", 3, 2),
    ];
    for cross_page in [false, true] {
        for (seq, margins, prompt_y, check_y) in cases {
            let mut t = term(10, 5);
            // Dropped: Ghostty checks that rows 2 and 3 are on different
            // pages; kimbo-vt's page size differs, so this only scrolls
            // the same way (page layout is not observable).
            if cross_page {
                for _ in 0..=kimbo_vt::ROWS_PER_PAGE {
                    t.feed(b"\n");
                }
            }
            t.feed(format!("\x1b[{};1H\x1b]133;A\x07$ \x1b]133;C\x07", prompt_y + 1).as_bytes());
            t.feed(b"\x1b[?69h");
            t.feed(margins.as_bytes());
            t.feed(b"\x1b[3;3H");
            t.feed(seq.as_bytes());
            assert_eq!(
                cell_content(&t, 0, check_y),
                SemanticContent::Prompt,
                "{seq:?} {margins:?}"
            );
            assert_eq!(
                prompt_row(&t, check_y),
                PromptKind::Prompt,
                "{seq:?} {margins:?}"
            );
        }
    }
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete at input-only prompt scrolls".
#[test]
fn erase_display_complete_at_input_only_prompt_scrolls() {
    let mut t = term(10, 15);
    for _ in 0..10 {
        t.feed(b"x\r\n");
    }
    t.feed(b"\x1b]133;B\x07echo hi\r\nmore\x1b[1;1H\x1b[2J");
    assert!(!t.dump().scrollback.is_empty());
}

// Ghostty: Terminal.zig "Terminal: eraseDisplay complete at input prompt copied from alt screen scrolls".
#[test]
fn erase_display_complete_at_input_prompt_copied_from_alt_screen_scrolls() {
    let mut t = term(10, 15);
    for _ in 0..10 {
        t.feed(b"x\r\n");
    }
    t.feed(b"\x1b[?1047h\x1b]133;B\x07\x1b[?1047l");
    assert!(!t.dump().alt_screen);
    t.feed(b"echo hi\r\nmore\x1b[1;1H\x1b[2J");
    assert!(!t.dump().scrollback.is_empty());
}

// --- Resize with a prompt ---

// Ghostty: Terminal.zig "Terminal: resize prompt redraw clears prompts that reflow splits or joins".
#[test]
fn resize_prompt_redraw_clears_split_or_joined_prompts() {
    let two_line = "out\r\n\x1b]133;A;cl=line\x07LLLLLLLLLLLLLLLLLLLR\r\n\
        \x1b]133;P;k=s\x07> \x1b]133;B\x07ls";
    let one_line = "out\r\n\x1b]133;A;cl=line\x07user@host ~/d $ \x1b]133;B\x07echo";
    let bash = "out\r\n\x1b]133;A;redraw=last;cl=line\x07first\r\n\x1b]133;P;k=s\x07abcdefghij";
    let bash_wrapped =
        "out\r\n\x1b]133;A;redraw=last;cl=line\x07first\r\n\x1b]133;P;k=s\x07abcdefghijklmno";
    let cases: &[(&str, u16, u16, &str, u16, u16)] = &[
        (two_line, 20, 15, "out", 4, 2),
        (two_line, 20, 25, "out", 4, 2),
        (one_line, 30, 8, "out", 7, 1),
        (one_line, 30, 40, "out", 20, 1),
        (bash, 12, 6, "out\nfirst", 5, 2),
        (bash_wrapped, 12, 20, "out\nfirst\nabcdefghijkl", 3, 3),
        (bash_wrapped, 12, 6, "out\nfirst\nabcdef\nghijkl", 3, 3),
    ];
    for &(input, cols, new_cols, text, x, y) in cases {
        let mut t = term(cols, 6);
        t.feed(input.as_bytes());
        t.resize(new_cols, 6);
        assert_eq!(screen_text(&t), text, "{cols}->{new_cols}: {input:?}");
        assert_eq!(cursor(&t), (x, y), "{cols}->{new_cols}: {input:?}");
        t.assert_consistent();
    }
}

// Ghostty: Terminal.zig "Terminal: resize prompt redraw keeps the previous prompt when reflow joins rows".
#[test]
fn resize_prompt_redraw_keeps_previous_prompt() {
    let mut t = term(10, 8);
    t.feed(
        b"out\r\n\x1b]133;A;cl=line\x07P1-abcdefghijk$ \x1b]133;B\x07\r\n\
          \x1b]133;D;0\x07\x1b]133;A;cl=line\x07P2-abcdefghijk$ \x1b]133;B\x07ls",
    );
    t.resize(30, 8);
    assert_eq!(plain(&t), "out\nP1-abcdefghijk$");
    let d = t.dump();
    let marks: Vec<PromptKind> = d
        .scrollback
        .iter()
        .chain(&d.active)
        .take(3)
        .map(|r| r.prompt)
        .collect();
    assert_eq!(
        marks,
        [PromptKind::None, PromptKind::Prompt, PromptKind::Prompt]
    );
}

// Ghostty: Terminal.zig "Terminal: resize prompt redraw doesn't pile up prompts when zsh redraws".
#[test]
fn resize_prompt_redraw_does_not_pile_up() {
    let mut t = term(80, 10);
    for (i, cols) in [80u16, 60, 80, 60, 80, 100, 80, 40, 80]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            t.resize(cols, 10);
        }
        let mut s = String::from(if i == 0 {
            "out\r\n"
        } else {
            "\r\r\x1b[A\x1b[J"
        });
        s.push_str("\x1b]133;A;cl=line\x07LEFT");
        s.push_str(&" ".repeat(usize::from(cols) - 9));
        s.push_str("RIGHT\r\n\x1b]133;P;k=s\x07> \x1b]133;B\x07ls");
        t.feed(s.as_bytes());
        let text = plain(&t);
        assert_eq!(text.matches("out").count(), 1, "step {i}");
        assert_eq!(text.matches("LEFT").count(), 1, "step {i}");
        assert_eq!(t.cursor().y, 2, "step {i}");
    }
}

// Ghostty: Screen.zig "Screen: resize more cols with cursor at prompt".
#[test]
fn resize_more_cols_with_cursor_at_prompt() {
    let mut t = term(10, 3);
    t.feed(b"ABCDE\r\n\x1b]133;P\x07> \x1b]133;I\x07echo");
    assert_eq!(plain(&t), "ABCDE\n> echo");
    t.resize(20, 3);
    assert_eq!(cursor(&t), (6, 1));
    assert_eq!(plain(&t), "ABCDE");
}

// Ghostty: Screen.zig "Screen: resize more cols with cursor not at prompt".
#[test]
fn resize_more_cols_with_cursor_not_at_prompt() {
    let mut t = term(10, 3);
    t.feed(b"ABCDE\r\n\x1b]133;P\x07> \x1b]133;I\x07echo\r\noutput");
    assert_eq!(plain(&t), "ABCDE\n> echo\noutput");
    t.resize(20, 3);
    assert_eq!(cursor(&t), (6, 2));
    assert_eq!(plain(&t), "ABCDE\n> echo\noutput");
}

// Ghostty: Screen.zig "Screen: resize with prompt_redraw last clears only one line".
#[test]
fn resize_prompt_redraw_last_clears_one_line() {
    let mut t = term(10, 4);
    t.feed(b"ABCDE\r\n\x1b]133;A;redraw=last\x07> \x1b]133;B\x07hello\r\nworld");
    assert_eq!(plain(&t), "ABCDE\n> hello\nworld");
    t.resize(20, 4);
    assert_eq!(plain(&t), "ABCDE\n> hello");
}

// Ghostty: Screen.zig "Screen: resize with prompt_redraw last multiline prompt clears only last line".
#[test]
fn resize_prompt_redraw_last_multiline() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]133;A;redraw=last\x07");
    t.feed(b"line1\r\n\x1b]133;P;k=c\x07line2\r\n\x1b]133;P;k=c\x07line3");
    assert_eq!(plain(&t), "line1\nline2\nline3");
    t.resize(30, 5);
    assert_eq!(plain(&t), "line1\nline2");
}

// Ghostty: Screen.zig "Screen: resize more cols no reflow preserves semantic prompt".
#[test]
fn resize_no_reflow_preserves_semantic_prompt() {
    let mut t = term_no_scrollback(5, 3);
    // Wraparound off: the primary screen does not reflow.
    t.feed(b"\x1b[?7l1ABCD\r\n\x1b]133;P\x072EFGH\x1b]133;C\x07\r\n3IJKL");
    t.resize(10, 3);
    assert_eq!(plain(&t), "1ABCD\n2EFGH\n3IJKL");
    assert_eq!(prompt_row(&t, 0), PromptKind::None);
    assert_eq!(prompt_row(&t, 1), PromptKind::Prompt);
    assert_eq!(prompt_row(&t, 2), PromptKind::None);
}

/// Task 10's `reflow_keeps_prompt_rows_attached` driven by bytes: the
/// shell marks the prompt with OSC 133, the prompt row wraps, and
/// reflowing keeps the start mark on the row the prompt starts on with
/// its continuation rows marked as continuations.
#[test]
fn reflow_keeps_prompt_rows_attached_from_bytes() {
    let mut t = term(10, 6);
    t.feed(b"output one\r\n\x1b]133;A\x07$ a-long-prompt\x1b]133;C\x07\r\nmore");
    let marks = |t: &Terminal| -> Vec<(String, PromptKind)> {
        let d = t.dump();
        d.scrollback
            .iter()
            .chain(&d.active)
            .map(|r| (r.text(), r.prompt))
            .filter(|(s, _)| !s.is_empty())
            .collect()
    };
    for cols in [4u16, 7, 15, 30, 10] {
        t.resize(cols, 6);
        let m = marks(&t);
        let start = m
            .iter()
            .position(|(s, _)| s.starts_with("$ "))
            .unwrap_or_else(|| panic!("{cols}: {m:?}"));
        assert_eq!(m[start].1, PromptKind::Prompt, "{cols}: {m:?}");
        for (s, k) in &m[..start] {
            assert_eq!(*k, PromptKind::None, "{cols}: {s}");
        }
        let joined: String = m[start..].iter().map(|(s, _)| s.as_str()).collect();
        assert!(joined.starts_with("$ a-long-prompt"), "{cols}: {m:?}");
        let prompt_rows = "$ a-long-prompt".len().div_ceil(usize::from(cols));
        for (s, k) in &m[start + 1..start + prompt_rows] {
            assert_eq!(*k, PromptKind::PromptContinuation, "{cols}: {s}");
        }
        assert_eq!(m.last().unwrap().1, PromptKind::None, "{cols}");
    }
}

/// RIS clears the title, the working directory, the prompt state and the
/// progress report (Ghostty's handler reports the progress removed).
#[test]
fn full_reset_clears_osc_state() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]2;t\x07\x1b]7;/x\x07\x1b]133;A;cl=line\x07");
    events(&mut t);
    t.feed(b"\x1bc");
    assert_eq!(t.title(), "");
    assert_eq!(t.cwd(), None);
    assert_eq!(t.prompt_click(), PromptClick::None);
    assert!(!t.cursor_is_at_prompt());
    assert_eq!(
        events(&mut t),
        [Event::Progress(ProgressReport {
            state: ProgressState::Remove,
            progress: None
        })]
    );
}

// kimbo-vt: OSC 133 `D` ends the command and the cursor writes output
// again (Ghostty's `semanticPrompt` `.end_command`), found by the random
// differential stream.
#[test]
fn osc133d_returns_to_output() {
    let mut t = term(8, 3);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;D;0\x07X");
    assert_eq!(t.cursor_semantic_content(), SemanticContent::Output);
    let d = t.dump();
    assert_eq!(d.active[0].cells[0].semantic, SemanticContent::Prompt);
    assert_eq!(d.active[0].cells[2].semantic, SemanticContent::Output);
}

// kimbo-vt: with the default `Config`, as in libghostty-vt, a resize
// leaves the prompt alone (it reflows like any text); `redraw=1` opts in,
// and a reset (RIS) turns redraw on as Ghostty's `fullReset` does.
#[test]
fn prompt_redraw_is_opt_in_by_default() {
    let feed = b"out\r\n\x1b]133;A\x07$ abcdefghij";
    let mut t = Terminal::new(8, 5, kimbo_vt::Config::default());
    t.feed(feed);
    t.resize(18, 3);
    assert_eq!(plain(&t), "out\n$ abcdefghij");

    let mut t = Terminal::new(8, 5, kimbo_vt::Config::default());
    t.feed(b"out\r\n\x1b]133;A;redraw=1\x07$ abcdefghij");
    t.resize(18, 3);
    assert_eq!(plain(&t), "out");

    let mut t = Terminal::new(8, 5, kimbo_vt::Config::default());
    t.feed(b"\x1bc");
    t.feed(feed);
    t.resize(18, 3);
    assert_eq!(plain(&t), "out");
}

// kimbo-vt: a run of prompt continuations that reaches the top of the
// history has no start; Ghostty's prompt iterator then gives the row it
// started from, so only that row and the ones below are redrawn. Found by
// the random differential stream.
#[test]
fn prompt_redraw_continuations_at_the_top() {
    let mut t = term(6, 4);
    t.feed(b"\x1b]133;A;k=s\x07ab\r\ncd");
    t.resize(8, 4);
    assert_eq!(plain(&t), "ab");
}
