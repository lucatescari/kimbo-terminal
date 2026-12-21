//! OSC 1337 inline images: the arguments, the size rules and the decode.
//! No UI state here (the pane draws what [`decode`] returns).
//!
//! The bytes come from a program in the terminal, so they are untrusted:
//! [`decode`] reads base64 only up to [`MAX_BYTES`] decoded, takes PNG,
//! JPEG, GIF and WebP by magic bytes (SVG refused: it can script and fetch),
//! checks the header against the same pixel caps as the link preview
//! (`links::preview`) before any pixel is allocated, and downscales to
//! [`MAX_EDGE`]. It blocks: run it on the background executor, never on the
//! UI thread.

pub mod kitty;
pub mod paint;

use std::io::Cursor;
use std::sync::Arc;

use gpui::{ImageFormat, RenderImage};
use image::{DynamicImage, Frame, ImageDecoder, ImageReader, Limits};

use crate::links::preview::{dimensions, sniff, MAX_BYTES, MAX_DECODED_PIXELS, MAX_SOURCE_EDGE};

/// The longest edge of a decoded image, in pixels; a bigger one is scaled
/// down to it.
pub const MAX_EDGE: u32 = 4096;
/// The default box, in cells, for an image with no width and no height.
pub const DEFAULT_COLS: u32 = 40;
pub const DEFAULT_ROWS: u32 = 12;
/// The decoder may not allocate more than this (the RGBA of a 24 MP image
/// is 96 MiB).
const MAX_ALLOC: u64 = 192 * 1024 * 1024;
/// The longest name the fallback line prints.
const MAX_NAME_CHARS: usize = 120;
/// How many decoded bytes [`measure`] reads from the front of an image: the
/// headers, EXIF included, sit there in every file a program sends.
const HEAD_BYTES: usize = 64 * 1024;

/// One axis of an image's requested size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Auto,
    Cells(u32),
    Px(u32),
    Percent(u32),
}

impl Dim {
    fn parse(v: Option<&str>) -> Dim {
        let Some(v) = v.map(str::trim) else {
            return Dim::Auto;
        };
        let number = |t: &str| {
            let n: f64 = t.trim().parse().ok()?;
            (n.is_finite() && n > 0.0 && n <= f64::from(u32::MAX)).then_some(n.round() as u32)
        };
        if let Some(n) = v.strip_suffix("px") {
            number(n).map_or(Dim::Auto, Dim::Px)
        } else if let Some(n) = v.strip_suffix('%') {
            number(n).map_or(Dim::Auto, Dim::Percent)
        } else {
            number(v).map_or(Dim::Auto, Dim::Cells)
        }
    }

    /// The pixels on an axis whose cell is `cell` px and whose viewport is
    /// `viewport` px; `None` for auto.
    fn px(self, cell: f64, viewport: f64) -> Option<f64> {
        match self {
            Dim::Auto => None,
            Dim::Cells(n) => Some(f64::from(n) * cell),
            Dim::Px(n) => Some(f64::from(n)),
            Dim::Percent(n) => Some(f64::from(n) / 100.0 * viewport),
        }
    }

    /// The text of the fallback line's geometry; empty for auto.
    fn label(self) -> String {
        match self {
            Dim::Auto => String::new(),
            Dim::Cells(n) => n.to_string(),
            Dim::Px(n) => format!("{n}px"),
            Dim::Percent(n) => format!("{n}%"),
        }
    }
}

/// The arguments of `File=` or `MultipartFile=`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageArgs {
    /// The file name (the `name` argument is base64 of UTF-8).
    pub name: Option<String>,
    /// `inline=1`. Anything else is a download, which a terminal never
    /// saves: it prints the fallback line.
    pub inline: bool,
    pub width: Dim,
    pub height: Dim,
    /// False only for `preserveAspectRatio=0`.
    pub preserve_aspect: bool,
    /// The `size` argument: the file's bytes as the sender counted them.
    pub size: Option<u64>,
}

/// Parses `key=value;key=value` (the text between `File=` and `:`).
pub fn parse_args(s: &str) -> ImageArgs {
    let mut args = ImageArgs {
        name: None,
        inline: false,
        width: Dim::Auto,
        height: Dim::Auto,
        preserve_aspect: true,
        size: None,
    };
    let (mut w, mut h) = (None, None);
    for pair in s.split(';') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "name" => {
                args.name = decode_base64(value.as_bytes(), 4096, &mut 0)
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .filter(|n| !n.is_empty());
            }
            "width" => w = Some(value),
            "height" => h = Some(value),
            "inline" => args.inline = value == "1",
            "preserveAspectRatio" => args.preserve_aspect = value != "0",
            "size" => args.size = value.parse().ok(),
            _ => {}
        }
    }
    args.width = Dim::parse(w);
    args.height = Dim::parse(h);
    args
}

