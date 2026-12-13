//! Differential cases for SGR, the palette and the colour OSCs (Task 8),
//! through kimbo-vt and Ghostty.
//!
//! Cells keep palette indices in both engines, so the dump compares what the
//! program set; it also carries the 256-colour palette and the foreground,
//! background and cursor colours in effect, so a palette change is compared
//! as a value (see `kimbo_vt::dump`). Replies to colour queries are compared
//! as the bytes each engine writes to the pty. A case that differs belongs in
//! `differences.toml`, not here.

use vt_reference::{differential_case, ghostty_pty_output, kimbo_pty_output};

fn case(name: &str, bytes: &str) {
    differential_case(name, 20, 4, bytes.as_bytes());
}

/// A pen with every kind of state, so a case shows what it changes and what
/// it leaves alone.
const PEN: &str = "\x1b[1;3;4;31;42;58;5;9;53m";

/// Both engines write the same bytes to the pty.
fn reply_case(name: &str, bytes: &str) {
    let kimbo = kimbo_pty_output(20, 4, bytes.as_bytes());
    let ghostty = ghostty_pty_output(20, 4, bytes.as_bytes());
    assert_eq!(
        String::from_utf8_lossy(&kimbo),
        String::from_utf8_lossy(&ghostty),
        "reply case {name:?}: kimbo vs ghostty"
    );
}

#[test]
fn sgr_every_single_parameter() {
    for n in 0..=110u16 {
        case(&format!("SGR {n} fresh pen"), &format!("\x1b[{n}mXY"));
        case(
            &format!("SGR {n} loaded pen"),
            &format!("{PEN}A\x1b[{n}mXY"),
        );
    }
    // Values past the table.
    for n in [111u16, 150, 255, 256, 1000, 65535] {
        case(&format!("SGR {n} large"), &format!("{PEN}\x1b[{n}mXY"));
    }
}

#[test]
fn sgr_underline_sub_parameters() {
    for sub in 0..=9u16 {
        case(&format!("SGR 4:{sub}"), &format!("\x1b[4:{sub}mXY"));
        case(
            &format!("SGR 4:{sub} on pen"),
            &format!("{PEN}\x1b[4:{sub}mXY"),
        );
    }
    for (i, seq) in [
        "\x1b[4:m",
        "\x1b[4::3mXY",
        "\x1b[4:3:1mXY",
        "\x1b[4:3:1;1mXY",
        "\x1b[4:2;1mXY",
        "\x1b[4;2;1mXY",
        "\x1b[4:3:4:5mXY",
        "\x1b[4:4:3mXY",
        "\x1b[4:4:3;1mXY",
        "\x1b[4:38:5:9mXY",
        "\x1b[4:58:2:1:2:3mXY",
        "\x1b[4:3:3:3;4mXY",
        "\x1b[4:3;4:0mXY",
        "\x1b[24;4:5mXY",
        "\x1b[21;4mXY",
        "\x1b[4:3;21mXY",
        "\x1b[4:3;24mXY",
        "\x1b[0:4mXY",
        "\x1b[0:4;1mXY",
        "\x1b[1:2;3mXY",
        "\x1b[1:2:3;3mXY",
        "\x1b[22:1mXY",
    ]
    .iter()
    .enumerate()
    {
        case(&format!("SGR underline form {i}"), seq);
        case(
            &format!("SGR underline form {i} on pen"),
            &format!("{PEN}{seq}"),
        );
    }
}

