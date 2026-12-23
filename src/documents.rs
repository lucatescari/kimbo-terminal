//! Text files on disk: reading one, noticing that it changed, and the
//! pictures next to it. Everything here blocks: background executor only.
//!
//! A file on screen is asked after now and then ([`read_again`]) instead
//! of being watched: editors and agents save by putting a new file in the
//! old one's place, which ends a watch, and one look at a file's entry
//! costs next to nothing.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{RenderImage, SvgRenderer};
use kimbo_core::document::{self, is_markdown, link_to, Destination, Document, Kind};
use kimbo_core::plain_text;
use kimbo_core::showing::{is_private, Refusal};

use crate::links::preview;
use crate::links::read::{self, read_file};
use crate::links::resolve::{may_open, resolve_in};

/// The largest file shown.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// How often a file on screen is asked after.
pub const LOOK_EVERY: Duration = Duration::from_millis(400);
/// The pixels a document's pictures may take together, 4 bytes each.
const MAX_PIXELS: u64 = 32 * 1024 * 1024;

/// Why a file is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// Missing, unreadable, or not a regular file.
    NotAFile,
    TooLarge,
    NotText,
}

impl From<read::ReadError> for ReadError {
    fn from(error: read::ReadError) -> Self {
        match error {
            read::ReadError::NotAFile => ReadError::NotAFile,
            read::ReadError::TooLarge => ReadError::TooLarge,
        }
    }
}

/// Which version of a file was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    file: (u64, u64),
    size: u64,
    modified: (i64, i64),
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        file: (meta.dev(), meta.ino()),
        size: meta.size(),
        modified: (meta.mtime(), meta.mtime_nsec()),
    })
}

/// A file as it was read.
pub struct Version {
    /// `None` when there was no file.
    pub stamp: Option<Stamp>,
    pub document: Result<Document, ReadError>,
}

pub fn read(path: &Path) -> Version {
    // Before the file is read: a change during the read is a later version.
    let stamp = stamp(path);
    let document = read_document(path);
    Version { stamp, document }
}

fn read_document(path: &Path) -> Result<Document, ReadError> {
    let bytes = read_file(path, MAX_BYTES)?;
    if is_markdown(path) {
        return Ok(document::parse(&String::from_utf8_lossy(&bytes)));
    }
    let text = plain_text::decode(bytes).ok_or(ReadError::NotText)?;
    Ok(plain_text::lines(&text))
}

/// The file's new version, when it is no longer `known`.
pub fn read_again(path: &Path, known: Option<Stamp>) -> Option<Version> {
    (stamp(path) != known).then(|| read(path))
}

/// The real path of `path`, when a program may have it shown.
pub fn may_show(path: &Path, home: Option<&Path>) -> Result<PathBuf, Refusal> {
    let real = path.canonicalize().map_err(|_| Refusal::NoFile)?;
    if !may_open(&real, home) {
        return Err(Refusal::NotAllowed);
    }
    if is_private(path) || is_private(&real) {
        return Err(Refusal::Private);
    }
    match read_document(&real) {
        Ok(_) => Ok(real),
        Err(ReadError::NotAFile) => Err(Refusal::NoFile),
        Err(ReadError::TooLarge) => Err(Refusal::TooLarge),
        Err(ReadError::NotText) => Err(Refusal::NotText),
    }
}

/// `link`, written in the document `from`, as an absolute path.
pub fn beside(from: &Path, link: &str) -> Option<PathBuf> {
    let folder = from.parent()?;
    Some(folder.join(link))
}

/// The pictures of `document` that are files on this Mac, by the source it
/// names, until they take [`MAX_PIXELS`]. A web address is never fetched.
pub fn pictures(
    document: &Document,
    path: &Path,
    home: Option<&Path>,
    renderer: &SvgRenderer,
) -> Vec<(String, Arc<RenderImage>)> {
    let mut room = MAX_PIXELS;
    let mut out: Vec<(String, Arc<RenderImage>)> = Vec::new();
    for row in &document.rows {
        let Kind::Image { src, .. } = &row.kind else {
            continue;
        };
        if out.iter().any(|(known, _)| known == src) {
            continue;
        }
        let Some(picture) = picture(src, path, home, renderer) else {
            continue;
        };
        let size = picture.size(0);
        let pixels = size.width.0.max(0) as u64 * size.height.0.max(0) as u64;
        let Some(left) = room.checked_sub(pixels * picture.frame_count() as u64) else {
            return out;
        };
        room = left;
        out.push((src.clone(), picture));
    }
    out
}

fn picture(
    src: &str,
    path: &Path,
    home: Option<&Path>,
    renderer: &SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let Destination::File(link, _) = link_to(src)? else {
        return None;
    };
    let real = resolve_in(&link, path.parent(), home, false).filter(|p| may_open(p, home))?;
    preview::decode(&*preview::load(&real).ok()?, renderer.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::resolve::testdir::TempDir;

    #[test]
    fn a_new_version_is_noticed_however_it_was_saved() {
        let dir = TempDir::new("documents");
        let file = dir.path().join("a.md");
        std::fs::write(&file, "one").unwrap();
        let first = read(&file);
        assert!(read_again(&file, first.stamp).is_none());

        std::fs::write(dir.path().join("new"), "two").unwrap();
        std::fs::rename(dir.path().join("new"), &file).unwrap();
        let second = read_again(&file, first.stamp).expect("replaced");
        assert_eq!(second.document.unwrap(), document::parse("two"));

        std::fs::remove_file(&file).unwrap();
        let gone = read_again(&file, second.stamp).expect("deleted");
        assert!(gone.stamp.is_none());
        assert_eq!(gone.document.unwrap_err(), ReadError::NotAFile);
        assert!(read_again(&file, None).is_none(), "still gone");
    }

    #[test]
    fn a_huge_file_or_a_folder_is_refused() {
        let dir = TempDir::new("documents-huge");
        let file = dir.path().join("a.md");
        std::fs::write(&file, vec![b'a'; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(read(&file).document.unwrap_err(), ReadError::TooLarge);
        assert_eq!(read(dir.path()).document.unwrap_err(), ReadError::NotAFile);
    }
}
