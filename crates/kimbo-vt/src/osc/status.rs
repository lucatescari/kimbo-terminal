//! OSC 7501, the program status protocol (revision 0.4): a program says
//! whether it is idle, working, waiting for the user, finished or failed.
//!
//! A report is untrusted. One that breaks a limit, does not decode or holds
//! a control character is dropped whole. Nothing of a report is ever sent
//! back: the only reply is [`QUERY_REPLY`].

use super::decode_base64;

/// The answer to `OSC 7501 ; ?`, without the introducer and terminator.
pub const QUERY_REPLY: &str =
    "7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth";

/// The longest sequence taken, its introducer and terminator included.
const MAX_SEQUENCE: usize = 4096;
/// `ESC ] 7501 ;` and `ESC \`, the bytes around the payload.
const AROUND_PAYLOAD: usize = 9;
const MAX_KEY: usize = 16;
const MAX_MESSAGE: usize = 2732;
const MAX_TITLE: usize = 256;
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_ID_SEGMENT: usize = 32;
const MAX_ID_DEPTH: usize = 8;

/// What a program says it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgramState {
    /// At rest, waiting for the next instruction.
    Idle,
    Working,
    /// Finished; the user has not seen the result yet.
    Done,
    /// Cannot go on until the user does something.
    Blocked(Option<BlockedOn>),
    /// Failed and stopped.
    Error,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockedOn {
    Permission,
    Question,
    Auth,
}

/// One program's status, as it reported it. The texts hold no control
/// characters; anything else is unchecked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    /// 0 to 100, for a program that works or is blocked.
    pub progress: Option<u8>,
    /// The program's name for itself, e.g. `cargo`. Any program can claim
    /// any name.
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
}

/// A status report. `id` is the record it is about: empty for the
/// program's own, `build/test` for one below `build`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusReport {
    /// Replaces the record.
    Set { id: String, status: ProgramStatus },
    /// Removes the record and every one below it.
    Clear { id: String },
}

/// The report in an OSC 7501 payload, `None` when it is to be ignored.
pub(super) fn parse(payload: &[u8]) -> Option<StatusReport> {
    if payload.len() + AROUND_PAYLOAD > MAX_SEQUENCE {
        return None;
    }
    let mut fields = Fields::default();
    for pair in payload.split(|&b| b == b':') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        let (key, value) = (pair[..eq].trim_ascii(), pair[eq + 1..].trim_ascii());
        if key.len() > MAX_KEY {
            return None;
        }
        if key.is_empty() || !value.iter().all(|&b| is_value_byte(b)) {
            continue;
        }
        fields.take(key, value)?;
    }
    fields.report()
}

fn is_value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b)
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

#[derive(Default)]
struct Fields<'a> {
    state: &'a [u8],
    id: &'a [u8],
    kind: &'a [u8],
    progress: &'a [u8],
    app: &'a [u8],
    title: &'a [u8],
    message: &'a [u8],
}

impl<'a> Fields<'a> {
    /// Keeps one pair, the last of a key winning. `None` when it breaks a
    /// limit.
    fn take(&mut self, key: &[u8], value: &'a [u8]) -> Option<()> {
        let (field, max) = match key {
            b"state" => (&mut self.state, usize::MAX),
            b"id" => (&mut self.id, MAX_ID),
            b"kind" => (&mut self.kind, usize::MAX),
            b"progress" => (&mut self.progress, usize::MAX),
            b"app" => (&mut self.app, MAX_APP),
            b"title" => (&mut self.title, MAX_TITLE),
            b"msg" => (&mut self.message, MAX_MESSAGE),
            _ => return Some(()),
        };
        *field = value;
        (value.len() <= max).then_some(())
    }

    fn report(self) -> Option<StatusReport> {
        let id = record_id(self.id)?;
        // Decoded for every state: text that does not decode drops the
        // report, a clear included.
        let (title, message) = (text(self.title)?, text(self.message)?);
        let state = match self.state {
            b"idle" => ProgramState::Idle,
            b"working" => ProgramState::Working,
            b"done" => ProgramState::Done,
            b"error" => ProgramState::Error,
            b"blocked" => ProgramState::Blocked(match self.kind {
                b"permission" => Some(BlockedOn::Permission),
                b"question" => Some(BlockedOn::Question),
                b"auth" => Some(BlockedOn::Auth),
                _ => None,
            }),
            b"clear" => return Some(StatusReport::Clear { id }),
            _ => return None,
        };
        let takes_progress = matches!(state, ProgramState::Working | ProgramState::Blocked(_));
        Some(StatusReport::Set {
            id,
            status: ProgramStatus {
                state,
                progress: takes_progress.then(|| percent(self.progress)).flatten(),
                app: name(self.app),
                title,
                message,
            },
        })
    }
}

fn percent(value: &[u8]) -> Option<u8> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n: u8 = std::str::from_utf8(value).ok()?.parse().ok()?;
    (n <= 100).then_some(n)
}

