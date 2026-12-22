// Ported in part from Ghostty (MIT), src/terminal/kitty/graphics_exec.zig
// tests at 573c4a2; the Claude Code cases are Kimbo's own.

//! Kitty graphics through the whole terminal: bytes in, replies, image
//! state and placements out.

use super::*;
use crate::kitty::placeholder::{self, diacritic_index, DIACRITICS, PLACEHOLDER};
use crate::kitty::{Format, KittyLocation, FILE_BYTES_PER_FEED, MAX_IMAGES, MAX_PLACEMENTS};
use crate::render::RenderRow;

/// A 4 x 2 red PNG.
const PNG_4X2: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAEklEQVR4nGP4z8DwHxkzoAsAAA8hD/EEN8afAAAAAElFTkSuQmCC";

fn term() -> Terminal {
    let mut t = Terminal::new(20, 10, Config::default());
    t.resize_with_cell_size(20, 10, 10, 20);
    t.take_pty_output();
    t
}

fn apc(control: &str, payload: &str) -> Vec<u8> {
    format!("\x1b_G{control};{payload}\x1b\\").into_bytes()
}

fn b64(bytes: &[u8]) -> String {
    String::from_utf8(crate::osc::encode_base64(bytes)).unwrap()
}

fn reply(t: &mut Terminal) -> String {
    String::from_utf8(t.take_pty_output()).unwrap()
}

/// One row of placeholder cells as Claude Code writes them: image id in a
/// 256-colour foreground, row and column diacritics on every cell.
fn placeholder_row(image_id: u8, row: usize, cols: usize) -> String {
    let mut s = format!("\x1b[38;5;{image_id}m");
    for col in &DIACRITICS[..cols] {
        s.push(PLACEHOLDER);
        s.push(DIACRITICS[row]);
        s.push(*col);
    }
    s.push_str("\x1b[39m");
    s
}

fn row(t: &Terminal, y: isize) -> RenderRow {
    let mut out = RenderRow::default();
    assert!(t.read_row(y, &mut out));
    out
}

