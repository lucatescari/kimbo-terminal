//! Image hover preview: which paths may be previewed, reading and checking
//! an image's bytes, and where the thumbnail goes. No UI state here (see
//! `term_view::preview`).
//!
//! A preview reads only a regular file of at most [`MAX_BYTES`] whose
//! bytes sniff as PNG, JPEG, GIF or WebP (SVG and anything else refused),
//! and whose header promises at most [`MAX_DECODED_PIXELS`] decoded pixels
//! (every frame of an animation counted) and no edge over
//! [`MAX_SOURCE_EDGE`]. [`load`] and [`decode`] block: run them on the
//! background executor, never on the UI thread.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use gpui::{point, px, Bounds, Image, ImageFormat, Pixels, Point, RenderImage, Size};

use crate::look::metrics::{PREVIEW_GAP, PREVIEW_MARGIN, PREVIEW_MAX_EDGE};

/// The largest file a preview reads (today's cap).
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// The most pixels a preview decodes, every frame counted (a 6K screenshot
/// fits). A small file can promise a huge image; this keeps the decode and
/// its texture bounded.
pub const MAX_DECODED_PIXELS: u64 = 24 * 1024 * 1024;
/// The longest image edge a preview decodes (gpui's largest atlas texture).
pub const MAX_SOURCE_EDGE: u32 = 16_384;

/// `O_NONBLOCK` from `<fcntl.h>` (no `libc` dependency for one flag).
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

/// File name extensions worth reading (any case).
const PREVIEWABLE: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// Why an image is not previewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewError {
    /// Missing, unreadable, or not a regular file.
    NotAFile,
    /// Over [`MAX_BYTES`].
    TooLarge,
    /// The bytes are not PNG, JPEG, GIF or WebP.
    NotAnImage,
    /// The header promises more than [`MAX_DECODED_PIXELS`] or an edge
    /// over [`MAX_SOURCE_EDGE`], or no size at all.
    TooManyPixels,
    /// The decoder refused the bytes.
    Decode,
}

/// Whether `path`'s name ends in a previewable extension. A dotfile with no
/// extension of its own (`.png`) is not.
pub fn is_previewable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    match name.rfind('.') {
        Some(dot) if dot > 0 => {
            let ext = name[dot + 1..].to_ascii_lowercase();
            PREVIEWABLE.contains(&ext.as_str())
        }
        _ => false,
    }
}

/// The bitmap format `bytes` start with: PNG, JPEG, GIF or WebP magic.
pub fn sniff(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else {
        None
    }
}

/// Reads `path` for a preview: a regular file of at most [`MAX_BYTES`],
/// sniffed, its header within the pixel caps. Blocks: background only.
pub fn load(path: &Path) -> Result<Arc<Image>, PreviewError> {
    // A FIFO (a tar archive can carry one named `x.png`) would block the
    // open until a writer comes: refuse anything that is not a regular
    // file first, and open without blocking in case the path was swapped
    // for one in between. The check on the opened file below stays.
    let before = std::fs::metadata(path).map_err(|_| PreviewError::NotAFile)?;
    if !before.is_file() {
        return Err(PreviewError::NotAFile);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .map_err(|_| PreviewError::NotAFile)?;
    let meta = file.metadata().map_err(|_| PreviewError::NotAFile)?;
    if !meta.is_file() {
        return Err(PreviewError::NotAFile);
    }
    if meta.len() > MAX_BYTES {
        return Err(PreviewError::TooLarge);
    }
    // The file may grow after the check: read one byte past the cap at most.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PreviewError::NotAFile)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(PreviewError::TooLarge);
    }
    let format = sniff(&bytes).ok_or(PreviewError::NotAnImage)?;
    let (w, h, frames) = dimensions(format, &bytes).ok_or(PreviewError::TooManyPixels)?;
    let pixels = u64::from(w) * u64::from(h) * u64::from(frames.max(1));
    if w == 0 || h == 0 || w > MAX_SOURCE_EDGE || h > MAX_SOURCE_EDGE || pixels > MAX_DECODED_PIXELS
    {
        return Err(PreviewError::TooManyPixels);
    }
    Ok(Arc::new(Image::from_bytes(format, bytes)))
}

/// Decodes a loaded image into what gpui draws. Blocks: background only.
pub fn decode(
    image: &Image,
    renderer: gpui::SvgRenderer,
) -> Result<Arc<RenderImage>, PreviewError> {
    let decoded = image
        .to_image_data(renderer)
        .map_err(|_| PreviewError::Decode)?;
    let size = decoded.size(0);
    if size.width.0 <= 0 || size.height.0 <= 0 {
        return Err(PreviewError::Decode);
    }
    Ok(decoded)
}

/// The thumbnail's size for an image of `w` x `h` pixels: its longest edge
/// at most [`PREVIEW_MAX_EDGE`], never enlarged.
pub fn thumb_size(w: f32, h: f32) -> Size<Pixels> {
    let longest = w.max(h).max(1.0);
    let scale = (PREVIEW_MAX_EDGE / longest).min(1.0);
    gpui::size(px((w * scale).round()), px((h * scale).round()))
}