/// Why an image is not drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// More than [`MAX_BYTES`] decoded, or a header over the pixel caps.
    TooLarge,
    /// Not base64, or bytes that are no image at all.
    Invalid,
    /// An image format Kimbo does not draw (SVG, BMP, TIFF, ...).
    Unsupported,
    /// A PNG, JPEG, GIF or WebP the decoder refused (truncated, corrupt).
    DecodeFailed,
    /// `inline` was not 1.
    DownloadOnly,
}

impl Refusal {
    /// The reason in the fallback line.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::TooLarge | Refusal::Invalid => "too large or invalid",
            Refusal::Unsupported => "unsupported format",
            Refusal::DecodeFailed => "decode failed",
            Refusal::DownloadOnly => "download-only, not rendered",
        }
    }
}

/// A decoded image, ready to draw.
pub struct DecodedImage {
    pub rgba: Arc<RenderImage>,
    /// Its size in pixels (after the [`MAX_EDGE`] scale-down).
    pub px: (u32, u32),
}

/// Decodes `b64` (the base64 text as sent) under every cap. Blocks.
pub fn decode(b64: &[u8], args: &ImageArgs) -> Result<DecodedImage, Refusal> {
    decode_counted(b64, args, &mut 0)
}

/// [`decode`], also reporting in `read` how many bytes the base64 step
/// decoded before it finished or gave up (the early-bail test reads it).
pub fn decode_counted(
    b64: &[u8],
    args: &ImageArgs,
    read: &mut usize,
) -> Result<DecodedImage, Refusal> {
    if !args.inline {
        return Err(Refusal::DownloadOnly);
    }
    let bytes = decode_base64(b64, MAX_BYTES as usize, read)?;
    decode_bytes(&bytes)
}

/// [`decode`] of bytes already decoded from base64 (kitty graphics sends
/// its PNGs that way): the same formats, caps and downscale. Refuses more
/// than [`MAX_BYTES`].
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedImage, Refusal> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    let Some(format) = sniff(bytes) else {
        return Err(if looks_like_other_format(bytes) {
            Refusal::Unsupported
        } else {
            Refusal::Invalid
        });
    };
    // The header first: a few bytes can promise a gigantic image.
    checked_dimensions(format, bytes)?;
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), image_format(format))
        .into_decoder()
        .map_err(|_| Refusal::DecodeFailed)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_SOURCE_EDGE);
    limits.max_alloc = Some(MAX_ALLOC);
    decoder
        .set_limits(limits)
        .map_err(|_| Refusal::DecodeFailed)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    // Only the first frame of an animation is drawn.
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| Refusal::DecodeFailed)?;
    img.apply_orientation(orientation);
    if img.width().max(img.height()) > MAX_EDGE {
        img = img.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::Triangle);
    }
    let mut data = img.into_rgba8();
    let px = (data.width(), data.height());
    if px.0 == 0 || px.1 == 0 {
        return Err(Refusal::DecodeFailed);
    }
    // gpui draws BGRA.
    for p in data.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Ok(DecodedImage {
        rgba: Arc::new(RenderImage::new([Frame::new(data)])),
        px,
    })
}

/// The size in pixels [`decode`] would give `b64`, from its header only,
/// under the same caps and with EXIF orientation applied. Cheap enough to
/// answer an engine's image hold at once (it decodes at most
/// [`HEAD_BYTES`]), and it does not allocate pixels. An image it measures
/// can still fail to decode (corrupt data past the header); the app prints
/// the fallback line then.
pub fn measure(b64: &[u8], args: &ImageArgs) -> Result<(u32, u32), Refusal> {
    if !args.inline {
        return Err(Refusal::DownloadOnly);
    }
    // Decoded size over the cap: decode would refuse it as well. Only a
    // body that could pass the cap needs the exact count.
    if b64.len() / 4 * 3 > MAX_BYTES as usize {
        let sextets = b64
            .iter()
            .filter(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'='))
            .count();
        if sextets * 6 / 8 > MAX_BYTES as usize {
            return Err(Refusal::TooLarge);
        }
    }
    let head = decode_base64_head(b64, HEAD_BYTES)?;
    let Some(format) = sniff(&head) else {
        return Err(if looks_like_other_format(&head) {
            Refusal::Unsupported
        } else {
            Refusal::Invalid
        });
    };
    let (w, h) = checked_dimensions(format, &head)?;
    // EXIF orientation, read the way decode reads it. A header the decoder
    // cannot open from the head alone is taken as not rotated.
    let swap = ImageReader::with_format(Cursor::new(&head), image_format(format))
        .into_decoder()
        .ok()
        .and_then(|mut d| d.orientation().ok())
        .is_some_and(|o| {
            use image::metadata::Orientation::*;
            matches!(o, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH)
        });
    let (w, h) = if swap { (h, w) } else { (w, h) };
    Ok(scaled_to_edge(w, h))
}