// What Claude Code 2.1.348 asks to learn whether the terminal draws kitty
// graphics (captured from its output): a 1x1 RGB image, direct.
#[test]
fn claude_code_graphics_query_is_answered_ok() {
    let mut t = term();
    t.feed(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    assert_eq!(reply(&mut t), "\x1b_Gi=31;OK\x1b\\");
    assert!(
        t.kitty_graphics().images.is_empty(),
        "a query keeps nothing"
    );
    assert_eq!(t.kitty_generation(), 0);
}

// What Claude Code draws an `<Image>` with (captured from its output): a
// PNG sent and placed virtually in one quiet command, then placeholder
// cells.
#[test]
fn claude_code_image_is_stored_placed_virtually_and_found_from_its_cells() {
    let mut t = term();
    t.feed(&apc("a=T,U=1,q=2,f=100,i=214,c=6,r=2,p=1", PNG_4X2));
    assert_eq!(reply(&mut t), "", "q=2 answers nothing");
    assert_eq!(t.cursor().x, 0, "a virtual placement leaves the cursor");
    let g = t.kitty_graphics();
    assert_ne!(g.generation, 0);
    let img = g.image(214).expect("the image is stored");
    assert_eq!(
        (img.width, img.height, img.format),
        (4, 2, Format::Png),
        "the size comes from the PNG header"
    );
    assert_eq!(g.placements.len(), 1);
    let p = g.placements[0];
    assert_eq!(p.location, KittyLocation::Virtual);
    assert_eq!((p.columns, p.rows, p.placement_id), (6, 2, 1));

    t.feed(placeholder_row(214, 0, 6).as_bytes());
    t.feed(b"\r\n");
    t.feed(placeholder_row(214, 1, 6).as_bytes());
    let runs0 = placeholder::runs(&row(&t, 0).cells);
    let runs1 = placeholder::runs(&row(&t, 1).cells);
    assert_eq!(runs0.len(), 1, "{runs0:?}");
    assert_eq!(
        (runs0[0].col, runs0[0].width, runs0[0].image_id),
        (0, 6, 214)
    );
    assert_eq!((runs0[0].image_row, runs0[0].image_col), (0, 0));
    assert_eq!((runs1[0].image_row, runs1[0].width), (1, 6));
    let target = g.placeholder_target(214, runs0[0].placement_id).unwrap();
    assert_eq!(target.placement_id, 1, "no placement id in the cells: p=1");
}

// Ghostty: "kittygfx more chunks with q=0".
#[test]
fn chunked_transmission_answers_once_at_the_end() {
    let mut t = term();
    // 2 x 1 RGB: 6 bytes in two chunks.
    t.feed(&apc("a=t,i=5,f=24,s=2,v=1,m=1", &b64(&[1, 2, 3])));
    assert_eq!(reply(&mut t), "", "no reply before the last chunk");
    assert!(t.kitty_graphics().image(5).is_none());
    t.feed(&apc("m=0", &b64(&[4, 5, 6])));
    assert_eq!(reply(&mut t), "\x1b_Gi=5;OK\x1b\\");
    let g = t.kitty_graphics();
    let img = g.image(5).unwrap();
    assert_eq!(&*img.data, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(img.format, Format::Rgb);
}

// Ghostty: "kittygfx more chunks with chunk increasing q".
#[test]
fn a_later_chunk_can_quiet_the_reply() {
    let mut t = term();
    t.feed(&apc("a=t,i=5,f=24,s=2,v=1,m=1", &b64(&[1, 2, 3])));
    t.feed(&apc("m=0,q=1", &b64(&[4, 5, 6])));
    assert_eq!(reply(&mut t), "", "q=1 drops the OK");
    assert!(t.kitty_graphics().image(5).is_some());
}

// Ghostty: "kittygfx delete aborts chunked image load".
#[test]
fn a_delete_abandons_a_chunked_load() {
    let mut t = term();
    t.feed(&apc("a=t,i=5,f=24,s=2,v=1,m=1", &b64(&[1, 2, 3])));
    t.feed(&apc("a=d,d=a", ""));
    t.feed(&apc("m=0", &b64(&[4, 5, 6])));
    assert!(
        t.kitty_graphics().image(5).is_none(),
        "the last chunk starts a new 0x0 load, which fails"
    );
}

// Ghostty: "kittygfx placement moves cursor past a tall image".
#[test]
fn a_placement_at_the_cursor_moves_the_cursor_below_and_after_it() {
    let mut t = term();
    t.feed(b"\x1b[2;3H");
    // 25 x 45 px in 10 x 20 px cells: 3 columns, 3 rows.
    let pixels = vec![0u8; 25 * 45 * 3];
    t.feed(&apc("a=T,i=1,f=24,s=25,v=45", &b64(&pixels)));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;OK\x1b\\");
    let c = t.cursor();
    assert_eq!((c.x, c.y), (5, 3), "after the last column, on the last row");
    let g = t.kitty_graphics();
    let anchor = t.row_id_at(1).unwrap();
    assert_eq!(
        g.placements[0].location,
        KittyLocation::Pin {
            row: anchor,
            col: 2
        }
    );
}

// Ghostty: kitty's `C=1`.
#[test]
fn c1_keeps_the_cursor() {
    let mut t = term();
    t.feed(&apc(
        "a=T,i=1,f=24,s=25,v=45,C=1",
        &b64(&vec![0u8; 25 * 45 * 3]),
    ));
    assert_eq!((t.cursor().x, t.cursor().y), (0, 0));
}

#[test]
fn a_placement_follows_its_row_into_history_and_leaves_with_it() {
    let mut t = Terminal::new(
        10,
        3,
        Config {
            scrollback_lines: 2,
            ..Config::default()
        },
    );
    t.resize_with_cell_size(10, 3, 10, 20);
    t.feed(&apc("a=T,i=1,f=24,s=1,v=1,C=1", "AAAA"));
    let KittyLocation::Pin { row: anchor, .. } = t.kitty_graphics().placements[0].location else {
        panic!("not a pin");
    };
    t.feed(b"\r\n\r\n\r\n");
    assert_eq!(
        t.row_y(anchor),
        Some(0),
        "one row into history, the first row"
    );
    t.feed(b"\r\n\r\n\r\n\r\n");
    assert_eq!(t.row_y(anchor), None, "evicted");
    // The next placement reaps it.
    t.feed(&apc("a=p,i=1,C=1", ""));
    assert_eq!(t.kitty_graphics().placements.len(), 1);
}

// Ghostty: graphics_storage.zig delete tests ("storage: delete all
// placements and images", "delete by id").
#[test]
fn deletes_by_id_lower_and_upper_case() {
    let mut t = term();
    t.feed(&apc("a=T,i=1,f=24,s=1,v=1,C=1,q=2", "AAAA"));
    t.feed(&apc("a=p,i=1,U=1,q=2", ""));
    assert_eq!(t.kitty_graphics().placements.len(), 2);
    t.feed(&apc("a=d,d=i,i=1", ""));
    assert_eq!(reply(&mut t), "", "deletes never answer");
    let g = t.kitty_graphics();
    assert!(g.placements.is_empty());
    assert!(g.image(1).is_some(), "lowercase keeps the image");
    t.feed(&apc("a=d,d=I,i=1", ""));
    assert!(t.kitty_graphics().image(1).is_none());
    assert_eq!(
        t.memory_bytes(),
        term().memory_bytes(),
        "its bytes are freed"
    );
}

#[test]
fn delete_all_takes_visible_pins_but_not_virtual_placements() {
    let mut t = term();
    t.feed(&apc("a=T,i=1,f=24,s=1,v=1,C=1,q=2", "AAAA"));
    t.feed(&apc("a=T,i=2,f=24,s=1,v=1,U=1,q=2", "AAAA"));
    t.feed(&apc("a=d,d=A", ""));
    let g = t.kitty_graphics();
    assert_eq!(g.placements.len(), 1);
    assert_eq!(g.placements[0].image_id, 2);
    assert!(g.image(1).is_none(), "uppercase freed the unused image");
    assert!(g.image(2).is_some());
}

#[test]
fn delete_at_a_cell_and_by_z() {
    let mut t = term();
    // 2 x 2 cells at row 1, column 1 (1-based).
    t.feed(&apc(
        "a=T,i=1,f=24,s=20,v=40,C=1,z=3,q=2",
        &b64(&vec![0u8; 20 * 40 * 3]),
    ));
    t.feed(&apc("a=d,d=p,x=3,y=1", ""));
    assert_eq!(
        t.kitty_graphics().placements.len(),
        1,
        "column 3 is outside"
    );
    t.feed(&apc("a=d,d=q,x=2,y=2,z=4", ""));
    assert_eq!(t.kitty_graphics().placements.len(), 1, "another z");
    t.feed(&apc("a=d,d=p,x=2,y=2", ""));
    assert!(t.kitty_graphics().placements.is_empty());
    t.feed(&apc("a=p,i=1,C=1,z=3,q=2", ""));
    t.feed(&apc("a=d,d=z,z=3", ""));
    assert!(t.kitty_graphics().placements.is_empty());
}

// Ghostty: Terminal.zig ED 2 "clears visible placements but preserves
// graphics that are wholly in scrollback", and clearScreen freeing
// unused images.
#[test]
fn clearing_the_screen_removes_pins_and_unused_images_only() {
    let mut t = term();
    t.feed(&apc("a=T,i=1,f=24,s=1,v=1,C=1,q=2", "AAAA"));
    t.feed(&apc("a=T,i=2,f=24,s=1,v=1,U=1,q=2", "AAAA"));
    t.feed(&apc("a=t,i=3,f=24,s=1,v=1,q=2", "AAAA"));
    t.feed(b"\x1b[2J");
    let g = t.kitty_graphics();
    assert!(g.image(1).is_none() && g.image(3).is_none());
    assert!(g.image(2).is_some(), "a virtual placement keeps its image");
    assert_eq!(g.placements.len(), 1);
}

#[test]
fn each_screen_keeps_its_own_graphics_and_ris_drops_them() {
    let mut t = term();
    t.feed(&apc("a=t,i=1,f=24,s=1,v=1,q=2", "AAAA"));
    t.feed(b"\x1b[?1049h");
    assert!(
        t.kitty_graphics().images.is_empty(),
        "the alternate starts empty"
    );
    let primary = t.kitty_generation();
    t.feed(&apc("a=T,i=7,f=24,s=1,v=1,U=1,q=2", "AAAA"));
    assert_ne!(t.kitty_generation(), primary);
    t.feed(b"\x1b[?1049l");
    assert!(t.kitty_graphics().image(1).is_some());
    assert!(t.kitty_graphics().image(7).is_none());
    t.feed(b"\x1bc");
    assert!(t.kitty_graphics().images.is_empty());
}

// Ghostty: "kittygfx image id and number are mutually exclusive",
// "kittygfx unknown format responds with EINVAL", display of a missing
// image.
#[test]
fn errors_are_answered() {
    let mut t = term();
    t.feed(&apc("a=t,i=1,I=2,f=24,s=1,v=1", "AAAA"));
    assert_eq!(
        reply(&mut t),
        "\x1b_Gi=1,I=2;EINVAL: image ID and number are mutually exclusive\x1b\\"
    );
    t.feed(&apc("a=t,i=1,f=7,s=1,v=1", "AAAA"));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;EINVAL: unsupported format\x1b\\");
    t.feed(&apc("a=p,i=9", ""));
    assert_eq!(reply(&mut t), "\x1b_Gi=9;ENOENT: image not found\x1b\\");
    t.feed(&apc("a=t,i=1,f=24,s=2,v=1", "AAAA"));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;EINVAL: invalid data\x1b\\");
    t.feed(&apc("a=q,i=1,t=s,f=24,s=1,v=1", &b64(b"/kimbo")));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;EINVAL: unsupported medium\x1b\\");
    t.feed(&apc("a=t,i=1,f=100", &b64(b"not a png at all, no")));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;EINVAL: invalid data\x1b\\");
    t.feed(&apc("a=t,i=1,f=24,s=10001,v=1", ""));
    assert_eq!(
        reply(&mut t),
        "\x1b_Gi=1;EINVAL: dimensions too large\x1b\\"
    );
    t.feed(&apc("a=t,i=1,f=24,s=1,v=1,q=1", "AAAA"));
    assert_eq!(reply(&mut t), "", "q=1 hides an OK");
    // A number gets a fresh id; the reply names both.
    t.feed(&apc("a=t,I=4,f=24,s=1,v=1", "AAAA"));
    assert_eq!(reply(&mut t), "\x1b_Gi=2,I=4;OK\x1b\\");
    // No id and no number: stored, never answered.
    t.feed(&apc("a=t,f=24,s=1,v=1", "AAAA"));
    assert_eq!(reply(&mut t), "");
    assert_eq!(t.kitty_graphics().images.len(), 3);
}

#[test]
fn other_apcs_and_broken_commands_do_nothing() {
    let mut t = term();
    t.feed(b"\x1b_Xsomething\x1b\\");
    t.feed(b"\x1b_Ga=t,i=1;!!!!\x1b\\");
    t.feed(b"\x1b_G;\x1b\\");
    assert_eq!(reply(&mut t), "");
    assert_eq!(t.kitty_generation(), 0);
    // An APC cut by CAN is dropped.
    t.feed(b"\x1b_Ga=q,i=1,f=24,s=1,v=1;AAAA\x18");
    assert_eq!(reply(&mut t), "");
    t.feed(b"after");
    assert_eq!(row(&t, 0).cells[0].text, crate::render::CellText::Char('a'));
}

#[test]
fn files_are_read_only_when_allowed() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "kimbo-vt-tty-graphics-protocol-{}.rgb",
        std::process::id()
    ));
    std::fs::write(&path, [9u8, 8, 7]).unwrap();
    let name = b64(path.to_str().unwrap().as_bytes());

    let mut t = term();
    t.feed(&apc("a=t,i=1,t=f,f=24,s=1,v=1", &name));
    assert_eq!(
        reply(&mut t),
        "\x1b_Gi=1;EINVAL: unsupported medium\x1b\\",
        "files are off by default"
    );

    let mut t = Terminal::new(
        20,
        10,
        Config {
            kitty_graphics_files: true,
            ..Config::default()
        },
    );
    t.feed(&apc("a=t,i=1,t=f,f=24,s=1,v=1", &name));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;OK\x1b\\");
    assert_eq!(&*t.kitty_graphics().image(1).unwrap().data, &[9, 8, 7]);
    assert!(path.exists(), "t=f leaves the file");
    t.feed(&apc("a=t,i=2,t=t,f=24,s=1,v=1", &name));
    assert_eq!(reply(&mut t), "\x1b_Gi=2;OK\x1b\\");
    assert!(!path.exists(), "t=t deletes the temporary file");
    t.feed(&apc("a=t,i=3,t=f,f=24,s=1,v=1", &b64(b"/dev/zero")));
    assert_eq!(reply(&mut t), "\x1b_Gi=3;EINVAL: invalid data\x1b\\");
    t.feed(&apc("a=t,i=4,t=t,f=24,s=1,v=1", &b64(b"/etc/hosts")));
    assert_eq!(
        reply(&mut t),
        "\x1b_Gi=4;EINVAL: invalid data\x1b\\",
        "the same answer as for a missing file"
    );
}