/// Where a preview of `size` goes for the link at `link` in a window of
/// `window`: centred over the link, [`PREVIEW_GAP`] above it, or below it
/// when there is no room above, kept [`PREVIEW_MARGIN`] inside the window
/// (today's `place`).
pub fn place(link: Bounds<Pixels>, size: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let (ww, wh) = (f32::from(window.width), f32::from(window.height));
    let centre = f32::from(link.origin.x) + f32::from(link.size.width) / 2.0;
    let left = (centre - w / 2.0).min(ww - w - PREVIEW_MARGIN);
    let top_of_link = f32::from(link.origin.y);
    let bottom_of_link = top_of_link + f32::from(link.size.height);
    let above = top_of_link - PREVIEW_GAP - h;
    let top = if above >= PREVIEW_MARGIN {
        above
    } else {
        (bottom_of_link + PREVIEW_GAP).min(wh - h - PREVIEW_MARGIN)
    };
    point(px(left.max(PREVIEW_MARGIN)), px(top.max(PREVIEW_MARGIN)))
}

/// The image's width, height and frame count from its header.
pub(crate) fn dimensions(format: ImageFormat, b: &[u8]) -> Option<(u32, u32, u32)> {
    match format {
        ImageFormat::Png => {
            if b.get(12..16)? != b"IHDR" {
                return None;
            }
            Some((be32(b, 16)?, be32(b, 20)?, 1))
        }
        ImageFormat::Gif => {
            let w = u32::from(le16(b, 6)?);
            let h = u32::from(le16(b, 8)?);
            Some((w, h, gif_frames(b)))
        }
        ImageFormat::Jpeg => jpeg_size(b).map(|(w, h)| (w, h, 1)),
        ImageFormat::Webp => webp_size(b),
        _ => None,
    }
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
}

/// Skips a run of GIF data sub-blocks from `i`; the index after them.
fn gif_skip_blocks(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let len = usize::from(*b.get(i)?);
        i += 1;
        if len == 0 {
            return Some(i);
        }
        i += len;
    }
}

/// The frames a GIF holds (image descriptors before the trailer or the end
/// of a malformed stream), at least 1.
fn gif_frames(b: &[u8]) -> u32 {
    let mut frames = 0u32;
    let mut i = 13;
    if let Some(&flags) = b.get(10) {
        if flags & 0x80 != 0 {
            i += 3 << ((flags & 7) + 1);
        }
    }
    while let Some(&tag) = b.get(i) {
        match tag {
            0x2c => {
                frames += 1;
                let Some(&flags) = b.get(i + 9) else { break };
                i += 10;
                if flags & 0x80 != 0 {
                    i += 3 << ((flags & 7) + 1);
                }
                // LZW minimum code size, then the data.
                match gif_skip_blocks(b, i + 1) {
                    Some(next) => i = next,
                    None => break,
                }
            }
            0x21 => match gif_skip_blocks(b, i + 2) {
                Some(next) => i = next,
                None => break,
            },
            _ => break,
        }
    }
    frames.max(1)
}

/// A JPEG's size from its first start-of-frame marker.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    loop {
        if *b.get(i)? != 0xff {
            return None;
        }
        while *b.get(i)? == 0xff {
            i += 1;
        }
        let marker = *b.get(i)?;
        i += 1;
        match marker {
            0xd8 | 0x01 | 0xd0..=0xd7 => continue,
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let h = u16::from_be_bytes(b.get(i + 3..i + 5)?.try_into().ok()?);
                let w = u16::from_be_bytes(b.get(i + 5..i + 7)?.try_into().ok()?);
                return Some((u32::from(w), u32::from(h)));
            }
            _ => {
                let len = u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?);
                i += usize::from(len);
            }
        }
    }
}