#[test]
fn sgr_extended_colours() {
    let forms = [
        // 256-colour, semicolon and colon.
        "38;5;0",
        "38;5;255",
        "38;5;256",
        "38;5;999",
        "38;5",
        "38;5;",
        "38:5:17",
        "38:5:300",
        "38:5",
        "38:5:1:2",
        "38:5:1;2",
        "48;5;200",
        "48:5:9",
        "58;5;77",
        "58:5:77",
        "58;5",
        // Direct colour, semicolon.
        "38;2;1;2;3",
        "38;2;1;2",
        "38;2;1",
        "38;2",
        "38;2;255;255;255",
        "38;2;256;257;258",
        "38;2;1;2;3;4",
        "38;2;;;",
        "38;2;1;;3",
        "48;2;4;5;6",
        "58;2;7;8;9",
        "38;2;0;0;0;1",
        // Direct colour, colon, with and without the colour space.
        "38:2:1:2:3",
        "38:2::1:2:3",
        "38:2:0:1:2:3",
        "38:2:9:1:2:3",
        "38:2:1:2",
        "38:2:1",
        "38:2",
        "38:2:0:1:2:3:4",
        "38:2:1:2:3:4",
        "38:2:::",
        "38:2::1:2:",
        "48:2:1:2:3",
        "48:2::4:5:6",
        "58:2:1:2:3",
        "58:2::7:8:9",
        "58:2:0:1:2:3:4",
        // Mixed.
        "38:2:1:2:3;4",
        "38:2:0:1:2:3;4",
        "38;2:1:2:3",
        "38:2;1;2;3",
        "38:5;7",
        "38;5:7",
        "38:7",
        "38:",
        "38:;1",
        "38",
        "48",
        "58",
        "38;7",
        "38;1;2;3",
        "38:1:2:3",
        // Unknown sub-parameters after known ones.
        "1;38:5:9;3",
        "1;38:2:1:2:3;3",
        "1;38:2:0:1:2:3;3",
        "1;38;2;1;2;3;3",
        // Trailing colons.
        "58:4:",
        "58:4",
        "58:5:",
        "58:2:1:2:3:",
        "38:5:1:",
        "4:",
        "38:2:1:2:3:",
        // Several colours in one sequence.
        "4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136",
        "4:3;38:2::51:51:51;48:2::170:170:170;58:2::255:97:136",
        "38;5;1;48;5;2;58;5;3",
        "38;5;1;39;48;5;2;49;58;5;3;59",
    ];
    for (i, f) in forms.iter().enumerate() {
        case(&format!("SGR colours {i} {f}"), &format!("\x1b[{f}mXY"));
        case(
            &format!("SGR colours {i} on pen {f}"),
            &format!("{PEN}\x1b[{f}mXY"),
        );
    }
}

#[test]
fn sgr_resets_and_combinations() {
    for (i, seq) in [
        "\x1b[m",
        "\x1b[0m",
        "\x1b[;m",
        "\x1b[;;m",
        "\x1b[;1m",
        "\x1b[1;m",
        "\x1b[1;;3m",
        "\x1b[0;1m",
        "\x1b[1;0m",
        "\x1b[1;2;22m",
        "\x1b[1;2;3;4;5;7;8;9;53;31;42;58;5;7m",
        "\x1b[22;23;24;25;27;28;29;55;39;49;59m",
        "\x1b[1m\x1b[22m",
        "\x1b[2m\x1b[22m",
        "\x1b[1;2m\x1b[22m",
        "\x1b[5m\x1b[6m\x1b[25m",
        "\x1b[53m\x1b[55m",
        "\x1b[21m\x1b[24m",
        "\x1b[4m\x1b[21m",
        "\x1b[21m\x1b[4m",
        "\x1b[9;29;9m",
        "\x1b[8;28;8m",
        "\x1b[?4m",
        "\x1b[>4m",
        "\x1b[>4;1m",
        "\x1b[!4m",
        "\x1b[ 4m",
        "\x1b[$4m",
        "\x1b[1:m",
        "\x1b[:1m",
        "\x1b[1;:2m",
    ]
    .iter()
    .enumerate()
    {
        case(&format!("SGR combination {i}"), &format!("{PEN}A{seq}XY"));
        case(&format!("SGR combination {i} fresh"), &format!("{seq}XY"));
    }
}

#[test]
fn sgr_with_many_parameters() {
    // Up to and past the parameter limit.
    for n in [10usize, 16, 17, 18, 23, 24, 25, 30, 100] {
        let params: Vec<String> = (0..n).map(|i| ((i % 7) + 1).to_string()).collect();
        case(
            &format!("SGR {n} parameters"),
            &format!("\x1b[{}mXY", params.join(";")),
        );
        let mut with_color = params.clone();
        with_color.extend(["38", "2", "9", "8", "7"].map(String::from));
        case(
            &format!("SGR {n} parameters then colour"),
            &format!("\x1b[{}mXY", with_color.join(";")),
        );
    }
    case(
        "SGR 18 parameters ending in unset",
        "\x1b[4:3;38;2;51;51;51;48;2;170;170;170;58;2;255;97;136;0mXY",
    );
}

#[test]
fn sgr_on_erased_and_scrolled_cells() {
    // The pen's background colours blank cells; palette and direct kinds.
    case("SGR bg on erase palette", "\x1b[44m\x1b[2J");
    case("SGR bg on erase direct", "\x1b[48;2;1;2;3m\x1b[2J");
    case("SGR bg on erase line", "\x1b[41mabc\x1b[2K\x1b[1;5H\x1b[K");
    case("SGR bg on scroll", "\x1b[42mA\r\nB\r\nC\r\nD\r\nE\r\nF");
    case("SGR bg on ECH", "abcdef\x1b[1;2H\x1b[45m\x1b[3X");
}

