//! A pane's saved scrollback on disk: a small header, a CRC32 and an
//! optional LZ4 block, capped so a damaged or hostile file cannot make the
//! app read or allocate more than a pane's worth (`MAX_PANE_BYTES`).
//!
//! Layout (little endian): magic `KSB1`, `u16` version (1), `u16` flags
//! (bit 0: the payload is an LZ4 block), `u32` raw length, `u32` stored
//! length, `u32` CRC32 of the stored payload, then the payload. Files live
//! in own `sessions/` only; today's app has none.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;

use super::ansi::MAX_PANE_BYTES;
use crate::data::DataPaths;

pub const SESSIONS_DIR: &str = "sessions";
pub const HEADER_LEN: usize = 20;
const MAGIC: &[u8; 4] = b"KSB1";
const VERSION: u16 = 1;
const FLAG_LZ4: u16 = 1;

/// `O_NONBLOCK` from `<fcntl.h>` (no `libc` dependency for one flag): a
/// FIFO opens without waiting for a writer.
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbackError {
    Short,
    Magic,
    Version,
    Length,
    Checksum,
    TooLarge,
    Corrupt,
}

#[cfg(test)]
thread_local! {
    /// Test hook: how many times [`decode`] ran on this thread.
    static DECODE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// How many files [`read`] read past the header on this thread.
    static FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many scrollback files were read in full (payload read and decoded)
/// on the calling thread so far. For tests: the launch restores on the UI
/// thread, so a test reads the count before and after it.
pub fn file_reads_on_this_thread() -> usize {
    FILE_READS.with(|c| c.get())
}

/// The most bytes a valid file can have.
fn max_file_len() -> u64 {
    (HEADER_LEN + lz4_flex::block::get_maximum_output_size(MAX_PANE_BYTES)) as u64
}

pub fn encode(raw: &[u8]) -> Vec<u8> {
    debug_assert!(raw.len() <= MAX_PANE_BYTES, "the serialiser caps a pane");
    let raw = &raw[..raw.len().min(MAX_PANE_BYTES)];
    let packed = lz4_flex::block::compress(raw);
    let (flags, stored) = if packed.len() < raw.len() {
        (FLAG_LZ4, packed.as_slice())
    } else {
        (0, raw)
    };
    let mut out = Vec::with_capacity(HEADER_LEN + stored.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32fast::hash(stored).to_le_bytes());
    out.extend_from_slice(stored);
    out
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub fn decode(bytes: &[u8]) -> Result<Vec<u8>, ScrollbackError> {
    #[cfg(test)]
    DECODE_CALLS.with(|c| c.set(c.get() + 1));
    if bytes.len() < HEADER_LEN {
        return Err(ScrollbackError::Short);
    }
    if &bytes[..4] != MAGIC {
        return Err(ScrollbackError::Magic);
    }
    if u16::from_le_bytes([bytes[4], bytes[5]]) != VERSION {
        return Err(ScrollbackError::Version);
    }
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    let raw_len = u32_at(bytes, 8) as usize;
    let stored_len = u32_at(bytes, 12) as usize;
    let crc = u32_at(bytes, 16);
    let payload = &bytes[HEADER_LEN..];
    if stored_len != payload.len() {
        return Err(ScrollbackError::Length);
    }
    if crc32fast::hash(payload) != crc {
        return Err(ScrollbackError::Checksum);
    }
    if raw_len > MAX_PANE_BYTES {
        return Err(ScrollbackError::TooLarge);
    }
    if flags & FLAG_LZ4 == 0 {
        if payload.len() != raw_len {
            return Err(ScrollbackError::Corrupt);
        }
        return Ok(payload.to_vec());
    }
    // Decompress into a buffer of exactly the claimed size: a stream that
    // expands past it fails instead of growing.
    let out =
        lz4_flex::block::decompress(payload, raw_len).map_err(|_| ScrollbackError::Corrupt)?;
    if out.len() != raw_len {
        return Err(ScrollbackError::Corrupt);
    }
    Ok(out)
}

/// `<key>-<generation>-<leaf>.ksb`, the key reduced to `[a-z0-9-]`.
pub fn file_name(window_key: &str, generation: u64, leaf: usize) -> String {
    let key: String = window_key
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{key}-{generation}-{leaf}.ksb")
}

fn rel(name: &str) -> String {
    format!("{SESSIONS_DIR}/{name}")
}

/// The raw bytes saved under `name`, or `None` (missing, too big, damaged;
/// the last two are logged). A file longer than a valid one can be is
/// skipped from its metadata, without reading it.
pub fn read(data: &DataPaths, name: &str) -> Option<Vec<u8>> {
    read_within(data, name, usize::MAX)
}

/// [`read`], but a file whose header claims more than `max_raw` raw bytes
/// is skipped after its 20 header bytes, unread and undecoded (the
/// launch's remaining replay budget).
pub fn read_within(data: &DataPaths, name: &str, max_raw: usize) -> Option<Vec<u8>> {
    if name.contains('/') || name.contains("..") {
        return None;
    }
    let path = data.own_path(&rel(name))?;
    // Open first and judge the handle: a symlink to a device or a FIFO
    // reports no useful length and would read without end.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(&path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        log::warn!("scrollback file {name} is not a regular file, skipped");
        return None;
    }
    if meta.len() > max_file_len() {
        log::warn!("scrollback file {name} is {} bytes, skipped", meta.len());
        return None;
    }
    let mut file = file.take(max_file_len() + 1);
    let mut bytes = Vec::with_capacity(HEADER_LEN);
    (&mut file)
        .take(HEADER_LEN as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    // A header that is not ours goes on to decode, which says why.
    if bytes.len() == HEADER_LEN && &bytes[..4] == MAGIC && u32_at(&bytes, 8) as usize > max_raw {
        log::warn!("restore: scrollback {name} past the launch budget, skipped");
        return None;
    }
    FILE_READS.with(|c| c.set(c.get() + 1));
    file.read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max_file_len() {
        log::warn!("scrollback file {name} grew past the limit, skipped");
        return None;
    }
    match decode(&bytes) {
        Ok(raw) => Some(raw),
        Err(e) => {
            log::warn!("scrollback file {name} unusable: {e:?}");
            None
        }
    }
}

pub fn write(data: &DataPaths, name: &str, raw: &[u8]) -> io::Result<()> {
    if name.contains('/') || name.contains("..") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad file name"));
    }
    data.write(&rel(name), &encode(raw))
        .map_err(|e| io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn setup(tag: &str) -> (TempDir, DataPaths) {
        let dir = std::env::temp_dir().join(format!("kimbo-next-ksb-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = DataPaths::from_home(&dir);
        (TempDir(dir), p)
    }

    fn ansi_text(len: usize) -> Vec<u8> {
        let mut v = Vec::new();
        let mut i = 0;
        while v.len() < len {
            v.extend_from_slice(
                format!("\x1b[38;5;{}mline {i} of output\x1b[0m\r\n", i % 256).as_bytes(),
            );
            i += 1;
        }
        v.truncate(len);
        v
    }

    fn header(flags: u16, raw: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&raw.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&crc32fast::hash(payload).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn round_trips() {
        for raw in [Vec::new(), vec![b'x'], ansi_text(MAX_PANE_BYTES)] {
            let enc = encode(&raw);
            assert_eq!(decode(&enc).unwrap(), raw, "len {}", raw.len());
        }
        let big = ansi_text(MAX_PANE_BYTES);
        assert!(encode(&big).len() < big.len() / 2, "ANSI text compresses");
        // Through the files too.
        let (_t, p) = setup("roundtrip");
        write(&p, "w-1-0.ksb", &big).unwrap();
        assert_eq!(read(&p, "w-1-0.ksb").unwrap(), big);
        assert_eq!(read(&p, "missing.ksb"), None);
    }

    #[test]
    fn truncated_or_flipped_file_is_rejected() {
        let enc = encode(&ansi_text(10_000));
        assert_eq!(decode(&enc[..enc.len() - 1]), Err(ScrollbackError::Length));
        assert_eq!(decode(&enc[..HEADER_LEN - 1]), Err(ScrollbackError::Short));
        let mut flipped = enc.clone();
        flipped[HEADER_LEN + 3] ^= 1;
        assert_eq!(decode(&flipped), Err(ScrollbackError::Checksum));
        let mut magic = enc.clone();
        magic[0] = b'X';
        assert_eq!(decode(&magic), Err(ScrollbackError::Magic));
        let mut version = enc.clone();
        version[4] = 2;
        assert_eq!(decode(&version), Err(ScrollbackError::Version));
        let too_big = header(0, MAX_PANE_BYTES as u32 + 1, b"abc");
        assert_eq!(decode(&too_big), Err(ScrollbackError::TooLarge));
    }

    #[test]
    fn oversized_file_is_skipped_unread() {
        let (_t, p) = setup("oversized");
        let path = p.own_path("sessions/big.ksb").unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = fs::File::create(&path).unwrap();
        f.set_len(64 * 1024 * 1024).unwrap();
        drop(f);
        let before = DECODE_CALLS.with(|c| c.get());
        assert_eq!(read(&p, "big.ksb"), None);
        assert_eq!(DECODE_CALLS.with(|c| c.get()), before, "never decoded");
        // A sparse file of a valid size does reach decode (and fails there).
        let f = fs::File::create(&path).unwrap();
        f.set_len(1024).unwrap();
        drop(f);
        assert_eq!(read(&p, "big.ksb"), None);
        assert_eq!(DECODE_CALLS.with(|c| c.get()), before + 1);
    }

    #[test]
    fn devices_and_fifos_are_refused_quickly() {
        let (_t, p) = setup("special");
        let dir = p.own_path("sessions").unwrap();
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.ksb")).unwrap();
        let fifo = dir.join("pipe.ksb");
        let ok = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(ok.success());
        let start = std::time::Instant::now();
        let before = DECODE_CALLS.with(|c| c.get());
        assert_eq!(read(&p, "zero.ksb"), None);
        assert_eq!(read(&p, "pipe.ksb"), None);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(DECODE_CALLS.with(|c| c.get()), before, "never decoded");
    }

    #[test]
    fn decompression_bomb_is_refused() {
        // Valid checksum, claims 2 MiB, but the LZ4 stream expands to 4 MiB.
        let bomb = lz4_flex::block::compress(&vec![0u8; 4 * 1024 * 1024]);
        let file = header(FLAG_LZ4, MAX_PANE_BYTES as u32, &bomb);
        assert_eq!(decode(&file), Err(ScrollbackError::Corrupt));
        // A stream that expands to less than claimed is refused too.
        let small = lz4_flex::block::compress(&vec![0u8; 1000]);
        let file = header(FLAG_LZ4, 2000, &small);
        assert_eq!(decode(&file), Err(ScrollbackError::Corrupt));
    }

    #[test]
    fn write_is_atomic() {
        let (_t, p) = setup("atomic");
        let old = ansi_text(5000);
        write(&p, "w-1-0.ksb", &old).unwrap();
        crate::data::FAIL_BEFORE_RENAME.with(|c| c.set(true));
        assert!(write(&p, "w-1-0.ksb", b"new contents").is_err());
        assert_eq!(read(&p, "w-1-0.ksb").unwrap(), old);
        let left = p.list_own(SESSIONS_DIR).unwrap();
        assert_eq!(left, vec!["w-1-0.ksb"], "no temp file left behind");
        write(&p, "w-1-0.ksb", b"new contents").unwrap();
        assert_eq!(read(&p, "w-1-0.ksb").unwrap(), b"new contents");
    }

    #[test]
    fn file_names_are_reduced() {
        assert_eq!(file_name("Win/../A b", 3, 2), "win----a-b-3-2.ksb");
    }
}