/// A program names a FIFO nobody writes to: opening it must not wait for
/// a writer, the reader holds the engine and the window waits for it.
#[cfg(unix)]
#[test]
fn a_fifo_is_refused_and_never_waited_for() {
    let path = std::env::temp_dir().join(format!("kimbo-vt-fifo-{}", std::process::id()));
    std::fs::remove_file(&path).ok();
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let name = b64(path.to_str().unwrap().as_bytes());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let config = Config {
            kitty_graphics_files: true,
            ..Config::default()
        };
        let mut t = Terminal::new(20, 10, config);
        t.feed(&apc("a=t,i=1,t=f,f=24,s=1,v=1", &name));
        tx.send(reply(&mut t)).ok();
    });
    let answer = rx.recv_timeout(std::time::Duration::from_secs(5));
    std::fs::remove_file(&path).ok();
    assert_eq!(
        answer.expect("the engine waits for a writer"),
        "\x1b_Gi=1;EINVAL: invalid data\x1b\\"
    );
}

#[test]
fn diacritics_round_trip() {
    for (i, c) in DIACRITICS.iter().enumerate() {
        assert_eq!(diacritic_index(*c), Some(i as u32));
    }
    assert_eq!(diacritic_index('a'), None);
}

// Ghostty: graphics_unicode.zig run building: a cell without diacritics
// continues the one to its left; a third diacritic is the id's high byte;
// a gap or another image ends the run.
#[test]
fn placeholder_runs_continue_and_break() {
    let mut t = term();
    let p = PLACEHOLDER;
    let (r0, c0, c1, h1) = (DIACRITICS[0], DIACRITICS[0], DIACRITICS[1], DIACRITICS[1]);
    let line =
        format!("\x1b[38;5;5m{p}{r0}{c0}{p}{p}\x1b[39m \x1b[38;2;0;0;9m{p}{r0}{c1}{h1}{p}\x1b[39m");
    t.feed(line.as_bytes());
    let runs = placeholder::runs(&row(&t, 0).cells);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!((runs[0].col, runs[0].width, runs[0].image_id), (0, 3, 5));
    assert_eq!(
        (
            runs[1].col,
            runs[1].width,
            runs[1].image_id,
            runs[1].image_col
        ),
        (4, 2, 9 | 1 << 24, 1)
    );
}