#[test]
fn osc_4_set_forms() {
    for (i, spec) in [
        "red",
        "Red",
        "RED",
        "lawn green",
        "LawnGreen",
        " forest green ",
        "rgb:ff/00/00",
        "rgb:f/0/0",
        "rgb:fff/000/000",
        "rgb:ffff/0000/0000",
        "rgb:7f/a0a0/0",
        "rgb:12345/0/0",
        "rgbi:1.0/0/0",
        "rgbi:0.5/0.25/1",
        "rgbi:2/0/0",
        "rgbi:.5/.5/.5",
        "#f00",
        "#ff0000",
        "#fff000000",
        "#ffff00000000",
        "ff0000",
        "f00",
        "#gg0000",
        "#ff00",
        "nosuchcolor",
        "rgb:",
        "rgb:a/b",
        "?",
        "",
    ]
    .iter()
    .enumerate()
    {
        case(
            &format!("OSC 4 spec {i} BEL"),
            &format!("\x1b]4;1;{spec}\x07"),
        );
        case(
            &format!("OSC 4 spec {i} ST"),
            &format!("\x1b]4;200;{spec}\x1b\\"),
        );
        case(&format!("OSC 10 spec {i}"), &format!("\x1b]10;{spec}\x07"));
    }
}

#[test]
fn osc_4_and_friends_sequences() {
    for (i, osc) in [
        // Indexes and pairs.
        "4;0;red",
        "4;255;red",
        "4;256;red",
        "4;259;red",
        "4;260;red",
        "4;261;red",
        "4;511;red",
        "4;512;red",
        "4;0;red;1;blue;2;green",
        "4;0;red;0;blue",
        "4;0;red;300;blue;2;green",
        "4;0;red;1;nosuch;2;green",
        "4;0;red;1",
        "4;0;red;",
        "4;;0;red",
        "4;0;;red",
        "4;;",
        "4;",
        "4",
        "4;00;red",
        "4;+1;red",
        "4;-1;red",
        "4;0x1;red",
        "4;1_0;red",
        "4;1;rgb:ff/00/00;2;?;3;rgb:00/ff/00",
        "4;0;?",
        "4;256;?",
        // OSC 5 and the special colours.
        "5;0;red",
        "5;4;red",
        "5;5;red",
        "5;0;?",
        "5;256;red",
        // Resets.
        "104",
        "104;",
        "104;1",
        "104;1;2;3",
        "104;1;;3",
        "104;999",
        "104;999;1",
        "104;ff",
        "104;256",
        "104;260",
        "104;261",
        "105",
        "105;0",
        "105;9",
        // Dynamic colours.
        "10;red",
        "11;red",
        "12;red",
        "13;red",
        "19;red",
        "10;red;blue",
        "10;red;blue;green",
        "10;red;blue;green;white;black;white;black;white;black",
        "10;red;nosuch;blue",
        "10;?;red",
        "11;red;blue",
        "12;red;blue",
        "10;",
        "10",
        "10;;red",
        "10;red;;blue",
        "10; red ",
        "110",
        "110;",
        "110;;",
        "110;1",
        "110 ",
        "111",
        "112",
        "113",
        "119",
        "120",
        "100",
        "110;red",
    ]
    .iter()
    .enumerate()
    {
        case(
            &format!("OSC form {i} fresh BEL"),
            &format!("\x1b]{osc}\x07"),
        );
        case(
            &format!("OSC form {i} after set ST"),
            &format!(
                "\x1b]4;0;red;1;green;2;blue;200;#123456\x07\x1b]10;#010203\x07\x1b]11;#040506\x07\x1b]12;#070809\x07\x1b]{osc}\x1b\\"
            ),
        );
    }
}

