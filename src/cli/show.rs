//! `kimbo show <file>`: asks the running app, over its notify socket, to
//! show a file beside the terminal the command runs in.

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use kimbo_core::reading::Target;
use kimbo_core::showing::{Refusal, Reply, Request};

use super::{shown, CLI_NAME};
use crate::claude::notify_socket::{socket_path, ANSWER_DEADLINE};
use crate::links::paths::split_location;

/// The first argument that means this command, not a folder to open.
pub const SHOW: &str = "show";

/// For the user's `CLAUDE.md`: how Claude learns that the command exists.
pub const CLAUDE_LINE: &str = "When you finish a plan or a report in a Markdown file, or I ask \
     to see a file, run `kimbo show <file>`, or `kimbo show <file>:<line>` for a place in a \
     text file. It shows the file beside this terminal. If it fails, just tell me the path.";

/// The longest answer read.
const MAX_ANSWER: u64 = 4096;

fn usage() -> String {
    format!(
        "Usage: {CLI_NAME} {SHOW} <file>[:<line>]\n\
         \n\
         Shows a text file or a Markdown page beside this terminal. The keyboard stays in the terminal.\n\
         To open a folder named {SHOW}, use {CLI_NAME} ./{SHOW}\n"
    )
}

/// Runs the command: `args` without `show`, `session` the Claude session it
/// runs in, `ask` hands the request to the app. Returns the exit status.
pub fn run(
    args: &[OsString],
    cwd: &Path,
    session: Option<String>,
    ask: &mut dyn FnMut(&Request) -> Result<Reply, String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        out.write_all(usage().as_bytes()).ok();
        return 0;
    }
    let file = match args {
        [file] if !is_option(file) => file,
        [dashes, file] if dashes == "--" => file,
        _ => {
            err.write_all(usage().as_bytes()).ok();
            return 2;
        }
    };
    let mut fail = |why: &dyn std::fmt::Display| {
        writeln!(err, "{CLI_NAME}: {}: {why}", shown(file)).ok();
        1
    };
    let Some(target) = find(cwd, file) else {
        return fail(&Refusal::NoFile);
    };
    let request = Request {
        target,
        pid: std::process::id(),
        session,
    };
    match ask(&request) {
        Ok(Reply(Ok(()))) => {
            writeln!(out, "Showing {}", shown(request.target.path.as_os_str())).ok();
            0
        }
        Ok(Reply(Err(refusal))) => fail(&refusal),
        Err(why) => fail(&why),
    }
}

/// The file `named` from `cwd`, with a line behind it unless a file really
/// has that name.
fn find(cwd: &Path, named: &OsStr) -> Option<Target> {
    if let Ok(path) = cwd.join(named).canonicalize() {
        return Some(path.into());
    }
    let (file, line) = split_location(named.to_str()?);
    let path = cwd.join(file).canonicalize().ok()?;
    line.map(|_| Target { path, line })
}

fn is_option(arg: &OsStr) -> bool {
    arg.len() > 1 && arg.as_encoded_bytes().starts_with(b"-")
}

