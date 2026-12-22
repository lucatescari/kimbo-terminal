//! Reading a file a link names. Blocks: background executor only.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// `O_NONBLOCK` from `<fcntl.h>` (no `libc` dependency for one flag).
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// Missing, unreadable, or not a regular file.
    NotAFile,
    TooLarge,
}

/// The bytes of the regular file `path`, `max` at most.
pub fn read_file(path: &Path, max: u64) -> Result<Vec<u8>, ReadError> {
    // A FIFO (a tar archive can carry one named `x.png`) would block the
    // open until a writer comes: refuse anything that is not a regular
    // file first, and open without blocking in case the path was swapped
    // for one in between. The check on the opened file below stays.
    let before = std::fs::metadata(path).map_err(|_| ReadError::NotAFile)?;
    if !before.is_file() {
        return Err(ReadError::NotAFile);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .map_err(|_| ReadError::NotAFile)?;
    let meta = file.metadata().map_err(|_| ReadError::NotAFile)?;
    if !meta.is_file() {
        return Err(ReadError::NotAFile);
    }
    if meta.len() > max {
        return Err(ReadError::TooLarge);
    }
    // The file may grow after the check: read one byte past the cap at most.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadError::NotAFile)?;
    if bytes.len() as u64 > max {
        return Err(ReadError::TooLarge);
    }
    Ok(bytes)
}
