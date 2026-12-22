use super::*;
use kimbo_vt::kitty::placeholder::{DIACRITICS, PLACEHOLDER};
use kimbo_vt::{Config, Terminal};

/// A 4 x 2 opaque red PNG.
const PNG_4X2: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAEklEQVR4nGP4z8DwHxkzoAsAAA8hD/EEN8afAAAAAElFTkSuQmCC";
/// A 2 x 2 PNG: red left column, blue right column.
const PNG_RED_BLUE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4z8AAQv8ZYAwAQ84H+VjtZqAAAAAASUVORK5CYII=";

const CELL_PX: (u32, u32) = (10, 20);

fn term() -> Terminal {
    let mut t = Terminal::new(20, 6, Config::default());
    t.resize_with_cell_size(20, 6, CELL_PX.0, CELL_PX.1);
    t
}

fn screen_rows(t: &Terminal) -> Vec<RenderRow> {
    (0..6)
        .map(|y| {
            let mut row = RenderRow::default();
            assert!(t.read_row(y, &mut row));
            row
        })
        .collect()
}

/// Decodes every wanted image at once, as the background executor would.
fn decode_wanted(k: &mut KittyImages) {
    for img in k.take_wanted() {
        assert!(k.decoded(img.id, img.generation, decode(&img)).is_ok());
    }
}

/// Starts the decodes the view would start now; returns their image ids.
fn start(k: &mut KittyImages) -> Vec<u32> {
    let wanted = k.take_wanted();
    for img in &wanted {
        k.decoding(img.id, img.generation, Task::ready(()));
    }
    wanted.iter().map(|img| img.id).collect()
}

/// Bytes of a decoded 4096 x 4096 image: a quarter of the budget.
const BIG: usize = 4096 * 4096 * 4;

/// Places image `id` at the cursor, one cell in size and 4096 x 4096
/// pixels by its PNG header (all the engine reads of it).
fn place_big(t: &mut Terminal, id: u32) {
    use base64::Engine as _;
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([4096u32.to_be_bytes(), 4096u32.to_be_bytes()].concat());
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    t.feed(format!("\x1b_Ga=T,i={id},c=1,r=1,C=1,q=2,f=100;{data}\x1b\\").as_bytes());
}

/// Ends the decodes of `ids` as if they gave 4096 x 4096 pixels.
fn finish_big(k: &mut KittyImages, t: &Terminal, ids: &[u32]) {
    let g = t.kitty_graphics();
    for id in ids {
        let rgba = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))]));
        let decoded = DecodedImage {
            rgba,
            px: (4096, 4096),
        };
        let generation = g.image(*id).expect("the image").generation;
        assert!(k.decoded(*id, generation, Ok(decoded)).is_ok());
    }
}

fn paints(k: &mut KittyImages, t: &Terminal) -> Vec<ImagePaint> {
    let rows = screen_rows(t);
    let refs: Vec<&RenderRow> = rows.iter().collect();
    let history = t.history_len() as isize;
    k.paints(
        &refs,
        |id| t.row_y(id).map(|y| y as isize - history),
        0,
        point(px(100.0), px(50.0)),
        size(px(10.0), px(20.0)),
        CELL_PX,
    )
}

