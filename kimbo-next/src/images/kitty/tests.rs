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
    assert_eq!(k.bytes(), MAX_KITTY_BYTES);
    k.frame = 10;
    for e in &mut k.entries {
        e.state = State::Failed;
        e.drawn = 10;
    }
    k.entries[2].drawn = 3;
    k.want(&big(5, 5));
    k.frame = 11;
    let _ = k.evict();
    let ids: Vec<u32> = k.entries.iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![1, 2, 4, 5]);
}
