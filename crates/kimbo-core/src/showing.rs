//! `kimbo show <file>`: what the command asks the app, what the app
//! answers, and when a program may put a file beside a terminal.
//!
//! Both ends exchange one JSON line. The app treats the request as a claim
//! by an unknown program: the answer carries a reason, never anything read
//! from the file.

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::reading;

/// The `kind` of the request's line.
const KIND: &str = "show";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// Absolute.
    pub path: PathBuf,
    /// The process that asks. Its terminal shows the file.
    pub pid: u32,
    /// The Claude session it runs in, for a process that is not under its
    /// terminal's shell (in tmux, for example).
    pub session: Option<String>,
}

impl Request {
    /// The request as one line, without the line's end. `None` for a path
    /// that is not UTF-8.
    pub fn line(&self) -> Option<String> {
        let path = self.path.to_str()?;
        Some(
            json!({ "kind": KIND, "path": path, "pid": self.pid, "session": self.session })
                .to_string(),
        )
    }

    /// `None` for any other line, a relative path included.
    pub fn parse(line: &str) -> Option<Request> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        if value.get("kind")?.as_str()? != KIND {
            return None;
        }
        let path = PathBuf::from(value.get("path")?.as_str()?);
        let pid = u32::try_from(value.get("pid")?.as_u64()?).ok()?;
        let session = match value.get("session") {
            None | Some(Value::Null) => None,
            Some(session) => Some(session.as_str()?.to_owned()),
        };
        path.is_absolute().then_some(Request { path, pid, session })
    }
}

/// Why a file is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotMarkdown,
    NoFile,
    TooLarge,
    NotAllowed,
    NoPane,
    TooNarrow,
    InUse,
    TooMany,
    Failed,
}

impl Refusal {
    const ALL: [Refusal; 9] = [
        Refusal::NotMarkdown,
        Refusal::NoFile,
        Refusal::TooLarge,
        Refusal::NotAllowed,
        Refusal::NoPane,
        Refusal::TooNarrow,
        Refusal::InUse,
        Refusal::TooMany,
        Refusal::Failed,
    ];

    fn code(self) -> &'static str {
        match self {
            Refusal::NotMarkdown => "not-markdown",
            Refusal::NoFile => "no-file",
            Refusal::TooLarge => "too-large",
            Refusal::NotAllowed => "not-allowed",
            Refusal::NoPane => "no-pane",
            Refusal::TooNarrow => "too-narrow",
            Refusal::InUse => "in-use",
            Refusal::TooMany => "too-many",
            Refusal::Failed => "failed",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::NotMarkdown => "only Markdown files can be shown",
            Refusal::NoFile => "no such file, or it cannot be read",
            Refusal::TooLarge => "the file is larger than 2 MB",
            Refusal::NotAllowed => "Kimbo does not open files in this folder",
            Refusal::NoPane => "this command does not run in a Kimbo tab",
            Refusal::TooNarrow => {
                "the Kimbo window is too narrow to show a file beside the terminal"
            }
            Refusal::InUse => {
                "another file is being read in this tab; it has to be closed there first"
            }
            Refusal::TooMany => "too many files in a short time; try again in a few seconds",
            Refusal::Failed => "Kimbo could not show the file",
        })
    }
}

/// The answer to a [`Request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply(pub Result<(), Refusal>);

impl Reply {
    /// The answer as one line, without the line's end.
    pub fn line(self) -> String {
        match self.0 {
            Ok(()) => json!({ "ok": true }),
            Err(refusal) => json!({ "ok": false, "why": refusal.code() }),
        }
        .to_string()
    }

    /// `None` for a line that is no answer. A reason this version does not
    /// know is [`Refusal::Failed`].
    pub fn parse(line: &str) -> Option<Reply> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        if value.get("ok")?.as_bool()? {
            return Some(Reply(Ok(())));
        }
        let why = value.get("why").and_then(Value::as_str);
        let refusal = Refusal::ALL.into_iter().find(|r| Some(r.code()) == why);
        Some(Reply(Err(refusal.unwrap_or(Refusal::Failed))))
    }
}

/// The file a tab's reader shows when a program asks for another.
#[derive(Clone, Copy, Debug)]
pub struct Open<'a> {
    pub path: &'a Path,
    /// A program put it there, not the user.
    pub by_program: bool,
    /// The reader has the tab's keys.
    pub has_keys: bool,
}

/// What to do with a request that may be followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// The file is on screen already and follows its changes by itself.
    Nothing,
    Show,
}

/// Whether a program may show `wanted` in a tab whose reader shows `open`,
/// in a window `width` wide. It never replaces a file the user opened or
/// is reading, and never covers the terminal.
pub fn decide(open: Option<Open>, wanted: &Path, width: f32) -> Result<Act, Refusal> {
    if open.is_some_and(|open| open.path == wanted) {
        return Ok(Act::Nothing);
    }
    if open.is_some_and(|open| !open.by_program || open.has_keys) {
        return Err(Refusal::InUse);
    }
    if reading::width(width, reading::SHARE).is_none() {
        return Err(Refusal::TooNarrow);
    }
    Ok(Act::Show)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_survives_its_line() {
        for session in [None, Some("a-1".to_owned())] {
            let request = Request {
                path: "/a/my \"plan\"\n.md".into(),
                pid: 7,
                session,
            };
            let line = request.line().unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(Request::parse(&line), Some(request));
        }
    }

    #[test]
    fn other_lines_are_no_request() {
        for line in [
            "",
            "[]",
            r#"{"kind":"stop","session_id":"a"}"#,
            r#"{"kind":"show","path":"plan.md","pid":7}"#,
            r#"{"kind":"show","path":"/plan.md"}"#,
            r#"{"kind":"show","path":"/plan.md","pid":-1}"#,
            r#"{"kind":"show","path":"/plan.md","pid":4294967296}"#,
            r#"{"kind":"show","path":"/plan.md","pid":7,"session":3}"#,
        ] {
            assert_eq!(Request::parse(line), None, "{line}");
        }
    }

    #[test]
    fn an_answer_survives_its_line() {
        let refusals = Refusal::ALL.into_iter().map(Err);
        for answer in refusals.chain([Ok(())]) {
            assert_eq!(Reply::parse(&Reply(answer).line()), Some(Reply(answer)));
        }
        assert_eq!(Reply::parse(""), None);
        assert_eq!(
            Reply::parse(r#"{"ok":false,"why":"from a later version"}"#),
            Some(Reply(Err(Refusal::Failed)))
        );
    }

    const PLAN: &str = "/a/plan.md";

    fn open(path: &str, by_program: bool, has_keys: bool) -> Option<Open<'_>> {
        Some(Open {
            path: Path::new(path),
            by_program,
            has_keys,
        })
    }

    #[test]
    fn a_program_replaces_only_what_a_program_opened() {
        let ask = |open| decide(open, Path::new(PLAN), 1200.0);
        assert_eq!(ask(None), Ok(Act::Show));
        assert_eq!(ask(open("/a/old.md", true, false)), Ok(Act::Show));
        assert_eq!(ask(open("/a/old.md", false, false)), Err(Refusal::InUse));
        assert_eq!(ask(open("/a/old.md", true, true)), Err(Refusal::InUse));
        assert_eq!(ask(open(PLAN, false, true)), Ok(Act::Nothing));
    }

    #[test]
    fn a_program_never_covers_the_terminal() {
        let ask = |width| decide(None, Path::new(PLAN), width);
        assert_eq!(ask(640.0), Ok(Act::Show));
        assert_eq!(ask(639.0), Err(Refusal::TooNarrow));
    }
}