/// Sends one image and then `n` placements of it that keep the cursor,
/// each with its own z.
fn with_placements(n: usize, extra: &str) -> Terminal {
    let mut t = term();
    t.feed(&apc("a=t,i=1,f=24,s=1,v=1,q=2", "AAAA"));
    for z in 0..n {
        t.feed(&apc(&format!("a=p,i=1,C=1,q=2,z={z}{extra}"), ""));
    }
    t
}

#[test]
fn placements_past_the_limit_drop_the_oldest_virtual_ones_too() {
    for extra in ["", ",U=1"] {
        let t = with_placements(5000, extra);
        let zs: Vec<i32> = t.kitty_graphics().placements.iter().map(|p| p.z).collect();
        assert_eq!(zs.len(), 2048, "placements with {extra:?}");
        assert_eq!((zs[0], zs[2047]), (2952, 4999), "the newest stay, in order");
    }
    assert_eq!(MAX_PLACEMENTS, 2048);
}

#[test]
fn adding_a_placement_does_not_look_up_every_other_one() {
    let mut t = with_placements(1000, "");
    let probes = |t: &Terminal| t.core.screen.pages.find_row_probes.get();
    let before = probes(&t);
    for _ in 0..4000 {
        t.feed(&apc("a=p,i=1,C=1,q=2", ""));
    }
    let per_add = (probes(&t) - before) / 4000;
    assert!(per_add <= 20, "{per_add} row lookups for each placement");
}