/// The production `ask`: one line to the socket under `home`, one back.
pub fn ask_app(home: &Path, request: &Request) -> Result<Reply, String> {
    let line = request
        .line()
        .ok_or("its path is not readable text (UTF-8)")?;
    let mut stream = UnixStream::connect(socket_path(home)).map_err(|e| match e.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => "Kimbo is not running".to_owned(),
        ErrorKind::PermissionDenied => {
            "Kimbo cannot be reached from here; a sandbox may block it".to_owned()
        }
        _ => format!("Kimbo cannot be reached: {e}"),
    })?;
    let unanswered = |_| "Kimbo did not answer; if it was just updated, restart it".to_owned();
    // Longer than the app takes to give up, so its own answer arrives.
    let patience = Some(ANSWER_DEADLINE + Duration::from_secs(2));
    stream.set_read_timeout(patience).map_err(unanswered)?;
    stream.set_write_timeout(patience).map_err(unanswered)?;
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(unanswered)?;
    let mut answer = String::new();
    stream
        .take(MAX_ANSWER)
        .read_to_string(&mut answer)
        .map_err(unanswered)?;
    Reply::parse(&answer).ok_or_else(|| unanswered(ErrorKind::InvalidData.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("kimbo-show-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("docs")).unwrap();
            let dir = dir.canonicalize().unwrap();
            std::fs::write(dir.join("docs/plan.md"), "# Plan\n").unwrap();
            std::fs::write(dir.join("a.txt"), "x").unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    type Ran = (u8, String, String, Vec<Request>);

    fn run_in(cwd: &Path, args: &[&str], answer: Result<Reply, String>) -> Ran {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err, mut asked) = (Vec::new(), Vec::new(), Vec::new());
        let code = run(
            &args,
            cwd,
            Some("s-1".into()),
            &mut |request| {
                asked.push(request.clone());
                answer.clone()
            },
            &mut out,
            &mut err,
        );
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (code, text(out), text(err), asked)
    }

    #[test]
    fn a_file_is_asked_for_by_its_full_path() {
        let temp = Temp::new("path");
        let plan = temp.0.join("docs/plan.md");
        let (code, out, err, asked) = run_in(
            &temp.0.join("docs"),
            &["../docs/plan.md"],
            Ok(Reply(Ok(()))),
        );
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(out, format!("Showing {}\n", plan.display()));
        assert_eq!(
            asked,
            [Request {
                target: plan.into(),
                pid: std::process::id(),
                session: Some("s-1".into()),
            }]
        );
    }

    #[test]
    fn a_line_may_follow_the_name() {
        let temp = Temp::new("line");
        std::fs::write(temp.0.join("odd:3"), "x").unwrap();
        for (named, file, line) in [
            ("a.txt:42", "a.txt", Some(42)),
            ("a.txt:42:7", "a.txt", Some(42)),
            ("a.txt", "a.txt", None),
            ("odd:3", "odd:3", None),
        ] {
            let (code, _, err, asked) = run_in(&temp.0, &[named], Ok(Reply(Ok(()))));
            assert_eq!((code, err.as_str()), (0, ""), "{named}");
            let path = temp.0.join(file);
            assert_eq!(asked[0].target, Target { path, line }, "{named}");
        }
    }

    #[test]
    fn a_wrong_file_never_reaches_the_app() {
        let temp = Temp::new("wrong");
        for (args, code, says) in [
            (&["none.md"][..], 1, "kimbo: none.md: no such file"),
            (&["none.md:3"], 1, "kimbo: none.md:3: no such file"),
            (&[], 2, "Usage: kimbo show"),
            (&["docs/plan.md", "a.txt"], 2, "Usage: kimbo show"),
            (&["--wait"], 2, "Usage: kimbo show"),
        ] {
            let (got, out, err, asked) = run_in(&temp.0, args, Ok(Reply(Ok(()))));
            assert_eq!((got, out.as_str()), (code, ""), "{args:?}");
            assert!(err.starts_with(says), "{args:?}: {err}");
            assert!(asked.is_empty(), "{args:?}");
        }
    }

    #[test]
    fn a_refusal_is_an_error_with_its_reason() {
        let temp = Temp::new("refused");
        let refused = Ok(Reply(Err(Refusal::InUse)));
        for (answer, says) in [
            (refused, "another file is being read in this tab"),
            (Err("Kimbo is not running".into()), "Kimbo is not running"),
        ] {
            let (code, out, err, _) = run_in(&temp.0, &["docs/plan.md"], answer);
            assert_eq!((code, out.as_str()), (1, ""));
            assert!(
                err.starts_with(&format!("kimbo: docs/plan.md: {says}")),
                "{err}"
            );
        }
    }

    #[test]
    fn without_the_app_it_says_so() {
        let temp = Temp::new("alone");
        let request = Request {
            target: PathBuf::from("/a/plan.md").into(),
            pid: 1,
            session: None,
        };
        let answer = ask_app(&temp.0, &request);
        assert_eq!(answer, Err("Kimbo is not running".to_owned()));
    }
}
