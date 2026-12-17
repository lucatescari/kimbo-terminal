//! Replies, reports and synchronized output against Ghostty.
//!
//! Every case feeds the same bytes to kimbo-vt and to libghostty-vt with the
//! same embedder facts (cell size, colour scheme, device attributes,
//! answerback; see [`Pair`]) and asserts that the bytes written to the pty,
//! the render holds, the pixel size and the grid are equal. The literal
//! bytes of the main replies are asserted against Ghostty's own output first,
//! so a pair that is silent or wrong in the same way cannot pass.
//!
//! The one recorded difference is the XTVERSION name (`differences.toml`,
//! entry `xtversion`). libghostty-vt has no way to set whether the terminal
//! is visible, so the visibility report is only compared in its default
//! state; the other states are checked in kimbo-vt's own tests.

use kimbo_vt::{ColorScheme, Config, DeviceAttributes, Terminal};
use libghostty_vt::report::ColorScheme as GScheme;
use vt_reference::{
    differences, differential_reply, ghostty_pty_output, kimbo_pty_output, Kind, Pair, Status,
};

fn s(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Feed `bytes` to a fresh pair, assert they agree, and return the reply.
fn agree(cols: u16, rows: u16, bytes: &str) -> String {
    let mut p = Pair::new(cols, rows);
    p.feed(bytes.as_bytes());
    s(&p.assert_same(&format!("{bytes:?}")))
}

#[test]
fn xtversion_difference_is_recorded() {
    let entries = differences();
    let e = entries
        .iter()
        .find(|e| e.name == "xtversion")
        .expect("differences.toml records the XTVERSION difference");
    // Approved by the owner on 2026-12-14.
    assert_eq!(e.status, Status::Approved);
    assert_eq!(e.kind, Kind::Reply);
    // Ghostty's own bytes, then the recorded comparison.
    assert_eq!(
        s(&ghostty_pty_output(80, 24, b"\x1b[>q")),
        "\x1bP>|libghostty\x1b\\"
    );
    assert_eq!(
        s(&kimbo_pty_output(80, 24, b"\x1b[>q")),
        format!("\x1bP>|kimbo-vt {}\x1b\\", kimbo_vt::VERSION)
    );
    differential_reply("xtversion", 80, 24, b"\x1b[>q");
    // The same with a parameter, which Ghostty ignores.
    assert_eq!(
        s(&ghostty_pty_output(80, 24, b"\x1b[>0q")),
        "\x1bP>|libghostty\x1b\\"
    );
}

#[test]
fn xtversion_with_the_name_set_matches_ghostty() {
    for name in ["myterm 1.0", "x", "a b c", "kimbo", &"n".repeat(100)] {
        let mut p = Pair::with_config(
            80,
            24,
            Config {
                xtversion: Some(name.to_string()),
                ..Config::default()
            },
        );
        p.feed(b"\x1b[>q");
        assert_eq!(s(&p.assert_same(name)), format!("\x1bP>|{name}\x1b\\"));
    }
    // The length at which Ghostty stops answering.
    for len in [200usize, 255, 256, 257, 280, 281, 282, 283, 300, 1000] {
        let mut p = Pair::with_config(
            80,
            24,
            Config {
                xtversion: Some("a".repeat(len)),
                ..Config::default()
            },
        );
        p.feed(b"\x1b[>q");
        p.assert_same(&format!("xtversion of {len} bytes"));
    }
    // An empty string is "none" in both.
    let mut p = Pair::with_config(
        80,
        24,
        Config {
            xtversion: Some(String::new()),
            ..Config::default()
        },
    );
    p.feed(b"\x1b[>q");
    p.assert_same("empty xtversion");
}

#[test]
fn device_attribute_replies_are_ghosttys_bytes() {
    for (query, want) in [
        ("\x1b[c", "\x1b[?62;22c"),
        ("\x1b[0c", "\x1b[?62;22c"),
        ("\x1b[>c", "\x1b[>1;0;0c"),
        ("\x1b[>0c", "\x1b[>1;0;0c"),
        ("\x1b[=c", "\x1bP!|00000000\x1b\\"),
        ("\x1b[=1c", "\x1bP!|00000000\x1b\\"),
        ("\x1bZ", "\x1b[?62;22c"),
    ] {
        // Ghostty's own reply first, with the embedder answering `None`
        // (its defaults), then kimbo-vt's.
        let mut p = Pair::new(80, 24);
        p.ghostty.feed(query.as_bytes());
        assert_eq!(s(&p.ghostty.take_pty_output()), want, "{query:?}");
        assert_eq!(s(&kimbo_pty_output(80, 24, query.as_bytes())), want);
    }
}

#[test]
fn device_attribute_forms_agree() {
    let queries = [
        "\x1b[c",
        "\x1b[0c",
        "\x1b[1c",
        "\x1b[;c",
        "\x1b[1;2c",
        "\x1b[>c",
        "\x1b[>0c",
        "\x1b[>1c",
        "\x1b[>1;2c",
        "\x1b[=c",
        "\x1b[=0c",
        "\x1b[=1;2c",
        "\x1b[?c",
        "\x1b[<c",
        "\x1b[>=c",
        "\x1b[=>c",
        "\x1b[ c",
        "\x1b[>!c",
        "\x1b[!c",
        "\x1bZ",
        "\x1b Z",
        "\x1b[Z",
        "\x1b[>Z",
        "\x1b[:c",
        "\x1b[1:2c",
        "\x1b[>1:2c",
        "\x1b[99999c",
        "\x1b[c\x1b[>c\x1b[=c\x1bZ",
    ];
    for q in queries {
        agree(80, 24, q);
    }
    // Split at every byte.
    let q = "\x1b[c\x1b[>c\x1b[=c";
    for split in 0..=q.len() {
        let mut p = Pair::new(80, 24);
        p.feed(&q.as_bytes()[..split]);
        p.feed(&q.as_bytes()[split..]);
        p.assert_same("split");
    }
}

#[test]
fn custom_device_attributes_agree() {
    let sets = [
        DeviceAttributes {
            conformance_level: 64,
            features: vec![1, 6, 22],
            device_type: 41,
            firmware_version: 7,
            rom_cartridge: 3,
            unit_id: 0xAABBCCDD,
        },
        DeviceAttributes {
            conformance_level: 62,
            features: vec![22, 52],
            ..DeviceAttributes::default()
        },
        DeviceAttributes {
            conformance_level: 1,
            features: vec![],
            device_type: 0,
            firmware_version: 0,
            rom_cartridge: 0,
            unit_id: 1,
        },
        DeviceAttributes {
            conformance_level: 65535,
            features: (1..=64).collect(),
            device_type: 65535,
            firmware_version: 65535,
            rom_cartridge: 65535,
            unit_id: u32::MAX,
        },
    ];
    for attrs in sets {
        let mut p = Pair::with_config(
            80,
            24,
            Config {
                device_attributes: attrs.clone(),
                ..Config::default()
            },
        );
        p.feed(b"\x1b[c\x1b[>c\x1b[=c\x1bZ");
        let reply = s(&p.assert_same(&format!("{attrs:?}")));
        assert!(reply.starts_with(&format!("\x1b[?{}", attrs.conformance_level)));
    }
}

#[test]
fn device_status_replies_are_ghosttys_bytes() {
    let mut p = Pair::new(80, 24);
    p.feed(b"\x1b[5n");
    assert_eq!(s(&p.ghostty.take_pty_output()), "\x1b[0n");
    p.feed(b"\x1b[5;10H\x1b[6n");
    assert_eq!(s(&p.ghostty.take_pty_output()), "\x1b[5;10R");
    p.feed(b"\x1b[?6n");
    assert_eq!(s(&p.ghostty.take_pty_output()), "\x1b[?5;10;1R");
    p.feed(b"\x1b[?998n");
    assert_eq!(s(&p.ghostty.take_pty_output()), "\x1b[?999;1n");
    // kimbo-vt, same bytes.
    assert_eq!(
        s(&kimbo_pty_output(
            80,
            24,
            b"\x1b[5n\x1b[5;10H\x1b[6n\x1b[?6n\x1b[?998n"
        )),
        "\x1b[0n\x1b[5;10R\x1b[?5;10;1R\x1b[?999;1n"
    );
}

#[test]
fn device_status_forms_agree() {
    let mut queries: Vec<String> = Vec::new();
    for n in (0..=12).chain([995, 996, 997, 998, 999, 1000, 65535]) {
        queries.push(format!("\x1b[{n}n"));
        queries.push(format!("\x1b[?{n}n"));
    }
    for q in [
        "\x1b[n",
        "\x1b[?n",
        "\x1b[5;6n",
        "\x1b[?6;6n",
        "\x1b[6;n",
        "\x1b[;6n",
        "\x1b[>6n",
        "\x1b[>5n",
        "\x1b[ 6n",
        "\x1b[?>6n",
        "\x1b[=6n",
        "\x1b[6:1n",
        "\x1b[06n",
        "\x1b[0006n",
        "\x1b[5n\x1b[5n",
        "\x1b[>n",
        "\x1b[>0n",
        "\x1b[>1n",
        "\x1b[>2n",
    ] {
        queries.push(q.to_string());
    }
    for q in &queries {
        agree(80, 24, q);
    }
}

#[test]
fn cursor_position_reports_agree_at_every_place() {
    let mut p = Pair::new(12, 6);
    for y in 1..=6 {
        for x in 1..=12 {
            p.feed(format!("\x1b[{y};{x}H\x1b[6n\x1b[?6n").as_bytes());
        }
    }
    p.assert_same("every cell");
    // Pending wrap and wide characters.
    for text in [
        "abcdefghijkl\x1b[6n",
        "\u{4e00}\u{4e00}\x1b[6n",
        "a\u{4e00}\x1b[?6n",
    ] {
        agree(12, 6, text);
    }
}

#[test]
fn cursor_position_reports_agree_with_origin_mode_and_margins() {
    let setups = [
        "\x1b[2;5r",
        "\x1b[2;5r\x1b[?6h",
        "\x1b[2;5r\x1b[?6h\x1b[3;1H",
        "\x1b[?69h\x1b[3;8s",
        "\x1b[?69h\x1b[3;8s\x1b[?6h",
        "\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[?6h\x1b[2;3H",
        "\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[?6h\x1b[99;99H",
        "\x1b[2;5r\x1b[?6h\x1b[?6l",
        "\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[?6h\x1b[?69l",
        "\x1b[?6h\x1b[1;1H\x1b[2;5r\x1b[10;1H",
    ];
    for setup in setups {
        for tail in [
            "\x1b[6n",
            "\x1b[?6n",
            "\x1b[1;1H\x1b[6n",
            "\x1b[3;4H\x1b[?6n",
        ] {
            agree(12, 8, &format!("{setup}{tail}"));
        }
    }
}

#[test]
fn mode_reports_agree_for_every_number() {
    let numbers: Vec<u16> = (0..=1100)
        .chain(1900..=2100)
        .chain(5500..=5530)
        .chain(32760..=32800)
        .chain(32880..=32890)
        .chain(65530..=65535)
        .collect();
    // Fresh terminal.
    let mut p = Pair::new(80, 24);
    for &n in &numbers {
        p.feed(format!("\x1b[{n}$p\x1b[?{n}$p").as_bytes());
    }
    p.assert_same("fresh");
    // Each mode set, queried, then reset and queried. Setting arbitrary
    // modes moves the cursor and screens; the engines must agree on that
    // too.
    let mut p = Pair::new(80, 24);
    for &n in &numbers {
        p.feed(format!("\x1b[?{n}h\x1b[?{n}$p\x1b[?{n}l\x1b[?{n}$p").as_bytes());
        p.feed(format!("\x1b[{n}h\x1b[{n}$p\x1b[{n}l\x1b[{n}$p").as_bytes());
        p.assert_same(&format!("mode {n}"));
    }
}

#[test]
fn mode_reports_are_ghosttys_bytes() {
    for (query, want) in [
        ("\x1b[?1$p", "\x1b[?1;2$y"),
        ("\x1b[?7$p", "\x1b[?7;1$y"),
        ("\x1b[4$p", "\x1b[4;2$y"),
        ("\x1b[4h\x1b[4$p", "\x1b[4;1$y"),
        ("\x1b[?117$p", "\x1b[?117;4$y"),
        ("\x1b[1$p", "\x1b[1;4$y"),
        ("\x1b[9$p", "\x1b[9;0$y"),
        ("\x1b[?9999$p", "\x1b[?9999;0$y"),
        ("\x1b[32772$p", "\x1b[32772;0$y"),
        ("\x1b[?32885$p", "\x1b[?32885;0$y"),
        ("\x1b[?65535$p", "\x1b[?65535;0$y"),
        ("\x1b[?2026$p", "\x1b[?2026;2$y"),
        ("\x1b[?2027$p", "\x1b[?2027;1$y"),
        ("\x1b[?5522$p", "\x1b[?5522;0$y"),
    ] {
        let mut p = Pair::new(80, 24);
        p.ghostty.feed(query.as_bytes());
        assert_eq!(s(&p.ghostty.take_pty_output()), want, "{query:?}");
        assert_eq!(
            s(&kimbo_pty_output(80, 24, query.as_bytes())),
            want,
            "{query:?}"
        );
    }
}

#[test]
fn mode_report_forms_agree() {
    for q in [
        "\x1b[4p",
        "\x1b[?4p",
        "\x1b[4!p",
        "\x1b[4 p",
        "\x1b[>4$p",
        "\x1b[?4!p",
        "\x1b[$p",
        "\x1b[?$p",
        "\x1b[4;20$p",
        "\x1b[?4;7$p",
        "\x1b[4:20$p",
        "\x1b[?4:20$p",
        "\x1b[04$p",
        "\x1b[?0007$p",
        "\x1b[;$p",
        "\x1b[?;$p",
        "\x1b[=7$p",
        "\x1b[<7$p",
        "\x1b[$$p",
        "\x1b[?$$p",
        "\x1b[??7$p",
        "\x1b[$?7p",
        "\x1b[!p",
        "\x1b[7$q",
        "\x1b[7$ p",
        "\x1b[99999$p",
        "\x1b[?99999$p",
        "\x1b[7$\x1b[7$p",
    ] {
        agree(80, 24, q);
    }
}

#[test]
fn mode_reports_follow_save_restore_and_resets() {
    for seq in [
        "\x1b[?2004h\x1b[?2004s\x1b[?2004l\x1b[?2004$p\x1b[?2004r\x1b[?2004$p",
        "\x1b[?25l\x1b[!p\x1b[?25$p",
        "\x1b[4h\x1bc\x1b[4$p",
        "\x1b[?1049h\x1b[?1049$p\x1b[?47$p\x1b[?1047$p",
        "\x1b[?3h\x1b[?3$p",
        "\x1b[?40h\x1b[?3h\x1b[?3$p\x1b[?40$p",
        "\x1b[?2031h\x1b[?2031$p\x1bc\x1b[?2031$p",
        "\x1b[?2027l\x1b[?2027$p\x1bc\x1b[?2027$p",
        "\x1b[?2048h\x1b[?2048$p",
        "\x1b[?2033h\x1b[?2033$p",
    ] {
        agree(80, 24, seq);
    }
}

#[test]
fn size_reports_are_ghosttys_bytes() {
    let mut p = Pair::new(80, 24);
    p.set_cell_size(9, 18);
    p.feed(b"\x1b[14t\x1b[16t\x1b[18t\x1b[19t");
    assert_eq!(
        s(&p.ghostty.take_pty_output()),
        "\x1b[4;432;720t\x1b[6;18;9t\x1b[8;24;80t\x1b[9;24;80t"
    );
    // kimbo-vt, same state.
    let mut t = Terminal::new(80, 24, Config::default());
    t.set_cell_pixel_size(9, 18);
    t.feed(b"\x1b[14t\x1b[16t\x1b[18t\x1b[19t");
    assert_eq!(
        s(&t.take_pty_output()),
        "\x1b[4;432;720t\x1b[6;18;9t\x1b[8;24;80t\x1b[9;24;80t"
    );
}

#[test]
fn size_report_forms_agree() {
    let mut forms: Vec<String> = Vec::new();
    for n in (0..=30).chain([100, 65535]) {
        forms.push(format!("\x1b[{n}t"));
        forms.push(format!("\x1b[{n};1t"));
        forms.push(format!("\x1b[{n};0;1t"));
        forms.push(format!("\x1b[{n};2;5t"));
        forms.push(format!("\x1b[{n};0;5;6t"));
        forms.push(format!("\x1b[?{n}t"));
        forms.push(format!("\x1b[{n} t"));
    }
    forms.push("\x1b[t".into());
    forms.push("\x1b[;t".into());
    forms.push("\x1b[14;;t".into());
    for cell in [(9u16, 18u16), (0, 0), (1, 1), (65535, 65535), (7, 0)] {
        let mut p = Pair::new(80, 24);
        p.set_cell_size(cell.0, cell.1);
        for f in &forms {
            p.feed(f.as_bytes());
        }
        p.assert_same(&format!("cell {cell:?}"));
    }
}

#[test]
fn size_reports_follow_resize() {
    let mut p = Pair::new(80, 24);
    p.set_cell_size(9, 18);
    for (cols, rows, cw, ch) in [
        (100, 40, 9, 18),
        (1, 1, 1, 1),
        (200, 60, 7, 14),
        (80, 24, 0, 0),
    ] {
        p.resize_with_cell_size(cols, rows, cw, ch);
        p.feed(b"\x1b[14t\x1b[16t\x1b[18t\x1b[19t");
        p.assert_same(&format!("{cols}x{rows} cells {cw}x{ch}"));
    }
    // A plain resize keeps the stored cell size in both.
    p.resize_with_cell_size(80, 24, 9, 18);
    p.kimbo.resize(50, 10);
    p.ghostty.resize(50, 10);
    p.feed(b"\x1b[14t");
    p.assert_same("plain resize");
}

#[test]
fn resize_pixel_dimensions_agree_including_saturation() {
    for (cols, rows, cw, ch) in [
        (10u16, 5u16, 9u32, 18u32),
        (2, 3, u32::MAX, u32::MAX),
        (3, 2, 2_000_000_000, 2_000_000_000),
        (10, 5, 0, 0),
        (1, 1, 1, 1),
        (300, 200, 4_000_000, 22_000_000),
    ] {
        let mut p = Pair::new(2, 2);
        p.resize_with_cell_size(cols, rows, cw, ch);
        p.assert_same(&format!("{cols}x{rows} cells {cw}x{ch}"));
        assert_eq!(p.kimbo.pixel_size(), p.ghostty.pixel_size());
    }
    // A zero dimension changes nothing, pixels included.
    let mut p = Pair::new(10, 5);
    p.resize_with_cell_size(10, 5, 9, 18);
    p.kimbo.resize_with_cell_size(0, 5, 5, 5);
    p.ghostty.resize_with_cell_size(0, 5, 5, 5);
    p.kimbo.resize_with_cell_size(10, 0, 5, 5);
    p.ghostty.resize_with_cell_size(10, 0, 5, 5);
    p.assert_same("zero dimension");
    assert_eq!(p.kimbo.pixel_size(), (90, 90));
}

#[test]
fn in_band_size_reports_agree() {
    // Ghostty's bytes for the report on enabling and on resizing.
    let mut g = Pair::new(100, 40);
    g.set_cell_size(9, 18);
    g.ghostty.feed(b"\x1b[?2048h");
    assert_eq!(s(&g.ghostty.take_pty_output()), "\x1b[48;40;100;720;900t");
    g.ghostty.resize_with_cell_size(80, 24, 9, 18);
    assert_eq!(s(&g.ghostty.take_pty_output()), "\x1b[48;24;80;432;720t");

    let mut p = Pair::new(100, 40);
    p.set_cell_size(9, 18);
    p.feed(b"\x1b[?2048h");
    p.assert_same("enable");
    p.resize_with_cell_size(80, 24, 9, 18);
    p.assert_same("resize");
    p.resize_with_cell_size(80, 24, 10, 20);
    p.assert_same("same size, new cells");
    p.feed(b"\x1b[?2048$p\x1b[?2048l");
    p.resize_with_cell_size(10, 10, 9, 18);
    p.assert_same("after disabling");
    // With no cell size known (zero) the report still goes out.
    let mut p = Pair::new(100, 40);
    p.feed(b"\x1b[?2048h");
    p.resize_with_cell_size(20, 10, 0, 0);
    p.assert_same("zero cell");
    // Save and restore of the mode, and a reset.
    let mut p = Pair::new(100, 40);
    p.set_cell_size(9, 18);
    p.feed(b"\x1b[?2048s\x1b[?2048h\x1b[?2048r\x1b[?2048h\x1b[?2048s\x1b[?2048l\x1b[?2048r");
    p.assert_same("save and restore");
    p.feed(b"\x1bc\x1b[?2048$p");
    p.assert_same("reset");
}

#[test]
fn title_reports_agree() {
    for enabled in [false, true] {
        let mut p = Pair::with_config(
            80,
            24,
            Config {
                title_report: enabled,
                ..Config::default()
            },
        );
        for seq in [
            "\x1b[21t",
            "\x1b]2;hello\x07\x1b[21t",
            "\x1b]0;with space \u{e9}\x07\x1b[21t",
            "\x1b]2;\x07\x1b[21t",
            "\x1b[21;1t",
            "\x1b[21;0t",
            "\x1b[22;0t\x1b[21t",
            "\x1b[23;0t\x1b[21t",
            "\x1bc\x1b[21t",
        ] {
            p.feed(seq.as_bytes());
        }
        let reply = s(&p.assert_same(&format!("title report {enabled}")));
        assert_eq!(!reply.is_empty(), enabled, "{reply:?}");
    }
    // The title in Ghostty's own bytes.
    let mut p = Pair::with_config(
        80,
        24,
        Config {
            title_report: true,
            ..Config::default()
        },
    );
    p.feed(b"\x1b]2;hello\x07\x1b[21t");
    assert_eq!(s(&p.assert_same("title")), "\x1b]lhello\x1b\\");
    // A long title (cut at 1024 bytes).
    let long = format!("\x1b]2;{}\x07\x1b[21t", "t".repeat(3000));
    p.feed(long.as_bytes());
    p.assert_same("long title");
}

#[test]
fn push_pop_and_window_resize_sequences_agree() {
    for seq in [
        "\x1b[22;0t",
        "\x1b[22;1t",
        "\x1b[22;2t",
        "\x1b[22;0;5t",
        "\x1b[22;3t",
        "\x1b[22t",
        "\x1b[22;0;5;6t",
        "\x1b[23;0t",
        "\x1b[23;1t",
        "\x1b[23;2t",
        "\x1b[23;0;5t",
        "\x1b[23t",
        "\x1b[8;40;120t",
        "\x1b[8;;100t",
        "\x1b[8;30t",
        "\x1b[8t",
        "\x1b[8;30;100;1t",
        "\x1b[1t",
        "\x1b[2t",
        "\x1b[3;4;5t",
        "\x1b[4;100;200t",
        "\x1b[5t",
        "\x1b[6t",
        "\x1b[7t",
        "\x1b[9;1t",
        "\x1b[10;1t",
        "\x1b[11t",
        "\x1b[13t",
        "\x1b[15t",
        "\x1b[17t",
        "\x1b[20t",
    ] {
        let mut p = Pair::new(40, 10);
        p.feed(b"\x1b]2;kept\x07abc");
        p.feed(seq.as_bytes());
        p.assert_same(seq);
    }
}

#[test]
fn colour_scheme_replies_agree() {
    // Ghostty's encoder, the literal bytes, then both engines.
    let mut buf = [0u8; 16];
    let n = GScheme::Dark.encode(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"\x1b[?997;1n");
    let n = GScheme::Light.encode(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"\x1b[?997;2n");

    // No scheme: the query is ignored by both.
    let mut p = Pair::new(80, 24);
    p.feed(b"\x1b[?996n");
    assert_eq!(p.assert_same("no scheme"), b"");
    p.set_color_scheme(ColorScheme::Dark);
    p.feed(b"\x1b[?996n");
    assert_eq!(s(&p.assert_same("dark")), "\x1b[?997;1n");
    p.set_color_scheme(ColorScheme::Light);
    p.feed(b"\x1b[?996n\x1b[?996;1n\x1b[996n\x1b[?996;996n");
    assert_eq!(s(&p.assert_same("light")), "\x1b[?997;2n");
}

#[test]
fn visibility_replies_agree_in_the_default_state() {
    // libghostty-vt cannot change visibility, so only the default is
    // compared.
    let mut p = Pair::new(80, 24);
    p.feed(b"\x1b[?998n");
    assert_eq!(s(&p.assert_same("query")), "\x1b[?999;1n");
    p.feed(b"\x1b[?2033h");
    assert_eq!(s(&p.assert_same("enable")), "\x1b[?999;1n");
    p.feed(b"\x1b[?2033$p\x1b[?2033l\x1b[?2033$p\x1b[?998;1n\x1b[?998;998n");
    p.assert_same("after");
}

#[test]
fn enquiry_replies_agree() {
    assert_eq!(agree(80, 24, "\x05"), "");
    for answer in [
        "kimbo",
        "x",
        &"y".repeat(255),
        &"z".repeat(256),
        &"w".repeat(300),
    ] {
        let mut p = Pair::with_config(
            80,
            24,
            Config {
                answerback: answer.as_bytes().to_vec(),
                ..Config::default()
            },
        );
        p.feed(b"a\x05b\x05");
        p.assert_same(&format!("answerback of {} bytes", answer.len()));
    }
}

#[test]
fn synchronized_output_agrees() {
    let sequences: &[&str] = &[
        "\x1b[?2026h",
        "\x1b[?2026h\x1b[?2026h",
        "\x1b[?2026l",
        "\x1b[?2026h\x1b[?2026l\x1b[?2026l",
        "\x1b[?2026h\x1b[?2026l\x1b[?2026h",
        "\x1b[?2026h\x1b[?2026$p\x1b[?2026l\x1b[?2026$p",
        "\x1b[?2026s\x1b[?2026h\x1b[?2026r",
        "\x1b[?2026h\x1b[?2026s\x1b[?2026l\x1b[?2026r",
        "\x1b[?2026h\x1b[?2026s\x1b[?2026r",
        "\x1b[?2026r",
        "\x1b[?2026s\x1b[?2026r",
        "\x1b[?2026h\x1b[!p",
        "\x1b[?2026h\x1bc",
        "\x1b[?2026h\x1bc\x1bc",
        "\x1b[?2026hhello\x1b[?2026l",
        "\x1b[?2026h\x1b[?1049h\x1b[?2026l\x1b[?1049l",
        "\x1b[?2026h\x1b[?1049h\x1bc",
        "\x1b[?2026;1000h\x1b[?2026;1000l",
        "\x1b[?2026h\x1b[?3h\x1b[?3l",
        "\x1b[?40h\x1b[?2026h\x1b[?3h",
        "\x1b[?2026h\x1b[?3h",
        "\x1b[2026h\x1b[2026$p",
        "\x1b[?2026:1h",
    ];
    for seq in sequences {
        let mut p = Pair::new(20, 6);
        p.feed(seq.as_bytes());
        p.assert_same(seq);
    }
}

#[test]
fn synchronized_output_resizes_agree() {
    let steps: &[(u16, u16)] = &[(20, 6), (30, 6), (20, 8), (5, 3), (20, 6)];
    for &(c, r) in steps {
        let mut p = Pair::new(20, 6);
        p.feed(b"\x1b[?2026hxyz");
        p.assert_same("hold");
        p.resize_with_cell_size(c, r, 9, 18);
        p.assert_same(&format!("resize to {c}x{r}"));
        assert!(!p.kimbo.synchronized());
        // No hold: no event.
        p.resize_with_cell_size(c, r, 9, 18);
        p.assert_same("again");
    }
    // A hold after a resize works as before.
    let mut p = Pair::new(20, 6);
    p.feed(b"\x1b[?2026h");
    p.resize_with_cell_size(10, 4, 9, 18);
    p.feed(b"\x1b[?2026h\x1b[?2026l");
    p.assert_same("hold after resize");
}

#[test]
fn status_display_agrees() {
    for seq in [
        "\x1b[1$}abc",
        "\x1b[1$}abc\x1b[0$}def",
        "\x1b[1$}ab\r\ncd\x1b[0$}ef",
        "\x1b[1$}\u{4e00}\u{e9}\x1b[0$}\u{4e00}",
        "\x1b[2$}abc",
        "\x1b[$}abc",
        "\x1b[0;1$}abc",
        "\x1b[1$}\x1bcabc",
        "\x1b[1$}\x1b[!pabc",
        "abc\x1b[1$}def\x1b[6n\x1b[0$}ghi",
        "\x1b[1$}\x1b(0abc\x1b[0$}",
        "a\x1b[1$}\x1b[3bxyz",
        "\x1b[1$}\x1b[?1049habc\x1b[?1049l",
        "\x1b[1$ }abc",
        "\x1b[1$}\x1b[2J\x1b[Habc",
    ] {
        let mut p = Pair::new(12, 4);
        p.feed(seq.as_bytes());
        p.assert_same(seq);
    }
}

/// A small deterministic generator for the mixed stream.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
}