#[test]
fn images_past_the_limit_drop_the_oldest_unplaced_first() {
    let mut t = term();
    t.feed(&apc("a=T,U=1,i=1,f=24,s=1,v=1,q=2", "AAAA"));
    for id in 2..=3000 {
        t.feed(&apc(&format!("a=t,i={id},f=24,s=1,v=1,q=2"), "AAAA"));
    }
    let g = t.kitty_graphics();
    assert_eq!(g.images.len(), 1024);
    assert_eq!(MAX_IMAGES, 1024);
    assert!(g.image(1).is_some(), "the placed image stays");
    assert!(g.image(1977).is_none() && g.image(1978).is_some());
    assert!(g.image(3000).is_some(), "the newest is stored");
}

#[test]
fn an_image_that_goes_for_a_newer_one_takes_its_placements_with_it() {
    let mut t = term();
    for id in 1..=1025 {
        t.feed(&apc(&format!("a=T,U=1,i={id},f=24,s=1,v=1,q=2"), "AAAA"));
    }
    let g = t.kitty_graphics();
    assert_eq!((g.images.len(), g.placements.len()), (1024, 1024));
    assert!(
        g.image(1).is_none(),
        "every image is placed: the oldest goes"
    );
    assert_eq!(g.placements[0].image_id, 2);
}