/// The header's size within the pixel caps (frames counted).
fn checked_dimensions(format: ImageFormat, bytes: &[u8]) -> Result<(u32, u32), Refusal> {
    let (w, h, frames) = dimensions(format, bytes).ok_or(Refusal::DecodeFailed)?;
    let pixels = u64::from(w) * u64::from(h) * u64::from(frames.max(1));
    if w == 0 || h == 0 {
        return Err(Refusal::DecodeFailed);
    }
    if w > MAX_SOURCE_EDGE || h > MAX_SOURCE_EDGE || pixels > MAX_DECODED_PIXELS {
        return Err(Refusal::TooLarge);
    }
    Ok((w, h))
}

fn image_format(format: ImageFormat) -> image::ImageFormat {
    match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Gif => image::ImageFormat::Gif,
        _ => image::ImageFormat::WebP,
    }
}

/// The size after decode's scale-down to [`MAX_EDGE`], rounded as
/// `DynamicImage::resize` rounds.
fn scaled_to_edge(w: u32, h: u32) -> (u32, u32) {
    if w.max(h) <= MAX_EDGE {
        return (w, h);
    }
    let edge = f64::from(MAX_EDGE);
    let ratio = (edge / f64::from(w)).min(edge / f64::from(h));
    let side = |n: u32| ((f64::from(n) * ratio).round() as u32).max(1);
    (side(w), side(h))
}