#[test]
fn osc_colour_interactions() {
    case(
        "OSC set then DECSTR",
        "\x1b]4;1;red;200;blue\x07\x1b]10;#010203\x07\x1b[!p",
    );
    case(
        "OSC set then RIS",
        "\x1b]4;1;red;200;blue\x07\x1b]10;#010203\x07\x1b]11;#040506\x07\x1bc",
    );
    case(
        "OSC set then alt screen",
        "\x1b]4;1;red\x07\x1b[?1049h\x1b[31mabc\x1b]4;1;blue\x07\x1b[?1049l",
    );
    case(
        "OSC palette change leaves cells",
        "\x1b[31;44mab\x1b[0m\x1b]4;1;#010203;4;#040506\x07cd",
    );
    case(
        "OSC cancelled by CAN",
        "\x1b]4;1;red\x18\x1b]4;2;blue\x1a x",
    );
    case(
        "OSC split by text",
        "\x1b]4;1;red\x07text\x1b]4;2;blue\x07more",
    );
    case("OSC with C0 inside", "\x1b]4;1;red\r\n;2;blue\x07x");
    differential_case("OSC 8-bit introducer", 20, 4, b"\x9d4;1;red\x07x");
    let long_ok = format!("\x1b]4;1;red;2;{}\x07", "x".repeat(2048 - "1;red;2;".len()));
    case("OSC data of 2048 bytes", &long_ok);
    let too_long = format!("\x1b]4;1;red;2;{}\x07", "x".repeat(2049 - "1;red;2;".len()));
    case("OSC data of 2049 bytes", &too_long);
    let huge = format!("\x1b]4;1;red;2;{}\x07", "x".repeat(100_000));
    case("OSC data of 100000 bytes", &huge);
    case(
        "OSC 4 then print then OSC 104",
        "\x1b[31mA\x1b]4;1;green\x07B\x1b]104\x07C",
    );
}

#[test]
fn osc_4_query_reply_matches_ghostty() {
    // The brief's check: the bytes kimbo-vt writes are the bytes Ghostty
    // writes.
    let query = "\x1b]4;1;?\x07";
    let ghostty = ghostty_pty_output(20, 4, query.as_bytes());
    assert_eq!(
        String::from_utf8_lossy(&ghostty),
        "\x1b]4;1;rgb:cccc/6666/6666\x07",
        "Ghostty's own reply"
    );
    assert_eq!(kimbo_pty_output(20, 4, query.as_bytes()), ghostty);
}

#[test]
fn colour_query_replies() {
    for (i, bytes) in [
        "\x1b]4;1;?\x07",
        "\x1b]4;1;?\x1b\\",
        "\x1b]4;0;?;255;?\x07",
        "\x1b]4;16;?;231;?;232;?\x1b\\",
        "\x1b]4;1;?;300;?;2;?\x07",
        "\x1b]4;256;?\x07",
        "\x1b]5;0;?\x07",
        "\x1b]4;1;red;1;?\x07",
        "\x1b]4;1;?;1;red;1;?\x07",
        "\x1b]10;?\x07",
        "\x1b]11;?\x07",
        "\x1b]12;?\x07",
        "\x1b]10;?;?;?\x07",
        "\x1b]10;?;?;?;?\x07",
        "\x1b]10;#010203\x07\x1b]10;?\x07",
        "\x1b]10;#010203\x07\x1b]12;?\x07",
        "\x1b]10;#010203\x07\x1b]12;#070809\x07\x1b]12;?\x1b\\",
        "\x1b]10;#010203\x07\x1b]12;#070809\x07\x1b]112\x07\x1b]12;?\x1b\\",
        "\x1b]10;#010203;#040506;#070809\x07\x1b]10;?;?;?\x07",
        "\x1b]10;#010203\x07\x1b]110\x07\x1b]10;?\x07",
        "\x1b]11;#040506\x07\x1b]11;?\x07",
        "\x1b]13;?\x07",
        "\x1b]19;?\x07",
        "\x1b]10;?;nosuch;?\x07",
        "\x1b]4;1;#102030\x07\x1b]4;1;?\x07\x1b]104;1\x07\x1b]4;1;?\x07",
        "\x1b]4;1;#102030\x07\x1b[!p\x1b]4;1;?\x07",
        "\x1b]4;1;#102030\x07\x1bc\x1b]4;1;?\x07",
        "\x1b]4;1;rgb:ff/00/00\x07\x1b]4;1;?\x07",
        "\x1b]4;1;rgbi:0.5/0.25/1\x07\x1b]4;1;?\x07",
        "\x1b]4;1;rgb:f/ff/fff\x07\x1b]4;1;?\x07",
        "\x1b]4;1;#abc\x07\x1b]4;1;?\x07",
        "\x1b]4;1;?\x18\x1b]4;1;?\x07",
        "\x1b]4;1;?",
    ]
    .iter()
    .enumerate()
    {
        reply_case(&format!("query reply {i}"), bytes);
    }
}