/// A terminal that may read image files, as the app's.
fn term_with_files() -> Terminal {
    let config = Config {
        kitty_graphics_files: true,
        ..Config::default()
    };
    Terminal::new(20, 10, config)
}

/// A file in the temporary folder, removed when the test ends.
struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let name = format!("kimbo-vt-{name}-{}", std::process::id());
        TempFile(std::env::temp_dir().join(name))
    }

    fn b64(&self) -> String {
        b64(self.0.to_str().unwrap().as_bytes())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

/// A file of `len` bytes that starts as a PNG of 4 x 2 pixels.
fn large_png(name: &str, len: usize) -> TempFile {
    let mut png = crate::osc::decode_base64(PNG_4X2.as_bytes()).unwrap();
    png.resize(len, 0);
    let file = TempFile::new(name);
    std::fs::write(&file.0, png).unwrap();
    file
}

#[test]
fn a_file_that_is_no_image_answers_as_a_missing_one() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let unnamed = TempFile::new("unnamed");
    std::fs::write(&unnamed.0, b"abc").unwrap();
    let unnamed = unnamed.0.to_str().unwrap();
    let raw = "f=24,s=1,v=1,S=3";
    let cases = [
        ("t=f", raw, "/etc/hosts"),
        ("t=f", raw, source),
        ("t=f", "f=24,s=1,v=1,S=3,O=5", source),
        ("t=f", "f=32,s=1,v=1,S=4", source),
        ("t=f", "f=24,s=0,v=1", source),
        ("t=f", "f=24,s=1,v=1,m=1", source),
        ("t=f", "f=100", source),
        ("t=f", raw, "/etc"),
        ("t=t", raw, source),
        ("t=t", "f=100", source),
        ("t=t", raw, unnamed),
    ];
    for action in ["a=q", "a=t"] {
        for (medium, keys, path) in cases {
            let ask = |path: &str| {
                let mut t = term_with_files();
                let control = format!("{action},i=1,{medium},{keys}");
                t.feed(&apc(&control, &b64(path.as_bytes())));
                reply(&mut t)
            };
            let missing = ask("/no/such/folder/file");
            assert!(missing.contains("EINVAL"), "{missing}");
            assert_eq!(ask(path), missing, "{action} {medium} {keys} {path}");
        }
    }
    assert!(std::path::Path::new(unnamed).exists(), "left alone");
}

