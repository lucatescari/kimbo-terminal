// Ported from Ghostty (MIT), src/terminal/kitty/graphics_image.zig at
// 573c4a2, with Kimbo's own limits on what may be read.

//! Image files a program names (`t=f`, `t=t`).
//!
//! The name can come from anywhere: a program on another machine, a text
//! file shown with `cat`. So a file must look like an image before it is
//! read, and there is one answer, `None`, for every reason it is not: a
//! program must not learn from it which files exist or how long they are.
//! Raw pixels look like nothing in particular, so they are read from
//! temporary folders only, where programs write them for the terminal.

use super::command::Transmission;
use super::{Format, MAX_DIMENSION, MAX_IMAGE_BYTES};

/// The longest file path a command may name (kitty's and Claude Code's
/// 3072 bytes, under every platform's limit).
pub(crate) const MAX_PATH_BYTES: usize = 3072;

/// A PNG's bytes up to the end of its size.
const PNG_HEADER: usize = 24;

/// The size a PNG's header gives, if `data` starts as a PNG.
pub(crate) fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < PNG_HEADER || !data.starts_with(SIGNATURE) || &data[12..16] != b"IHDR" {
        return None;
    }
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    Some((be(&data[16..20]), be(&data[20..24])))
}

/// What to read of an image file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extent {
    /// All of the image.
    Image,
    /// Only enough to know that the image could be read (`a=q`).
    Header,
}

#[cfg(unix)]
pub(crate) use unix::read;

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::Path;

    use super::*;

    /// Directories a temporary file may be in, besides the system's
    /// temporary directory (Ghostty's `builtin_temp_dirs`).
    const TEMP_DIRS: [&str; 3] = ["/tmp", "/dev/shm", "/private/tmp"];

    /// `O_NONBLOCK` from `<fcntl.h>`.
    #[cfg(target_vendor = "apple")]
    const O_NONBLOCK: i32 = 0x0004;
    #[cfg(not(target_vendor = "apple"))]
    const O_NONBLOCK: i32 = 0o4000;

    /// Reads the image in the file at `path`: `S` bytes from offset `O`
    /// (all of it with no `S`), at most [`MAX_IMAGE_BYTES`]. What is read
    /// is taken from `left`, the bytes that may still be read; the image
    /// is refused when it does not fit.
    ///
    /// A `temporary` file (`t=t`) must be in a temporary directory and
    /// have `tty-graphics-protocol` in its name; it is deleted after.
    pub(crate) fn read(
        t: &Transmission,
        format: Format,
        temporary: bool,
        path: &[u8],
        extent: Extent,
        left: &mut usize,
    ) -> Option<Vec<u8>> {
        let (mut file, real) = open(path)?;
        let in_temp = in_temp_dir(&real);
        if temporary && !(in_temp && real.contains("tty-graphics-protocol")) {
            return None;
        }
        let data = if in_temp || format == Format::Png {
            read_image(&mut file, t, format, extent, left)
        } else {
            None
        };
        if temporary {
            std::fs::remove_file(real).ok();
        }
        data
    }

    /// Opens a regular file, not under `/proc`, `/sys` or `/dev` (but
    /// `/dev/shm`). Returns it with its real path.
    fn open(path: &[u8]) -> Option<(File, String)> {
        if path.is_empty() || path.contains(&0) {
            return None;
        }
        let path = Path::new(std::ffi::OsStr::from_bytes(path));
        // Open first; the checks below are on the file that was opened. The
        // open does not wait: a FIFO without a writer and some devices would
        // block.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        let real = std::fs::canonicalize(path).ok()?;
        // The name must still lead to the file that was opened.
        let same =
            std::fs::metadata(&real).is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino());
        let real = real.to_str()?;
        let device = real.starts_with("/proc/")
            || real.starts_with("/sys/")
            || (real.starts_with("/dev/") && !real.starts_with("/dev/shm/"));
        (meta.is_file() && same && !device).then(|| (file, real.to_string()))
    }

    fn in_temp_dir(real: &str) -> bool {
        let system = std::env::temp_dir();
        let system_real = std::fs::canonicalize(&system).ok();
        TEMP_DIRS.iter().any(|d| is_path_in_dir(d, real))
            || system
                .to_str()
                .is_some_and(|d| is_path_in_dir(d.trim_end_matches('/'), real))
            || system_real
                .as_deref()
                .and_then(|d| d.to_str())
                .is_some_and(|d| is_path_in_dir(d, real))
    }

    fn is_path_in_dir(dir: &str, path: &str) -> bool {
        !dir.is_empty()
            && path.starts_with(dir)
            && (path.len() == dir.len() || dir.ends_with('/') || path.as_bytes()[dir.len()] == b'/')
    }

    fn read_image(
        file: &mut File,
        t: &Transmission,
        format: Format,
        extent: Extent,
        left: &mut usize,
    ) -> Option<Vec<u8>> {
        let there = file
            .metadata()
            .ok()?
            .len()
            .checked_sub(u64::from(t.offset))?;
        let len = match t.size {
            0 => there,
            size => u64::from(size),
        };
        if len > there || len > MAX_IMAGE_BYTES as u64 {
            return None;
        }
        let len = len as usize;
        if let Some(bpp) = format.bpp() {
            let pixels = t.width as usize * t.height as usize * bpp;
            if len != pixels && !t.more_chunks {
                return None;
            }
        }
        let mut data = vec![0; len.min(PNG_HEADER)];
        *left = left.checked_sub(data.len())?;
        file.seek(SeekFrom::Start(u64::from(t.offset))).ok()?;
        file.read_exact(&mut data).ok()?;
        if format == Format::Png {
            let (width, height) = png_size(&data)?;
            let sizes = 1..=MAX_DIMENSION;
            if !sizes.contains(&width) || !sizes.contains(&height) {
                return None;
            }
        }
        if extent == Extent::Header {
            return Some(data);
        }
        let header = data.len();
        *left = left.checked_sub(len - header)?;
        data.resize(len, 0);
        file.read_exact(&mut data[header..]).ok()?;
        Some(data)
    }
}

#[cfg(not(unix))]
pub(crate) fn read(
    _: &Transmission,
    _: Format,
    _: bool,
    _: &[u8],
    _: Extent,
    _: &mut usize,
) -> Option<Vec<u8>> {
    None
}