#[test]
fn mixed_query_streams_agree() {
    let pieces: &[&str] = &[
        "hello",
        "\r\n",
        "\x1b[c",
        "\x1b[>c",
        "\x1b[=c",
        "\x1b[5n",
        "\x1b[6n",
        "\x1b[?6n",
        "\x1b[?996n",
        "\x1b[?998n",
        "\x1b[14t",
        "\x1b[16t",
        "\x1b[18t",
        "\x1b[19t",
        "\x1b[21t",
        "\x1b[22;0t",
        "\x1b[23;0t",
        "\x1b[>q",
        "\x05",
        "\x1b[?2026h",
        "\x1b[?2026l",
        "\x1b[?2026$p",
        "\x1b[?7$p",
        "\x1b[4$p",
        "\x1b[?1h",
        "\x1b[?1l",
        "\x1b[?2048h",
        "\x1b[?2048l",
        "\x1b[?2031h",
        "\x1b[?2031l",
        "\x1b[?2033h",
        "\x1b[?2033l",
        "\x1b[2;4r",
        "\x1b[?6h",
        "\x1b[?6l",
        "\x1b[3;3H",
        "\x1b[1$}",
        "\x1b[0$}",
        "\x1b[!p",
        "\x1bc",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b]2;t\x07",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b[?25l",
        "\x1b[?25h",
        "\x1b[?2026s",
        "\x1b[?2026r",
        "\x1b[?9999$p",
        "\x1b[999$p",
        "\x1b[8;5;5t",
    ];
    let mut rng = Lcg(0x5eed);
    for case in 0..300 {
        let mut p = Pair::with_config(
            20,
            6,
            Config {
                title_report: case % 2 == 0,
                ..Config::default()
            },
        );
        p.set_cell_size(8 + (case % 5) as u16, 16);
        p.set_color_scheme(if case % 3 == 0 {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        });
        let mut input = String::new();
        for _ in 0..40 {
            input.push_str(pieces[rng.next() % pieces.len()]);
        }
        p.feed(input.as_bytes());
        p.assert_same(&format!("case {case}: {input:?}"));
        if case % 7 == 0 {
            p.resize_with_cell_size(12, 5, 8, 16);
            p.assert_same(&format!("case {case} resized"));
        }
    }
}