// What `kitten icat` does: it asks with a small raw file in the temporary
// folder, then names the PNG where it is.
#[test]
fn a_png_anywhere_and_a_raw_temporary_file_are_read() {
    let png = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/app-icon.png");
    let name = b64(png.as_bytes());
    let mut t = term_with_files();
    t.feed(&apc("a=q,i=1,t=f,f=100", &name));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;OK\x1b\\");
    t.feed(&apc("a=T,i=1,t=f,f=100", &name));
    assert_eq!(reply(&mut t), "\x1b_Gi=1;OK\x1b\\");
    let g = t.kitty_graphics();
    assert_eq!(*g.image(1).unwrap().data, *std::fs::read(png).unwrap());

    let probe = TempFile::new("tty-graphics-protocol-probe");
    for medium in ["t=f", "t=t"] {
        std::fs::write(&probe.0, b"123").unwrap();
        t.feed(&apc(
            &format!("a=q,i=2,{medium},f=24,s=1,v=1"),
            &probe.b64(),
        ));
        assert_eq!(reply(&mut t), "\x1b_Gi=2;OK\x1b\\", "{medium}");
    }
    assert!(!probe.0.exists(), "the program left deleting it to us");
}

#[test]
fn a_query_and_a_file_that_is_no_png_read_only_the_header() {
    let zeros = TempFile::new("zeros");
    std::fs::File::create(&zeros.0)
        .and_then(|f| f.set_len(16 * 1024 * 1024))
        .unwrap();
    let png = large_png("query", 8 * 1024 * 1024);
    for (keys, file) in [
        ("a=q,i=1,q=2,t=f,f=100,S=16777216", &zeros),
        ("a=t,i=1,q=2,t=f,f=100", &zeros),
        ("a=q,i=1,q=2,t=f,f=100", &png),
        ("a=q,i=1,q=2,t=f,f=24,s=2048,v=2048,S=12582912", &zeros),
    ] {
        let mut t = term_with_files();
        t.feed(&apc(keys, &file.b64()).repeat(10));
        let read = FILE_BYTES_PER_FEED - t.core.kitty_file_bytes;
        assert!(read <= 1024, "{keys}: {read} bytes read");
    }
}

#[test]
fn files_give_a_limited_number_of_bytes_in_one_feed() {
    let png = large_png("budget", 15 * 1024 * 1024);
    let mut t = term_with_files();
    let send = |ids: std::ops::RangeInclusive<u32>| -> Vec<u8> {
        ids.flat_map(|i| apc(&format!("a=t,i={i},t=f,f=100"), &png.b64()))
            .collect()
    };
    t.feed(&send(1..=5));
    let answers = reply(&mut t);
    assert_eq!(answers.matches(";OK").count(), 4, "{answers}");
    assert!(
        answers.ends_with("\x1b_Gi=5;EINVAL: invalid data\x1b\\"),
        "refused as a missing file is: {answers}"
    );
    t.feed(&send(5..=5));
    assert_eq!(reply(&mut t), "\x1b_Gi=5;OK\x1b\\", "the next feed may");
}

#[test]
fn a_placement_wider_than_any_screen_can_be_deleted_at_the_cursor() {
    let mut t = term();
    t.feed(b"\x1b[1;5H");
    t.feed(&apc(
        "a=T,i=1,f=24,s=1,v=1,c=4294967295,r=1,C=1,q=2",
        "AAAA",
    ));
    t.feed(&apc("a=d,d=c", ""));
    assert!(t.kitty_graphics().placements.is_empty());
}
