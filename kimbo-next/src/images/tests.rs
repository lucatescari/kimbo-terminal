use super::*;

fn b64(bytes: &[u8]) -> Vec<u8> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63]);
        out.push(T[(n >> 12) as usize & 63]);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

fn fixture(name: &str) -> Vec<u8> {
    let p = format!(
        "{}/tests/fixtures/images/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(p).unwrap()
}

fn inline() -> ImageArgs {
    parse_args("inline=1")
}

#[test]
fn parses_todays_arguments() {
    let a =
        parse_args("name=YS5wbmc=;inline=1;width=10;height=120px;preserveAspectRatio=0;size=4096");
    assert_eq!(a.name.as_deref(), Some("a.png"));
    assert!(a.inline && !a.preserve_aspect);
    assert_eq!((a.width, a.height), (Dim::Cells(10), Dim::Px(120)));
    assert_eq!(a.size, Some(4096));
    let b = parse_args("width=50%;height=auto");
    assert!(!b.inline && b.preserve_aspect && b.name.is_none() && b.size.is_none());
    assert_eq!((b.width, b.height), (Dim::Percent(50), Dim::Auto));
    // Junk is auto, never a panic.
    let c = parse_args("width=-3;height=px;size=x;name=!!!;=;;noequals");
    assert_eq!(
        (c.width, c.height, c.size, c.name),
        (Dim::Auto, Dim::Auto, None, None)
    );
}

#[test]
fn decodes_four_formats() {
    for (file, px) in [
        ("tiny.png", (3, 2)),
        ("tiny.jpg", (5, 4)),
        ("tiny.gif", (4, 3)),
        ("tiny.webp", (6, 2)),
    ] {
        let d = decode(&b64(&fixture(file)), &inline()).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        assert_eq!(d.px, px, "{file}");
        let size = d.rgba.size(0);
        assert_eq!((size.width.0 as u32, size.height.0 as u32), px, "{file}");
    }
}

#[test]
fn refuses_svg_and_junk() {
    assert_eq!(
        decode(&b64(&fixture("tiny.svg")), &inline()).err(),
        Some(Refusal::Unsupported)
    );
    assert_eq!(
        decode(&b64(b"hello, not an image"), &inline()).err(),
        Some(Refusal::Invalid)
    );
    assert_eq!(decode(b"@@@@", &inline()).err(), Some(Refusal::Invalid));
    let png = fixture("tiny.png");
    assert_eq!(
        decode(&b64(&png[..png.len() - 20]), &inline()).err(),
        Some(Refusal::DecodeFailed)
    );
    let download = parse_args("inline=0");
    assert_eq!(
        decode(&b64(&png), &download).err(),
        Some(Refusal::DownloadOnly)
    );
}

#[test]
fn bails_early_on_huge_input() {
    let huge = vec![b'A'; 20 * 1024 * 1024];
    let mut read = 0;
    assert_eq!(
        decode_counted(&huge, &inline(), &mut read).err(),
        Some(Refusal::TooLarge)
    );
    let ten_mib = 10 * 1024 * 1024;
    assert!(
        read > ten_mib && read <= ten_mib + ten_mib / 100,
        "read {read}"
    );
}

#[test]
fn header_over_the_pixel_caps_is_refused_before_decoding() {
    // A 60 byte PNG header that promises 20000 x 20000.
    let mut png = fixture("tiny.png");
    png[16..20].copy_from_slice(&20000u32.to_be_bytes());
    png[20..24].copy_from_slice(&20000u32.to_be_bytes());
    assert_eq!(decode(&b64(&png), &inline()).err(), Some(Refusal::TooLarge));
    // 8000 x 4000 is 32 MP: over the 24 MP cap, under the edge cap.
    png[16..20].copy_from_slice(&8000u32.to_be_bytes());
    png[20..24].copy_from_slice(&4000u32.to_be_bytes());
    assert_eq!(decode(&b64(&png), &inline()).err(), Some(Refusal::TooLarge));
}

#[test]
fn a_big_image_is_scaled_to_the_edge_cap() {
    let img = image::ImageBuffer::from_pixel(5000, 100, image::Rgb([9u8, 9, 9]));
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let d = decode(&b64(&png), &inline()).unwrap();
    assert_eq!(d.px.0, MAX_EDGE);
    assert!(d.px.1 >= 80 && d.px.1 <= 82, "{:?}", d.px);
}

#[test]
fn default_box_and_aspect() {
    let auto = inline();
    assert_eq!(cells_for(&auto, (800, 400), (8.0, 16.0), 80, 24), (40, 10));
    // Small images are not enlarged.
    assert_eq!(cells_for(&auto, (16, 32), (8.0, 16.0), 80, 24), (2, 2));
    // width=10 cells keeps the aspect: 80 x 40 px = 10 x 3 cells (2.5 rows up).
    let w = parse_args("inline=1;width=10");
    assert_eq!(cells_for(&w, (800, 400), (8.0, 16.0), 80, 24), (10, 3));
    // Both given, aspect kept: fits inside 10 x 10 cells (80 x 160 px).
    let both = parse_args("inline=1;width=10;height=10");
    assert_eq!(cells_for(&both, (800, 400), (8.0, 16.0), 80, 24), (10, 3));
    // Both given, aspect dropped: exactly the box.
    let stretch = parse_args("inline=1;width=10;height=10;preserveAspectRatio=0");
    assert_eq!(
        cells_for(&stretch, (800, 400), (8.0, 16.0), 80, 24),
        (10, 10)
    );
    // Percent and px, and never wider than the view.
    let pct = parse_args("inline=1;width=50%");
    assert_eq!(cells_for(&pct, (800, 400), (8.0, 16.0), 80, 24), (40, 10));
    let px = parse_args("inline=1;width=120px;height=64px");
    assert_eq!(cells_for(&px, (800, 400), (8.0, 16.0), 80, 24), (15, 4));
    let wide = parse_args("inline=1;width=500");
    assert_eq!(cells_for(&wide, (800, 400), (8.0, 16.0), 80, 24).0, 80);
}

#[test]
fn fallback_text_matches_today() {
    let a = parse_args("name=YS5wbmc=;width=10;height=120px;size=99");
    assert_eq!(
        fallback_line(&a, Refusal::Unsupported, None),
        "[inline image: a.png, 10x120px, 99 bytes, unsupported format]"
    );
    assert_eq!(
        fallback_line(&parse_args("inline=1"), Refusal::TooLarge, None),
        "[inline image: image, auto, unknown size, too large or invalid]"
    );
    assert_eq!(
        fallback_line(&parse_args("inline=0"), Refusal::DownloadOnly, Some(12)),
        "[inline image: image, auto, 12 bytes, download-only, not rendered]"
    );
    assert_eq!(
        fallback_line(&parse_args("inline=1"), Refusal::DecodeFailed, None),
        "[inline image: image, auto, unknown size, decode failed]"
    );
}

#[test]
fn fallback_name_cannot_inject_escapes() {
    // name = "a\x1b[2Jb\n"
    let a = parse_args(&format!(
        "name={}",
        String::from_utf8(b64(b"a\x1b[2Jb\r\n")).unwrap()
    ));
    let line = fallback_line(&a, Refusal::Invalid, None);
    assert!(!line.chars().any(|c| c.is_control()), "{line:?}");
}

/// `tiny.jpg` with an EXIF APP1 segment saying orientation 6 (rotate 90).
fn rotated_jpeg() -> Vec<u8> {
    let jpg = fixture("tiny.jpg");
    // TIFF, big endian: header, one IFD entry (0x0112 SHORT 1 = 6), no next IFD.
    let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
    tiff.extend_from_slice(&[0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend_from_slice(&tiff);
    let mut out = jpg[..2].to_vec();
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpg[2..]);
    out
}

/// The header-only measure gives the size decode draws, for every fixture,
/// an EXIF rotated JPEG and an image past the edge cap.
#[test]
fn measure_matches_decode() {
    let big = {
        let img = image::ImageBuffer::from_pixel(5000, 37, image::Rgb([9u8, 9, 9]));
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    };
    let cases = [
        ("tiny.png", fixture("tiny.png")),
        ("tiny.jpg", fixture("tiny.jpg")),
        ("tiny.gif", fixture("tiny.gif")),
        ("tiny.webp", fixture("tiny.webp")),
        ("rotated.jpg", rotated_jpeg()),
        ("big.png", big),
    ];
    for (name, bytes) in cases {
        let data = b64(&bytes);
        let decoded = decode(&data, &inline()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(measure(&data, &inline()), Ok(decoded.px), "{name}");
    }
    // The rotation really swaps the sides (tiny.jpg is 5 x 4).
    assert_eq!(measure(&b64(&rotated_jpeg()), &inline()), Ok((4, 5)));
}

/// Measure reads the header only: a valid header followed by megabytes of
/// data is answered from the header, and the caps are decode's.
#[test]
fn measure_reads_the_header_and_keeps_the_caps() {
    let mut png = fixture("tiny.png");
    png.extend(std::iter::repeat_n(0u8, 6 * 1024 * 1024));
    assert_eq!(measure(&b64(&png), &inline()), Ok((3, 2)));

    let mut png = fixture("tiny.png");
    png[16..20].copy_from_slice(&20000u32.to_be_bytes());
    png[20..24].copy_from_slice(&20000u32.to_be_bytes());
    assert_eq!(measure(&b64(&png), &inline()), Err(Refusal::TooLarge));
    png[16..20].copy_from_slice(&8000u32.to_be_bytes());
    png[20..24].copy_from_slice(&4000u32.to_be_bytes());
    assert_eq!(measure(&b64(&png), &inline()), Err(Refusal::TooLarge));
    png[16..20].copy_from_slice(&0u32.to_be_bytes());
    assert_eq!(measure(&b64(&png), &inline()), Err(Refusal::DecodeFailed));

    // More than MAX_BYTES of data, even behind a good header.
    let mut huge = b64(&fixture("tiny.png"));
    huge.resize(14 * 1024 * 1024, b'A');
    assert_eq!(measure(&huge, &inline()), Err(Refusal::TooLarge));

    assert_eq!(
        measure(&b64(&fixture("tiny.svg")), &inline()),
        Err(Refusal::Unsupported)
    );
    assert_eq!(
        measure(&b64(b"hello, not an image"), &inline()),
        Err(Refusal::Invalid)
    );
    assert_eq!(measure(b"@@@@", &inline()), Err(Refusal::Invalid));
    assert_eq!(
        measure(&b64(&fixture("tiny.png")), &parse_args("inline=0")),
        Err(Refusal::DownloadOnly)
    );
}

/// `10c` is no size at all (iTerm2 has no `c` suffix): auto, which is what
/// kimbo-vt holds the feed for.
#[test]
fn c_suffix_is_auto() {
    let a = parse_args("inline=1;width=10c;height=3c");
    assert_eq!((a.width, a.height), (Dim::Auto, Dim::Auto));
}

/// Bidi and format controls in the name cannot reorder the line the
/// terminal shows (a name like "gnp.exe" flipped to look like "exe.png").
#[test]
fn fallback_name_drops_bidi_controls() {
    let name = "a\u{200E}b\u{200F}c\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}d\u{2066}\u{2067}\u{2068}\u{2069}e";
    let a = parse_args(&format!(
        "name={}",
        String::from_utf8(b64(name.as_bytes())).unwrap()
    ));
    assert_eq!(
        fallback_line(&a, Refusal::Invalid, None),
        "[inline image: abcde, auto, unknown size, too large or invalid]"
    );
}