/// Magic bytes of formats Kimbo knows but does not draw, and SVG/XML text.
fn looks_like_other_format(b: &[u8]) -> bool {
    let head = &b[..b.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let t = text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    t.starts_with("<svg")
        || t.starts_with("<?xml")
        || t.starts_with("<!doctype svg")
        || head.starts_with(b"BM")
        || head.starts_with(b"II*\0")
        || head.starts_with(b"MM\0*")
        || head.starts_with(&[0, 0, 1, 0])
        || head.starts_with(b"%PDF")
}

fn b64_value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Base64 to bytes, skipping white space, with a running count that gives
/// up as soon as more than `max` bytes are decoded (`read` is that count:
/// the input is never decoded past it).
fn decode_base64(input: &[u8], max: usize, read: &mut usize) -> Result<Vec<u8>, Refusal> {
    // Reserve for what can be used, never for what the sender claims.
    let mut out = Vec::with_capacity((input.len() / 4 * 3).min(max) + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut padded = false;
    for &c in input {
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if c == b'=' {
            padded = true;
            continue;
        }
        let v = match b64_value(c) {
            Some(v) if !padded => v,
            _ => return Err(Refusal::Invalid),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
            *read = out.len();
            if out.len() > max {
                return Err(Refusal::TooLarge);
            }
        }
    }
    // A lone leftover sextet is not a byte.
    if bits >= 6 || out.is_empty() {
        return Err(Refusal::Invalid);
    }
    Ok(out)
}

/// The first `max` bytes `input` decodes to (all of them when it is
/// shorter), with decode_base64's rules for the part read.
fn decode_base64_head(input: &[u8], max: usize) -> Result<Vec<u8>, Refusal> {
    let mut out = Vec::with_capacity((input.len() / 4 * 3).min(max) + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut padded = false;
    for &c in input {
        if out.len() >= max {
            return Ok(out);
        }
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if c == b'=' {
            padded = true;
            continue;
        }
        let v = match b64_value(c) {
            Some(v) if !padded => v,
            _ => return Err(Refusal::Invalid),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if bits >= 6 || out.is_empty() {
        return Err(Refusal::Invalid);
    }
    Ok(out)
}

/// The size in terminal cells (columns, rows) an image of `px` pixels
/// takes, given the cell size in pixels and the viewport in cells.
/// The rules: an axis in cells, px or % sets its pixels, aspect is kept
/// unless `preserveAspectRatio=0`, an image with no size at all fits the
/// default box (40 x 12 cells) and never enlarges, and nothing is wider
/// than the viewport.
pub fn cells_for(
    args: &ImageArgs,
    px: (u32, u32),
    cell_px: (f32, f32),
    viewport_cols: u16,
    viewport_rows: u16,
) -> (u16, u16) {
    let (cw, ch) = (f64::from(cell_px.0).max(1.0), f64::from(cell_px.1).max(1.0));
    let (vw, vh) = (cw * f64::from(viewport_cols), ch * f64::from(viewport_rows));
    let (nw, nh) = (f64::from(px.0.max(1)), f64::from(px.1.max(1)));
    let aspect = nw / nh;
    let w = args.width.px(cw, vw);
    let h = args.height.px(ch, vh);
    let (mut pw, mut ph) = match (w, h) {
        (Some(w), Some(h)) if args.preserve_aspect => {
            let s = (w / nw).min(h / nh);
            (nw * s, nh * s)
        }
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, if args.preserve_aspect { w / aspect } else { nh }),
        (None, Some(h)) => (if args.preserve_aspect { h * aspect } else { nw }, h),
        (None, None) => (nw, nh),
    };
    if args.width == Dim::Auto && args.height == Dim::Auto {
        let s = (f64::from(DEFAULT_COLS) * cw / pw)
            .min(f64::from(DEFAULT_ROWS) * ch / ph)
            .min(1.0);
        pw *= s;
        ph *= s;
    }
    if pw > vw {
        ph *= vw / pw;
        pw = vw;
    }
    if ph > f64::from(MAX_EDGE) {
        pw *= f64::from(MAX_EDGE) / ph;
        ph = f64::from(MAX_EDGE);
    }
    let cols = (pw.round().max(1.0) / cw).ceil().max(1.0);
    let rows = (ph.round().max(1.0) / ch).ceil().max(1.0);
    (
        cols.min(f64::from(u16::MAX)) as u16,
        rows.min(f64::from(u16::MAX)) as u16,
    )
}

/// Where an inline image goes: `cells` (columns, rows) large; `px` is its
/// natural size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub px: (u32, u32),
    pub cells: (u16, u16),
}

/// How an inline image was fitted when it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFit {
    Placed(Placement),
    /// Not drawn: its fallback line was printed where it was.
    Refused,
}

/// Measures the image of `args` and `data` (its header only) and fits it
/// into cells of `cell` logical pixels on a `cols` x `rows` screen. A
/// refusal comes with its fallback line.
pub fn fit(
    args: &ImageArgs,
    data: &[u8],
    too_large: bool,
    cell: (f32, f32),
    cols: u16,
    rows: u16,
) -> Result<Placement, String> {
    let measured = if too_large {
        Err(Refusal::TooLarge)
    } else {
        measure(data, args)
    };
    match measured {
        Ok(px) => Ok(Placement {
            px,
            cells: cells_for(args, px, cell, cols, rows),
        }),
        Err(refusal) => Err(fallback_line(args, refusal, None)),
    }
}

/// The line printed where an image is not drawn:
/// `[inline image: <name>, <geometry>, <size>, <reason>]`.
/// `bytes` is the data's size when the sequence carried it; the `size`
/// argument wins. The name came from the program, so control characters
/// (an escape sequence inside the name) and bidi controls (which could
/// reorder what the line shows) are dropped.
pub fn fallback_line(args: &ImageArgs, refusal: Refusal, bytes: Option<u64>) -> String {
    let name: String = args
        .name
        .as_deref()
        .unwrap_or("")
        .chars()
        .filter(|&c| !c.is_control() && !crate::confirm::is_bidi_control(c))
        .take(MAX_NAME_CHARS)
        .collect();
    let name = if name.is_empty() { "image" } else { &name };
    let geometry: Vec<String> = [args.width, args.height]
        .iter()
        .map(|d| d.label())
        .filter(|l| !l.is_empty())
        .collect();
    let geometry = if geometry.is_empty() {
        "auto".to_string()
    } else {
        geometry.join("x")
    };
    let size = match args.size.or(bytes) {
        Some(n) => format!("{n} bytes"),
        None => "unknown size".to_string(),
    };
    format!(
        "[inline image: {name}, {geometry}, {size}, {}]",
        refusal.reason()
    )
}

#[cfg(test)]
mod tests;
