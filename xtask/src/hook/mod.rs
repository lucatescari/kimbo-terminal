//! Claude Code hooks: `cargo xtask hook <event>` reads the event's JSON on
//! stdin. Exit 2 blocks (the tool call, or the end of the turn) and hands
//! stderr to Claude; every other outcome is 0. A hook that cannot run, or
//! panics, lets the action through: CI still has the final say.
//!
//! `KIMBO_HOOKS=off` turns every hook off.

mod bash_guard;
mod diff;
mod edits;
mod post_edit;
mod pre_edit;
mod shell;
mod stop;

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// What a hook decided.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Blocks, with the message Claude sees.
    Block(String),
}

/// The event JSON Claude Code hands a hook.
#[derive(Debug, Default)]
pub struct Event {
    pub session: String,
    pub cwd: PathBuf,
    pub file: Option<PathBuf>,
    pub command: Option<String>,
    pub stop_hook_active: bool,
}

impl Event {
    pub fn parse(json: &str) -> Self {
        let value: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let input = &value["tool_input"];
        Self {
            session: text(&value["session_id"]).unwrap_or_else(|| "unknown".into()),
            cwd: text(&value["cwd"]).map(PathBuf::from).unwrap_or_default(),
            file: text(&input["file_path"])
                .or_else(|| text(&input["notebook_path"]))
                .map(PathBuf::from),
            command: text(&input["command"]),
            stop_hook_active: value["stop_hook_active"].as_bool() == Some(true),
        }
    }
}

pub fn run(root: &Path, event: Option<&str>) -> u8 {
    if std::env::var("KIMBO_HOOKS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("off")) {
        return 0;
    }
    let mut json = String::new();
    if std::io::stdin().read_to_string(&mut json).is_err() {
        return 0;
    }
    let event_name = event.unwrap_or("").to_owned();
    let root_for_log = root;
    let root = root.to_path_buf();
    let verdict = std::panic::catch_unwind(move || {
        let event = Event::parse(&json);
        match event_name.as_str() {
            "pre-edit" => pre_edit::check(&root, &event),
            "post-edit" => post_edit::check(&root, &event),
            "stop" => stop::check(&root, &event),
            "bash-guard" => bash_guard::check(&root, &event),
            _ => Verdict::Allow,
        }
    });
    match verdict {
        Ok(Verdict::Block(message)) => {
            log(root_for_log, event.unwrap_or("?"), "block");
            eprintln!("{message}");
            2
        }
        Ok(Verdict::Allow) => 0,
        Err(_) => {
            log(root_for_log, event.unwrap_or("?"), "panic");
            0
        }
    }
}

/// One line per block in `.claude/kimbo-hooks.log` (git-ignored); best effort.
fn log(root: &Path, event: &str, outcome: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!("{secs}\t{event}\t{outcome}\n");
    let path = root.join(".claude").join("kimbo-hooks.log");
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    if let Err(err) = written {
        eprintln!("kimbo hooks: could not log: {err}");
    }
}

/// `path` relative to `root`, when it is inside it. A file not written yet
/// resolves through its folder.
pub fn relative(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let full = match path.canonicalize() {
        Ok(full) => full,
        Err(_) => path.parent()?.canonicalize().ok()?.join(path.file_name()?),
    };
    full.strip_prefix(&root).ok().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_edit_event() {
        let event = Event::parse(
            r#"{"session_id":"s1","cwd":"/r","tool_input":{"file_path":"/r/src/a.rs"}}"#,
        );
        assert_eq!(event.session, "s1");
        assert_eq!(event.file, Some(PathBuf::from("/r/src/a.rs")));
        assert!(!event.stop_hook_active);
    }

    #[test]
    fn parses_a_bash_and_a_stop_event() {
        let bash = Event::parse(r#"{"tool_input":{"command":"git push"}}"#);
        assert_eq!(bash.command.as_deref(), Some("git push"));
        assert_eq!(bash.session, "unknown");
        let stop = Event::parse(r#"{"stop_hook_active":true}"#);
        assert!(stop.stop_hook_active);
    }

    #[test]
    fn bad_json_is_an_empty_event() {
        let event = Event::parse("not json");
        assert!(event.file.is_none() && event.command.is_none());
    }
}
