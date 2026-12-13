//! Differential reference for kimbo-vt.
//!
//! Feeds the same bytes to kimbo-vt and to Ghostty's engine (libghostty-vt
//! vt-1.0.2, built from source with Zig) and compares the two as
//! [`GridDump`]s, cell by cell. Differences the owner has accepted are listed
//! in `crates/kimbo-vt/tests/differences.toml`.
//!
//! Test and benchmark tooling only: nothing in the app depends on this crate,
//! and it is not a default workspace member, so plain `cargo build` and
//! `cargo test` never need Zig.

mod alacritty;
mod ghostty;

pub use alacritty::{alacritty_feed, AlacrittyTerminal};
pub use ghostty::{ghostty_dump, ghostty_version, GhosttyTerminal};

use kimbo_vt::{Config, GridDump, Terminal};
use serde::Deserialize;

/// kimbo-vt's dump after feeding `bytes` to a fresh terminal.
pub fn kimbo_dump(cols: u16, rows: u16, scrollback: usize, bytes: &[u8]) -> GridDump {
    let mut t = Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines: scrollback,
        },
    );
    t.feed(bytes);
    t.dump()
}

/// Every difference between two dumps, or `Ok(())` when they match.
///
/// Scrollback is compared over the newest rows both engines kept (ruling
/// R4): kimbo-vt keeps exactly the configured number of lines, while Ghostty
/// evicts whole pages. In vt-1.0.2 Ghostty removes pages from the top while
/// its history is over the limit, so once past it Ghostty keeps between one
/// page less than the limit and the limit (a page holds hundreds to
/// thousands of rows, depending on the width). The extra oldest rows on
/// either side are dropped before comparing, so a difference in history
/// length alone is not a difference. Every row both kept is still compared
/// cell by cell.
pub fn compare_dumps(kimbo: &GridDump, ghostty: &GridDump) -> Result<(), Vec<String>> {
    let kept = kimbo.scrollback.len().min(ghostty.scrollback.len());
    let newest = |d: &GridDump| GridDump {
        scrollback: d.scrollback[d.scrollback.len() - kept..].to_vec(),
        ..d.clone()
    };
    let diffs = newest(kimbo).diff(&newest(ghostty));
    if diffs.is_empty() {
        Ok(())
    } else {
        Err(diffs)
    }
}

/// Run `bytes` through both engines at `cols` x `rows` with the default
/// scrollback (10_000 lines) and return the differences that are not listed
/// in `differences.toml`. An entry applies when its `input` is `bytes`
/// escaped as in the file (see [`escape`]).
pub fn compare(cols: u16, rows: u16, bytes: &[u8]) -> Result<(), Vec<String>> {
    let input = escape(bytes);
    let entry = differences().into_iter().find(|d| d.input == input);
    compare_with(entry, cols, rows, bytes)
}

/// A named differential case: panics with every difference unless the case
/// matches Ghostty, or is listed by `name` in `differences.toml` and still
/// differs. Later tasks add their parity cases with this.
pub fn differential_case(name: &str, cols: u16, rows: u16, bytes: &[u8]) {
    let entry = differences().into_iter().find(|d| d.name == name);
    if let Err(diffs) = compare_with(entry, cols, rows, bytes) {
        panic!(
            "differential case {name:?} ({cols}x{rows}, input {}):\n{}",
            escape(bytes),
            diffs.join("\n")
        );
    }
}

fn compare_with(
    entry: Option<Difference>,
    cols: u16,
    rows: u16,
    bytes: &[u8],
) -> Result<(), Vec<String>> {
    let scrollback = Config::default().scrollback_lines;
    let kimbo = kimbo_dump(cols, rows, scrollback, bytes);
    let ghostty = ghostty_dump(cols, rows, scrollback, bytes);
    let result = compare_dumps(&kimbo, &ghostty);
    match (entry, result) {
        (None, result) => result,
        (Some(_), Err(_)) => Ok(()),
        (Some(entry), Ok(())) => Err(vec![format!(
            "differences.toml entry {:?} is stale: the engines now agree",
            entry.name
        )]),
    }
}

/// `bytes` with non-printable and non-ASCII bytes as `\xNN`, the form the
/// `input` field of `differences.toml` uses.
pub fn escape(bytes: &[u8]) -> String {
    bytes.escape_ascii().to_string()
}

/// One entry of `differences.toml`.
#[derive(Clone, Debug, Deserialize)]
pub struct Difference {
    pub name: String,
    pub input: String,
    pub kimbo: String,
    pub ghostty: String,
    pub reason: String,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Approved,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DifferencesFile {
    difference: Vec<Difference>,
}

const DIFFERENCES: &str = include_str!("../../../crates/kimbo-vt/tests/differences.toml");

/// The entries of `differences.toml`. Panics if the file does not parse.
pub fn differences() -> Vec<Difference> {
    toml::from_str::<DifferencesFile>(DIFFERENCES)
        .expect("crates/kimbo-vt/tests/differences.toml parses")
        .difference
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_file_parses() {
        assert!(differences().is_empty());
        let one: DifferencesFile = toml::from_str(
            r#"
            [[difference]]
            name = "n"
            input = "\\x1b[5;5H"
            kimbo = "a"
            ghostty = "b"
            reason = "r"
            status = "pending"
            "#,
        )
        .unwrap();
        assert_eq!(one.difference[0].status, Status::Pending);
        assert_eq!(one.difference[0].input, escape(b"\x1b[5;5H"));
    }

    #[test]
    fn a_listed_case_must_still_differ() {
        let entry = Difference {
            name: "n".into(),
            input: String::new(),
            kimbo: String::new(),
            ghostty: String::new(),
            reason: String::new(),
            status: Status::Pending,
        };
        let err = compare_with(Some(entry), 5, 2, b"same").unwrap_err();
        assert!(err[0].contains("stale"), "{err:?}");
    }
}
