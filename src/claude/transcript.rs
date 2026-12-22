//! The totals of a session's transcript (`projects/<dir>/<session>.jsonl`),
//! kept between reads so a poll parses only the lines added since the last
//! one. A long session's transcript is tens of megabytes.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Deserialize;

use super::probe::{for_each_line, open_regular};

/// Most transcript bytes summed: a longer transcript's tail is not counted.
const TRANSCRIPT_CAP: u64 = 256 * 1024 * 1024;
/// Longest transcript line parsed; a longer one is skipped.
const LINE_CAP: usize = 8 * 1024 * 1024;
/// How many bytes before the kept position are compared with the file, to
/// notice one that was rewritten in place.
const SEAM: u64 = 128;

/// What a transcript adds up to: tokens, `user` and `assistant` lines as
/// messages, `tool_use` blocks of assistant lines as tools, and the last
/// model and permission mode seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) model: Option<String>,
    pub(crate) permission_mode: Option<String>,
    pub(crate) message_count: u32,
    pub(crate) tool_count: u32,
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "permissionMode")]
    permission_mode: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    model: Option<String>,
    usage: Option<Usage>,
    #[serde(default)]
    content: Content,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Content {
    Blocks(Vec<Block>),
    #[default]
    #[serde(skip)]
    None,
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl Stats {
    /// Adds one line; a line that does not parse is skipped.
    fn add(&mut self, line: &[u8]) {
        let Ok(line) = serde_json::from_slice::<Line>(line) else {
            return;
        };
        let kind = line.kind.as_deref().unwrap_or("");
        if kind == "permission-mode" {
            if let Some(mode) = line.permission_mode {
                self.permission_mode = Some(mode);
            }
            return;
        }
        let assistant = kind == "assistant";
        if assistant || kind == "user" {
            self.message_count = self.message_count.saturating_add(1);
        }
        let Some(message) = line.message else {
            return;
        };
        if let Some(usage) = message.usage {
            self.input_tokens = self
                .input_tokens
                .saturating_add(usage.input_tokens.unwrap_or(0));
            self.output_tokens = self
                .output_tokens
                .saturating_add(usage.output_tokens.unwrap_or(0));
        }
        if let Some(model) = message.model {
            self.model = Some(model);
        }
        if let (true, Content::Blocks(blocks)) = (assistant, &message.content) {
            let tools = blocks
                .iter()
                .filter(|b| b.kind.as_deref() == Some("tool_use"))
                .count();
            self.tool_count = self.tool_count.saturating_add(tools as u32);
        }
    }
}

/// How far one transcript was read.
#[derive(Default)]
struct Position {
    /// The file's device and inode.
    file: (u64, u64),
    /// Where the first line not yet counted starts.
    offset: u64,
    /// The bytes right before `offset`.
    seam: Vec<u8>,
    /// The totals of everything before `offset`.
    stats: Stats,
    /// Read since the last [`Transcripts::forget_unread`].
    used: bool,
}

impl Position {
    /// Whether `file` still holds what was counted: the same file, not
    /// shorter, with the same bytes before the position.
    fn holds(&self, file: &mut File, id: (u64, u64), len: u64) -> bool {
        self.file == id
            && len >= self.offset
            && read_seam(file, self.offset).as_ref() == Some(&self.seam)
    }
}

/// The up to [`SEAM`] bytes before `offset`.
fn read_seam(file: &mut File, offset: u64) -> Option<Vec<u8>> {
    let size = offset.min(SEAM);
    file.seek(SeekFrom::Start(offset - size)).ok()?;
    let mut bytes = vec![0; size as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// The transcripts read so far. Blocking I/O: read on a background
/// executor.
#[derive(Default)]
pub struct Transcripts(Mutex<HashMap<PathBuf, Position>>);

impl Transcripts {
    /// The totals of the transcript at `path`; zero when it is not a
    /// regular file. Reads only what was added since the last call, or all
    /// of it when the file was replaced, cut or rewritten.
    pub(crate) fn read(&self, path: &Path) -> Stats {
        // Taken out, so no lock is held while the file is read.
        let kept = self.lock().remove(path);
        let Some((mut file, len)) = open_regular(path) else {
            return Stats::default();
        };
        let Ok(meta) = file.metadata() else {
            return Stats::default();
        };
        let id = (meta.dev(), meta.ino());
        let mut at = match kept {
            Some(at) if at.holds(&mut file, id, len) => at,
            _ => Position {
                file: id,
                ..Position::default()
            },
        };
        if file.seek(SeekFrom::Start(at.offset)).is_err() {
            return at.stats;
        }
        // A last line without its newline may still be being written: it
        // counts now, and is read again next time.
        let mut open_line = None;
        let left = TRANSCRIPT_CAP.saturating_sub(at.offset);
        let read = for_each_line(BufReader::new(&file), left, LINE_CAP, |line, ended| {
            if ended {
                at.stats.add(line);
            } else {
                open_line = Some(line.to_vec());
            }
        });
        let mut stats = at.stats.clone();
        if let Some(line) = open_line {
            stats.add(&line);
        }
        at.offset += read;
        at.used = true;
        if let Some(seam) = read_seam(&mut file, at.offset) {
            at.seam = seam;
            self.lock().insert(path.to_path_buf(), at);
        }
        stats
    }

    /// Drops the transcripts nobody read since the last call.
    pub(crate) fn forget_unread(&self) {
        self.lock()
            .retain(|_, at| std::mem::replace(&mut at.used, false));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Position>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-transcript-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("t.jsonl")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    /// An assistant line worth `tokens` output tokens, always equally long.
    fn line(tokens: u32) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"usage":{{"input_tokens":1,"output_tokens":{tokens:>3}}},"content":[]}}}}"#
        )
    }

    fn append(path: &Path, text: &str) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn totals(stats: &Stats) -> (u64, u32) {
        (stats.output_tokens, stats.message_count)
    }

    /// Lines already counted are not read again: their numbers change in
    /// the file, far before the position, and the totals keep the old ones.
    #[test]
    fn only_added_lines_are_read() {
        let dir = Dir::new();
        let path = dir.file();
        let ten: String = (0..10).map(|_| line(5) + "\n").collect();
        append(&path, &ten);
        let transcripts = Transcripts::default();
        assert_eq!(totals(&transcripts.read(&path)), (50, 10));

        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all(line(900).as_bytes()).unwrap();
        append(&path, &(line(7) + "\n"));
        assert_eq!(totals(&transcripts.read(&path)), (57, 11));
        assert_eq!(totals(&transcripts.read(&path)), (57, 11), "nothing new");
        assert_eq!(
            totals(&Transcripts::default().read(&path)),
            (952, 11),
            "a first read counts the whole file"
        );
    }

    /// A line caught half written counts once, when it is whole.
    #[test]
    fn a_half_written_line_counts_once() {
        let dir = Dir::new();
        let path = dir.file();
        let next = line(8);
        append(&path, &(line(5) + "\n" + &next[..20]));
        let transcripts = Transcripts::default();
        assert_eq!(totals(&transcripts.read(&path)), (5, 1));
        append(&path, &next[20..]);
        assert_eq!(totals(&transcripts.read(&path)), (13, 2), "no newline yet");
        append(&path, "\n");
        assert_eq!(totals(&transcripts.read(&path)), (13, 2));
    }

    /// A transcript that was cut, rewritten or replaced is counted anew.
    #[test]
    fn a_changed_file_is_read_from_the_start() {
        let dir = Dir::new();
        let path = dir.file();
        let transcripts = Transcripts::default();
        append(&path, &(line(5) + "\n" + &line(5) + "\n"));
        assert_eq!(totals(&transcripts.read(&path)), (10, 2));

        std::fs::write(&path, line(3) + "\n").unwrap();
        assert_eq!(totals(&transcripts.read(&path)), (3, 1), "cut");

        std::fs::write(&path, line(4) + "\n" + &line(4) + "\n").unwrap();
        assert_eq!(totals(&transcripts.read(&path)), (8, 2), "rewritten");

        let other = dir.0.join("other");
        std::fs::write(&other, line(6) + "\n" + &line(4) + "\n" + &line(1) + "\n").unwrap();
        std::fs::rename(&other, &path).unwrap();
        assert_eq!(totals(&transcripts.read(&path)), (11, 3), "replaced");

        std::fs::remove_file(&path).unwrap();
        assert_eq!(transcripts.read(&path), Stats::default(), "gone");
    }

    /// Two sessions keep their own totals, and one nobody asks for any
    /// more is dropped.
    #[test]
    fn transcripts_are_kept_apart_and_dropped_when_unread() {
        let dir = Dir::new();
        let (a, b) = (dir.file(), dir.0.join("b.jsonl"));
        append(&a, &(line(5) + "\n"));
        append(&b, &(line(9) + "\n"));
        let transcripts = Transcripts::default();
        assert_eq!(totals(&transcripts.read(&a)), (5, 1));
        assert_eq!(totals(&transcripts.read(&b)), (9, 1));
        transcripts.forget_unread();
        assert_eq!(totals(&transcripts.read(&a)), (5, 1));
        transcripts.forget_unread();
        let kept: Vec<_> = transcripts.lock().keys().cloned().collect();
        assert_eq!(kept, [a]);
    }
}