fn name(value: &[u8]) -> Option<String> {
    let valid = !value.is_empty() && value.iter().all(|&b| is_name_byte(b));
    valid.then(|| String::from_utf8_lossy(value).into_owned())
}

/// The outer `None` drops the report.
fn record_id(value: &[u8]) -> Option<String> {
    if value.is_empty() {
        return Some(String::new());
    }
    let mut segments = value.split(|&b| b == b'/');
    let valid = segments.clone().count() <= MAX_ID_DEPTH
        && segments.all(|s| {
            !s.is_empty() && s.len() <= MAX_ID_SEGMENT && s.iter().all(|&b| is_name_byte(b))
        });
    valid.then(|| String::from_utf8_lossy(value).into_owned())
}

/// Decoded text; the outer `None` drops the report.
fn text(value: &[u8]) -> Option<Option<String>> {
    if value.is_empty() {
        return Some(None);
    }
    let text = String::from_utf8(decode_base64(value)?).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some((!text.is_empty()).then_some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::encode_base64;

    fn b64(text: &str) -> String {
        String::from_utf8(encode_base64(text.as_bytes())).unwrap()
    }

    fn set(payload: &str) -> Option<(String, ProgramStatus)> {
        match parse(payload.as_bytes())? {
            StatusReport::Set { id, status } => Some((id, status)),
            StatusReport::Clear { .. } => None,
        }
    }

    // The example at the top of the specification.
    #[test]
    fn a_blocked_report_with_everything() {
        let (id, status) = set("state=blocked:kind=permission:app=terraform:\
             msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/")
        .unwrap();
        assert_eq!(id, "");
        assert_eq!(
            status.state,
            ProgramState::Blocked(Some(BlockedOn::Permission))
        );
        assert_eq!(status.app.as_deref(), Some("terraform"));
        assert_eq!(
            status.message.as_deref(),
            Some("Apply 3 to add, 1 to change, 0 to destroy?")
        );
    }

    #[test]
    fn progress_counts_only_while_working_or_blocked() {
        let progress = |payload: &str| set(payload).unwrap().1.progress;
        assert_eq!(progress("state=working:progress=40"), Some(40));
        assert_eq!(progress("state=blocked:progress=0"), Some(0));
        assert_eq!(progress("state=done:progress=40"), None);
        for bad in ["101", "-1", "+5", "4.5", "x", "999999"] {
            assert_eq!(progress(&format!("state=working:progress={bad}")), None);
        }
    }

    #[test]
    fn unknown_and_malformed_pairs_are_skipped() {
        let (id, status) = set(" state = working :nonsense:=x:new=1:app=a!b:id=a/b").unwrap();
        assert_eq!((id.as_str(), status.state), ("a/b", ProgramState::Working));
        assert_eq!(status.app, None);
        assert_eq!(
            set("state=idle:state=done").unwrap().1.state,
            ProgramState::Done
        );
    }

    #[test]
    fn a_report_without_a_known_state_is_ignored() {
        for payload in ["", "app=x", "state=", "state=sleeping", "state=WORKING"] {
            assert_eq!(parse(payload.as_bytes()), None, "{payload}");
        }
    }

    #[test]
    fn a_malformed_id_never_reaches_the_root_record() {
        let long = "a".repeat(33);
        let deep = ["a"; 9].join("/");
        for id in ["/", "a/", "/a", "a//b", "a,b", long.as_str(), deep.as_str()] {
            let payload = format!("state=clear:id={id}");
            assert_eq!(parse(payload.as_bytes()), None, "{id}");
        }
        assert_eq!(
            parse(b"state=clear:id=a/b"),
            Some(StatusReport::Clear { id: "a/b".into() })
        );
    }

    #[test]
    fn text_with_a_control_character_drops_the_report() {
        for bad in ["a\x1b[31m", "a\nb", "a\u{9b}b", "\u{7f}"] {
            let payload = format!("state=working:msg={}", b64(bad));
            assert_eq!(parse(payload.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(parse(b"state=working:msg=A"), None);
        assert_eq!(parse(b"state=working:title=/w=="), None);
    }

    #[test]
    fn a_report_over_a_limit_is_dropped_whole() {
        let fits = format!("state=working:msg={}", b64(&"x".repeat(2048)));
        assert_eq!(set(&fits).unwrap().1.message.unwrap().len(), 2048);
        let cases = [
            format!("state=working:msg={}", b64(&"x".repeat(2050))),
            format!("state=working:title={}", b64(&"x".repeat(193))),
            format!("state=working:app={}", "x".repeat(33)),
            format!("state=working:{}=1", "k".repeat(17)),
            format!("state=working:x={}", "x".repeat(4096)),
        ];
        for payload in &cases {
            assert_eq!(parse(payload.as_bytes()), None);
        }
    }
}