fn bgra_at(img: &RenderImage, x: u32, y: u32) -> [u8; 4] {
    let bytes = img.as_bytes(0).expect("one frame");
    let (w, _) = (img.size(0).width.0 as u32, img.size(0).height.0);
    let i = ((y * w + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

#[test]
fn decodes_png_and_raw_pixels_to_bgra() {
    let mut t = term();
    t.feed(format!("\x1b_Ga=t,i=1,f=100,q=2;{PNG_RED_BLUE}\x1b\\").as_bytes());
    // 1 x 1 RGB green and RGBA half-transparent blue.
    t.feed(b"\x1b_Ga=t,i=2,f=24,s=1,v=1,q=2;AP8A\x1b\\");
    t.feed(b"\x1b_Ga=t,i=3,f=32,s=1,v=1,q=2;AAD/gA==\x1b\\");
    let g = t.kitty_graphics();

    let png = decode(g.image(1).unwrap()).unwrap();
    assert_eq!(png.px, (2, 2));
    assert_eq!(bgra_at(&png.rgba, 0, 0), [0, 0, 255, 255], "red, as BGRA");
    assert_eq!(bgra_at(&png.rgba, 1, 1), [255, 0, 0, 255], "blue, as BGRA");

    let rgb = decode(g.image(2).unwrap()).unwrap();
    assert_eq!(bgra_at(&rgb.rgba, 0, 0), [0, 255, 0, 255]);
    let rgba = decode(g.image(3).unwrap()).unwrap();
    assert_eq!(bgra_at(&rgba.rgba, 0, 0), [255, 0, 0, 128]);
}

#[test]
fn a_png_that_is_not_a_png_is_refused() {
    let mut t = term();
    // A JPEG's magic sent as f=100: the engine refuses it already (no
    // PNG header), so build the image by hand.
    let img = KittyImage {
        id: 1,
        number: 0,
        width: 1,
        height: 1,
        format: Format::Png,
        data: Arc::from(&b"\xff\xd8\xff\xe0 not a png"[..]),
        generation: 1,
    };
    assert_eq!(decode(&img).err(), Some(Refusal::Unsupported));
    t.feed(b"\x1b_Ga=t,i=1,f=100;/9j/4A==\x1b\\");
    assert!(t.kitty_graphics().image(1).is_none());
}

// What Claude Code sends for an `<Image>` (captured from 2.1.348): the PNG
// placed virtually over 6 x 2 cells, then the placeholder cells. Each run
// draws its part of the image, fitted into the 6 x 2 cell grid.
#[test]
fn claude_code_placeholders_draw_the_fitted_image_in_their_cells() {
    let mut t = term();
    t.feed(format!("\x1b_Ga=T,U=1,q=2,f=100,i=214,c=6,r=2,p=1;{PNG_4X2}\x1b\\").as_bytes());
    let line = |row: usize| {
        let mut s = String::from("\x1b[38;5;214m");
        for col in &DIACRITICS[..6] {
            s.push(PLACEHOLDER);
            s.push(DIACRITICS[row]);
            s.push(*col);
        }
        s + "\x1b[39m"
    };
    t.feed(format!("\x1b[2;3H{}\x1b[3;3H{}", line(0), line(1)).as_bytes());

    let mut k = KittyImages::default();
    assert!(k.update(t.kitty_graphics()).is_empty());
    assert_eq!(k.take_wanted().len(), 1, "the placed image is wanted");
    assert!(paints(&mut k, &t).is_empty(), "nothing drawn before decode");
    decode_wanted(&mut k);
    let drawn = paints(&mut k, &t);
    assert_eq!(drawn.len(), 2, "{drawn:?}");

    // The grid is 60 x 40 px; the 2:1 image fits its width, 60 x 30,
    // centred 5 px down. Row 0 of it is screen row 1, from column 2.
    let (x0, y0) = (100.0 + 20.0, 50.0 + 20.0);
    assert_eq!(
        drawn[0].bounds,
        Bounds::new(point(px(x0), px(y0 + 5.0)), size(px(60.0), px(30.0)))
    );
    assert_eq!(
        drawn[0].clip,
        Some(Bounds::new(point(px(x0), px(y0)), size(px(60.0), px(20.0))))
    );
    // Row 1 draws the same image one cell higher, clipped to its cells.
    assert_eq!(
        drawn[1].bounds,
        Bounds::new(point(px(x0), px(y0 + 5.0)), size(px(60.0), px(30.0)))
    );
    assert_eq!(
        drawn[1].clip,
        Some(Bounds::new(
            point(px(x0), px(y0 + 20.0)),
            size(px(60.0), px(20.0))
        ))
    );

    // A later frame decodes nothing again.
    assert!(k.take_wanted().is_empty());
    let g = t.kitty_graphics();
    assert!(k.update(g).is_empty(), "same snapshot, same pixels");
    assert!(k.take_wanted().is_empty());
}

#[test]
fn a_cell_placement_moves_with_its_row_and_crops_its_source() {
    let mut t = term();
    // The right half (x=1, w=1) of the 2 x 2 image over 2 x 1 cells.
    t.feed(b"\x1b[3;4H");
    t.feed(format!("\x1b_Ga=T,i=7,c=2,r=1,x=1,w=1,C=1,q=2,f=100;{PNG_RED_BLUE}\x1b\\").as_bytes());
    let mut k = KittyImages::default();
    k.update(t.kitty_graphics());
    decode_wanted(&mut k);
    let drawn = paints(&mut k, &t);
    assert_eq!(drawn.len(), 1);
    let at = point(px(100.0 + 30.0), px(50.0 + 40.0));
    assert_eq!(
        drawn[0].clip,
        Some(Bounds::new(at, size(px(20.0), px(20.0))))
    );
    // c and r stretch the 1 x 2 source over 20 x 20 px: a source pixel is
    // 20 x 10, so the whole image is 40 x 20 and starts one source column
    // to the left.
    assert_eq!(
        drawn[0].bounds,
        Bounds::new(point(at.x - px(20.0), at.y), size(px(40.0), px(20.0)))
    );

    // Two lines of output later it is two rows higher.
    t.feed(b"\x1b[6;1H\n\n");
    k.update(t.kitty_graphics());
    let drawn = paints(&mut k, &t);
    assert_eq!(drawn[0].clip.unwrap().origin.y, px(50.0));
    // Scrolled out of the screen: not drawn.
    t.feed(b"\n");
    k.update(t.kitty_graphics());
    assert!(paints(&mut k, &t).is_empty());
}

#[test]
fn replaced_and_deleted_images_drop_their_pixels() {
    let mut t = term();
    t.feed(format!("\x1b_Ga=T,i=1,U=1,q=2,f=100;{PNG_4X2}\x1b\\").as_bytes());
    let mut k = KittyImages::default();
    k.update(t.kitty_graphics());
    decode_wanted(&mut k);
    assert_eq!(k.bytes(), 4 * 2 * 4);
    // The same id again: a new generation, the old pixels go.
    t.feed(format!("\x1b_Ga=T,i=1,U=1,q=2,f=100;{PNG_RED_BLUE}\x1b\\").as_bytes());
    let dropped = k.update(t.kitty_graphics());
    assert_eq!(dropped.len(), 1);
    decode_wanted(&mut k);
    assert_eq!(k.bytes(), 2 * 2 * 4);
    t.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
    assert_eq!(k.update(t.kitty_graphics()).len(), 1);
    assert_eq!(k.bytes(), 0);
    assert!(k.is_empty());
}

// The generation counter is shared by every terminal: two panes sending
// the same id never share a cache key.
#[test]
fn two_terminals_with_the_same_image_id_get_different_generations() {
    let (mut a, mut b) = (term(), term());
    let send = format!("\x1b_Ga=T,i=1,U=1,q=2,f=100;{PNG_4X2}\x1b\\");
    a.feed(send.as_bytes());
    b.feed(send.as_bytes());
    let (ga, gb) = (a.kitty_graphics(), b.kitty_graphics());
    assert_ne!(
        ga.image(1).unwrap().generation,
        gb.image(1).unwrap().generation
    );
    let mut ka = KittyImages::default();
    ka.update(ga);
    decode_wanted(&mut ka);
    // Pane b's own cache knows nothing of pane a's pixels.
    let mut kb = KittyImages::default();
    kb.update(gb);
    assert_eq!(kb.take_wanted().len(), 1);
}

#[test]
fn eviction_keeps_what_is_on_screen() {
    let mut k = KittyImages::default();
    let big = |id: u32, generation: u64| {
        Arc::new(KittyImage {
            id,
            number: 0,
            width: 4096,
            height: 4096,
            format: Format::Rgba,
            data: Arc::from(&[][..]),
            generation,
        })
    };
    // Four 64 MiB images fill the budget; a fifth evicts the one drawn
    // longest ago, never one drawn in the last frame.
    for i in 1..=4 {
        k.want(&big(i, i as u64));
    }
    start(&mut k);
    assert_eq!(k.bytes(), MAX_KITTY_BYTES);
    k.frame = 10;
    for e in &mut k.entries {
        e.state = State::Failed;
        e.drawn = 10;
    }
    k.entries[2].drawn = 3;
    k.frame = 11;
    k.want(&big(5, 5));
    start(&mut k);
    let ids: Vec<u32> = k.entries.iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![1, 2, 4, 5]);
}

// Ten images over each other on one row, 64 MiB each once decoded.
#[test]
fn images_on_screen_stay_within_the_budget_and_wait_for_room() {
    let mut t = term();
    for id in 1..=10 {
        place_big(&mut t, id);
    }
    let mut k = KittyImages::default();
    k.update(t.kitty_graphics());
    paints(&mut k, &t);
    let first = start(&mut k);
    assert_eq!(first, vec![1, 2, 3, 4], "only what fits is decoded");
    assert_eq!(k.bytes(), 4 * BIG);
    assert!(start(&mut k).is_empty(), "no room while they decode");

    finish_big(&mut k, &t, &first);
    assert_eq!(paints(&mut k, &t).len(), 4);
    assert!(start(&mut k).is_empty(), "nor while they are shown");
    assert_eq!(k.bytes(), MAX_KITTY_BYTES);

    // One goes: the next one waiting takes its place.
    t.feed(b"\x1b_Ga=d,d=I,i=2\x1b\\");
    assert_eq!(k.update(t.kitty_graphics()).len(), 1);
    paints(&mut k, &t);
    assert_eq!(start(&mut k), vec![5]);
    finish_big(&mut k, &t, &[5]);
    assert_eq!(paints(&mut k, &t).len(), 4);

    // A decode that fails gives its room back too.
    t.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
    k.update(t.kitty_graphics());
    paints(&mut k, &t);
    assert_eq!(start(&mut k), vec![6]);
    let generation = t.kitty_graphics().image(6).unwrap().generation;
    assert!(k.decoded(6, generation, Err(Refusal::Invalid)).is_ok());
    paints(&mut k, &t);
    assert_eq!(start(&mut k), vec![7]);
    assert_eq!(k.bytes(), MAX_KITTY_BYTES);
}

#[test]
fn an_image_coming_on_screen_takes_the_room_of_one_that_left() {
    let mut t = term();
    for id in 1..=4 {
        t.feed(format!("\x1b[{id};1H").as_bytes());
        place_big(&mut t, id);
    }
    let mut k = KittyImages::default();
    k.update(t.kitty_graphics());
    paints(&mut k, &t);
    let first = start(&mut k);
    finish_big(&mut k, &t, &first);
    assert_eq!(paints(&mut k, &t).len(), 4);

    // One line up, and a fifth image on the last row.
    t.feed(b"\x1b[6;1H\n");
    place_big(&mut t, 5);
    k.update(t.kitty_graphics());
    assert_eq!(paints(&mut k, &t).len(), 3, "the fifth has no pixels yet");
    assert_eq!(start(&mut k), vec![5], "in the same frame");
    assert_eq!(k.take_dropped().len(), 1, "the first image's pixels");
    assert_eq!(k.bytes(), MAX_KITTY_BYTES);
    finish_big(&mut k, &t, &[5]);
    assert_eq!(paints(&mut k, &t).len(), 4);

    // The first is still placed in the history: it waits there and takes
    // nothing from what is shown.
    t.feed(b"\x1b_Ga=p,i=5,C=1,q=2\x1b\\");
    k.update(t.kitty_graphics());
    paints(&mut k, &t);
    assert!(start(&mut k).is_empty());
    assert!(k.take_dropped().is_empty());
}

#[test]
fn a_full_pane_leaves_another_panes_images_alone() {
    let (mut a, mut b) = (term(), term());
    for id in 1..=6 {
        place_big(&mut a, id);
    }
    place_big(&mut b, 1);
    let (mut ka, mut kb) = (KittyImages::default(), KittyImages::default());
    kb.update(b.kitty_graphics());
    paints(&mut kb, &b);
    assert_eq!(start(&mut kb), vec![1]);
    finish_big(&mut kb, &b, &[1]);

    ka.update(a.kitty_graphics());
    paints(&mut ka, &a);
    assert_eq!(start(&mut ka).len(), 4);
    assert_eq!(paints(&mut kb, &b).len(), 1, "still drawn");
    assert_eq!((ka.bytes(), kb.bytes()), (MAX_KITTY_BYTES, BIG));

    b.feed(b"\x1b[2;1H");
    place_big(&mut b, 2);
    kb.update(b.kitty_graphics());
    paints(&mut kb, &b);
    assert_eq!(start(&mut kb), vec![2], "the other pane has its own room");
}