/// A WebP's canvas size and frame count.
fn webp_size(b: &[u8]) -> Option<(u32, u32, u32)> {
    match b.get(12..16)? {
        b"VP8 " => Some((
            u32::from(le16(b, 26)? & 0x3fff),
            u32::from(le16(b, 28)? & 0x3fff),
            1,
        )),
        b"VP8L" => {
            let bits = le32(b, 21)?;
            Some((1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff), 1))
        }
        b"VP8X" => {
            let w = 1 + le24(b, 24)?;
            let h = 1 + le24(b, 27)?;
            // Count the animation frames over the RIFF chunks.
            let mut frames = 0u32;
            let mut i = 12usize;
            while i + 8 <= b.len() {
                if &b[i..i + 4] == b"ANMF" {
                    frames += 1;
                }
                let len = le32(b, i + 4)? as usize;
                i = i.checked_add(8 + len + (len & 1))?;
            }
            Some((w, h, frames.max(1)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// A FIFO named like an image (no writer) is refused at once, not
    /// waited on.
    #[test]
    fn fifo_is_refused_without_blocking() {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-preview-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fifo = dir.join("shot.png");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "mkfifo made the FIFO");
        let (tx, rx) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(load(&path).map(|_| ()));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(1));
        if got.is_err() {
            // Unblock the stuck open so the thread can end.
            let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            got.expect("load returned within 1 s"),
            Err(PreviewError::NotAFile)
        );
    }

    #[test]
    fn place_above_else_below_inside_the_window() {
        let image = size(px(200.0), px(150.0));
        let window = size(px(800.0), px(600.0));
        assert_eq!(
            place(bounds(100.0, 300.0, 80.0, 20.0), image, window),
            point(px(40.0), px(138.0))
        );
        assert_eq!(
            place(bounds(100.0, 40.0, 80.0, 20.0), image, window).y,
            px(72.0)
        );
        assert_eq!(
            place(bounds(760.0, 300.0, 80.0, 20.0), image, window).x,
            px(800.0 - 200.0 - 8.0)
        );
        assert_eq!(
            place(bounds(0.0, 300.0, 80.0, 20.0), image, window).x,
            px(8.0)
        );
    }

    #[test]
    fn sniff_takes_bitmaps_only() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some(ImageFormat::Png));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0, 0]), Some(ImageFormat::Jpeg));
        assert_eq!(sniff(b"GIF89a...."), Some(ImageFormat::Gif));
        assert_eq!(sniff(b"GIF87a...."), Some(ImageFormat::Gif));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::Webp));
        assert_eq!(sniff(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
        assert_eq!(sniff(b"hello"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn previewable_extensions() {
        assert!(is_previewable(Path::new("/x/a.PNG")));
        assert!(is_previewable(Path::new("b.webp")));
        assert!(is_previewable(Path::new("c.JpEg")));
        assert!(!is_previewable(Path::new("c.svg")));
        assert!(!is_previewable(Path::new("d")));
        assert!(!is_previewable(Path::new("/x/.png")));
    }

    #[test]
    fn thumbnails_shrink_to_the_longest_edge_only() {
        assert_eq!(thumb_size(720.0, 360.0), size(px(360.0), px(180.0)));
        assert_eq!(thumb_size(100.0, 900.0), size(px(40.0), px(360.0)));
        assert_eq!(thumb_size(4.0, 4.0), size(px(4.0), px(4.0)));
    }

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    fn temp_file(tag: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kimbo-next-preview-{tag}-{}.png",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn load_refuses_bombs_text_folders_and_big_files() {
        // A tiny file promising a 20000 x 20000 image.
        let bomb = temp_file("bomb", &png_header(20_000, 20_000));
        assert_eq!(load(&bomb), Err(PreviewError::TooManyPixels));
        let wide = temp_file("wide", &png_header(16_385, 1));
        assert_eq!(load(&wide), Err(PreviewError::TooManyPixels));
        let text = temp_file("text", b"hello, not an image");
        assert_eq!(load(&text), Err(PreviewError::NotAnImage));
        assert_eq!(load(&std::env::temp_dir()), Err(PreviewError::NotAFile));
        assert_eq!(
            load(Path::new("/nonexistent/kimbo/x.png")),
            Err(PreviewError::NotAFile)
        );
        let mut big = png_header(4, 4);
        big.resize(MAX_BYTES as usize + 1, 0);
        let big_path = temp_file("big", &big);
        assert_eq!(load(&big_path), Err(PreviewError::TooLarge));
        let ok = temp_file("ok", &png_header(640, 480));
        assert_eq!(load(&ok).map(|i| i.format), Ok(ImageFormat::Png));
        for p in [bomb, wide, text, big_path, ok] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn header_sizes_of_every_format() {
        // JPEG: SOI, an APP0 segment, then SOF0 (height 300, width 500).
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0, 0];
        jpeg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08, 0x01, 0x2c, 0x01, 0xf4]);
        assert_eq!(dimensions(ImageFormat::Jpeg, &jpeg), Some((500, 300, 1)));
        // GIF: 10 x 20 canvas, no colour table, two frames, trailer.
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[10, 0, 20, 0, 0, 0, 0]);
        for _ in 0..2 {
            gif.extend_from_slice(&[0x21, 0xf9, 4, 0, 0, 0, 0, 0]);
            gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 10, 0, 20, 0, 0, 2, 1, 0, 0]);
        }
        gif.push(0x3b);
        assert_eq!(dimensions(ImageFormat::Gif, &gif), Some((10, 20, 2)));
        // WebP extended: 100 x 50 canvas, three ANMF chunks.
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.extend_from_slice(&10u32.to_le_bytes());
        webp.extend_from_slice(&[0x02, 0, 0, 0, 99, 0, 0, 49, 0, 0]);
        for _ in 0..3 {
            webp.extend_from_slice(b"ANMF");
            webp.extend_from_slice(&2u32.to_le_bytes());
            webp.extend_from_slice(&[0, 0]);
        }
        assert_eq!(dimensions(ImageFormat::Webp, &webp), Some((100, 50, 3)));
    }
}
