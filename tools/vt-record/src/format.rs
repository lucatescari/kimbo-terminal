//! The `.kvtrec` recording format, version 1.
//!
//! A header line `kvtrec 1 <cols> <rows>\n`, then frames:
//!
//! - `O <len>\n` followed by exactly `len` bytes of program output (no
//!   newline after them, the bytes are taken as they are);
//! - `R <cols> <rows>\n`, a resize.
//!
//! The recording has no timing: replay feeds the frames in order.

use std::io::{self, Write};
use std::path::Path;

/// A recorded session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    /// The terminal size when recording started.
    pub cols: u16,
    pub rows: u16,
    pub frames: Vec<Frame>,
}

/// One frame of a recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// Bytes the program wrote to the terminal.
    Output(Vec<u8>),
    /// The terminal was resized to `cols` x `rows`.
    Resize(u16, u16),
}

const MAGIC: &str = "kvtrec";
const VERSION: &str = "1";

/// The file bytes of `rec`.
pub fn encode(rec: &Recording) -> Vec<u8> {
    let mut w = Writer::new(Vec::new(), rec.cols, rec.rows).expect("writing to a Vec");
    for f in &rec.frames {
        match f {
            Frame::Output(b) => w.output(b),
            Frame::Resize(c, r) => w.resize(*c, *r),
        }
        .expect("writing to a Vec");
    }
    w.finish().expect("writing to a Vec")
}

fn bad(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Parse the file bytes of a recording.
pub fn decode(bytes: &[u8]) -> io::Result<Recording> {
    let mut pos = 0;
    let header = line(bytes, &mut pos)?;
    let fields: Vec<&str> = header.split(' ').collect();
    let (cols, rows) = match fields.as_slice() {
        [MAGIC, VERSION, c, r] => (size(c)?, size(r)?),
        _ => return Err(bad(format!("not a kvtrec 1 header: {header:?}"))),
    };
    let mut frames = Vec::new();
    while pos < bytes.len() {
        let l = line(bytes, &mut pos)?;
        let fields: Vec<&str> = l.split(' ').collect();
        match fields.as_slice() {
            ["O", len] => {
                let len: usize = len
                    .parse()
                    .map_err(|_| bad(format!("bad output length {len:?}")))?;
                let end = pos
                    .checked_add(len)
                    .filter(|&e| e <= bytes.len())
                    .ok_or_else(|| bad(format!("output frame of {len} bytes is cut short")))?;
                frames.push(Frame::Output(bytes[pos..end].to_vec()));
                pos = end;
            }
            ["R", c, r] => frames.push(Frame::Resize(size(c)?, size(r)?)),
            _ => return Err(bad(format!("bad frame header {l:?}"))),
        }
    }
    Ok(Recording { cols, rows, frames })
}

/// One `\n`-terminated ASCII line starting at `pos`, advancing past it.
fn line<'a>(bytes: &'a [u8], pos: &mut usize) -> io::Result<&'a str> {
    let rest = &bytes[*pos..];
    let n = rest
        .iter()
        .take(64)
        .position(|&b| b == b'\n')
        .ok_or_else(|| bad("missing or overlong header line".into()))?;
    let l = std::str::from_utf8(&rest[..n]).map_err(|_| bad("header line is not text".into()))?;
    *pos += n + 1;
    Ok(l)
}

fn size(s: &str) -> io::Result<u16> {
    match s.parse::<u16>() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(bad(format!("bad size {s:?}"))),
    }
}

/// Read a recording from a file.
pub fn read(path: &Path) -> io::Result<Recording> {
    decode(&std::fs::read(path)?)
}

/// Write a recording to a file, replacing it.
pub fn write(path: &Path, rec: &Recording) -> io::Result<()> {
    std::fs::write(path, encode(rec))
}

/// Writes a recording frame by frame, as the recorder produces it, so a
/// session cut short still leaves a readable file.
pub struct Writer<W: Write> {
    out: W,
}

impl<W: Write> Writer<W> {
    /// Write the header for a recording that starts at `cols` x `rows`.
    pub fn new(mut out: W, cols: u16, rows: u16) -> io::Result<Self> {
        writeln!(out, "{MAGIC} {VERSION} {cols} {rows}")?;
        Ok(Self { out })
    }

    pub fn output(&mut self, bytes: &[u8]) -> io::Result<()> {
        writeln!(self.out, "O {}", bytes.len())?;
        self.out.write_all(bytes)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        writeln!(self.out, "R {cols} {rows}")
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    /// Flush and hand back the underlying writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.out.flush()?;
        Ok(self.out)
    }
}
