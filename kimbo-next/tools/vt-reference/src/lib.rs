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
            ..Config::default()
        },
    );
    t.feed(bytes);
    t.dump()
}

/// What kimbo-vt writes to the pty after feeding `bytes` to a fresh terminal.
pub fn kimbo_pty_output(cols: u16, rows: u16, bytes: &[u8]) -> Vec<u8> {
    let mut t = Terminal::new(cols, rows, Config::default());
    t.feed(bytes);
    t.take_pty_output()
}

/// Both engines at one size with the same embedder facts, for the reply and
/// report cases: what Ghostty asks its embedder for (cell size, colour
/// scheme, version string, device attributes, answerback, title report) is
/// set on both from the same [`Config`]. Unless told otherwise Ghostty
/// answers XTVERSION with kimbo-vt's string, so only that one recorded
/// difference does not show up in every case.
pub struct Pair {
    pub kimbo: Terminal,
    pub ghostty: GhosttyTerminal,
}

impl Pair {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self::with_config(cols, rows, Config::default())
    }

    pub fn with_config(cols: u16, rows: u16, config: Config) -> Self {
        let mut ghostty = GhosttyTerminal::new(cols, rows, config.scrollback_lines);
        let name = match config.xtversion.as_deref() {
            Some(v) if !v.is_empty() => v.to_string(),
            _ => format!("kimbo-vt {}", kimbo_vt::VERSION),
        };
        ghostty.set_xtversion(Some(&name));
        ghostty.set_device_attributes(
            (config.device_attributes != kimbo_vt::DeviceAttributes::default())
                .then_some(&config.device_attributes),
        );
        ghostty.set_enquiry(
            (!config.answerback.is_empty())
                .then(|| String::from_utf8(config.answerback.clone()).expect("ASCII answerback"))
                .as_deref(),
        );
        ghostty.set_title_report(config.title_report);
        Pair {
            kimbo: Terminal::new(cols, rows, config),
            ghostty,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.kimbo.feed(bytes);
        self.ghostty.feed(bytes);
    }

    /// Resize both with a cell size in pixels.
    pub fn resize_with_cell_size(&mut self, cols: u16, rows: u16, cw: u32, ch: u32) {
        self.kimbo.resize_with_cell_size(cols, rows, cw, ch);
        self.ghostty.resize_with_cell_size(cols, rows, cw, ch);
    }

    /// Give both the same cell size, as an embedder does at startup.
    pub fn set_cell_size(&mut self, cw: u16, ch: u16) {
        self.kimbo.set_cell_pixel_size(cw, ch);
        // Ghostty learns the grid's pixel size only through a resize.
        let (cols, rows) = (self.kimbo.dump().cols, self.kimbo.dump().rows);
        self.ghostty
            .resize_with_cell_size(cols, rows, u32::from(cw), u32::from(ch));
    }

    pub fn set_color_scheme(&mut self, scheme: kimbo_vt::ColorScheme) {
        self.kimbo.set_color_scheme(scheme);
        self.ghostty.set_color_scheme(Some(scheme));
    }

    /// Panic unless both engines agree on everything the cases look at: the
    /// bytes written to the pty (returned), the render holds, the pixel
    /// size and the grid.
    pub fn assert_same(&mut self, what: &str) -> Vec<u8> {
        let (k, g) = (self.kimbo.take_pty_output(), self.ghostty.take_pty_output());
        assert_eq!(escape(&k), escape(&g), "{what}: pty bytes (kimbo, ghostty)");
        let holds: Vec<bool> = self
            .kimbo
            .drain_events()
            .filter_map(|e| match e {
                kimbo_vt::Event::RenderHold(h) => Some(h),
                _ => None,
            })
            .collect();
        assert_eq!(holds, self.ghostty.take_holds(), "{what}: render holds");
        assert_eq!(
            self.kimbo.pixel_size(),
            self.ghostty.pixel_size(),
            "{what}: pixel size"
        );
        let diffs = self.kimbo.dump().diff(&self.ghostty.dump());
        assert!(
            diffs.is_empty(),
            "{what}: grid differs:\n{}",
            diffs.join("\n")
        );
        k
    }
}

/// What Ghostty writes to the pty after the same bytes.
pub fn ghostty_pty_output(cols: u16, rows: u16, bytes: &[u8]) -> Vec<u8> {
    let scrollback = Config::default().scrollback_lines;
    let mut t = GhosttyTerminal::new(cols, rows, scrollback);
    t.feed(bytes);
    t.take_pty_output()
}

/// Every difference between two dumps, or `Ok(())` when they match. Both
/// scrollbacks are compared in full, so a history length difference is
/// reported. [`compare_dumps_at_limit`] is the form that allows for
/// Ghostty's page-granular eviction.
pub fn compare_dumps(kimbo: &GridDump, ghostty: &GridDump) -> Result<(), Vec<String>> {
    let diffs = kimbo.diff(ghostty);
    if diffs.is_empty() {
        Ok(())
    } else {
        Err(diffs)
    }
}

/// [`compare_dumps`] for two terminals configured with `limit` lines of
/// scrollback, allowing for the one way the engines may keep different
/// history (ruling R4).
///
/// kimbo-vt keeps exactly `limit` lines once past it. Ghostty evicts whole
/// pages: in vt-1.0.2 it removes pages from the top while its history is
/// over the limit, so once past it Ghostty keeps between one page less than
/// the limit and the limit (a page holds hundreds to thousands of rows,
/// depending on the width). And a page that also holds active rows is never
/// removed, so with a small limit, or after a reflow to a narrow width
/// packs many rows into the page the active area is in, Ghostty keeps more
/// than the limit. Only in those cases, kimbo-vt exactly at the limit and
/// Ghostty holding fewer or more rows, the newest rows both kept are
/// compared cell by cell. Any other length difference (lost history,
/// history that should have been cleared) is reported.
pub fn compare_dumps_at_limit(
    kimbo: &GridDump,
    ghostty: &GridDump,
    limit: usize,
) -> Result<(), Vec<String>> {
    let (k, g) = (kimbo.scrollback.len(), ghostty.scrollback.len());
    if k == limit && g < k {
        let trimmed = GridDump {
            scrollback: kimbo.scrollback[k - g..].to_vec(),
            ..kimbo.clone()
        };
        compare_dumps(&trimmed, ghostty)
    } else if k == limit && g > k {
        let trimmed = GridDump {
            scrollback: ghostty.scrollback[g - k..].to_vec(),
            ..ghostty.clone()
        };
        compare_dumps(kimbo, &trimmed)
    } else {
        compare_dumps(kimbo, ghostty)
    }
}

/// Run `bytes` through both engines at `cols` x `rows` with the default
/// scrollback (10_000 lines) and judge the differences against
/// `differences.toml` (see [`differential_case`]). An entry applies when its
/// `input` is `bytes` escaped as in the file (see [`escape`]).
pub fn compare(cols: u16, rows: u16, bytes: &[u8]) -> Result<(), Vec<String>> {
    let input = escape(bytes);
    let entry = differences().into_iter().find(|d| d.input == input);
    compare_with(entry.as_ref(), cols, rows, bytes)
}

/// A named differential case: panics with every difference unless the
/// engines agree or the case's entry in `differences.toml` (by `name`)
/// records exactly the differences found. An approved entry passes
/// silently; a pending one passes but is reported (`PENDING DIFFERENCE`
/// on stderr) and counted for the owner's review. Later tasks add their
/// parity cases with this.
pub fn differential_case(name: &str, cols: u16, rows: u16, bytes: &[u8]) {
    let entry = differences().into_iter().find(|d| d.name == name);
    if let Err(diffs) = compare_with(entry.as_ref(), cols, rows, bytes) {
        panic!(
            "differential case {name:?} ({cols}x{rows}, input {}):\n{}",
            escape(bytes),
            diffs.join("\n")
        );
    }
}

/// One step of a [`differential_steps`] case.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    /// Feed these bytes.
    Feed(&'a [u8]),
    /// Resize to `cols` x `rows`.
    Resize(u16, u16),
}

/// A named differential case that resizes mid-stream: both engines start at
/// `cols` x `rows` with `scrollback` lines of history and run `steps` in
/// order. The dumps are compared after every resize and at the end, so a
/// difference that a later step would hide is still caught. Panics with
/// the differences of the first step that differs. There is no
/// `differences.toml` lookup for these cases yet: a difference here has
/// to be fixed or the case given an entry format first.
pub fn differential_steps(name: &str, cols: u16, rows: u16, scrollback: usize, steps: &[Step<'_>]) {
    if let Err(d) = compare_steps(cols, rows, scrollback, steps) {
        panic!(
            "differential case {name:?} ({cols}x{rows}, scrollback {scrollback}) \
             differs after step {} of {} ({}):\n{}",
            d.step,
            steps.len(),
            describe_steps(&steps[..=d.step]),
            d.diffs.join("\n")
        );
    }
}

/// Where a [`compare_steps`] run first differed.
#[derive(Clone, Debug)]
pub struct StepsDifference {
    /// Index of the step after which the dumps differed.
    pub step: usize,
    /// The difference lines, as [`compare_dumps_at_limit`] gives them.
    pub diffs: Vec<String>,
}

/// The comparison [`differential_steps`] makes, returning the first
/// difference instead of panicking with every step's bytes (a recorded
/// session runs to megabytes).
pub fn compare_steps(
    cols: u16,
    rows: u16,
    scrollback: usize,
    steps: &[Step<'_>],
) -> Result<(), StepsDifference> {
    let mut kimbo = Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines: scrollback,
            ..Config::default()
        },
    );
    let mut ghostty = GhosttyTerminal::new(cols, rows, scrollback);
    for (i, step) in steps.iter().enumerate() {
        match *step {
            Step::Feed(bytes) => {
                kimbo.feed(bytes);
                ghostty.feed(bytes);
            }
            Step::Resize(c, r) => {
                kimbo.resize(c, r);
                ghostty.resize(c, r);
            }
        }
        let last = i + 1 == steps.len();
        if last || matches!(step, Step::Resize(..)) {
            if let Err(diffs) = compare_dumps_at_limit(&kimbo.dump(), &ghostty.dump(), scrollback) {
                return Err(StepsDifference { step: i, diffs });
            }
        }
    }
    Ok(())
}

fn describe_steps(steps: &[Step<'_>]) -> String {
    steps
        .iter()
        .map(|s| match s {
            Step::Feed(b) => format!("feed {}", escape(b)),
            Step::Resize(c, r) => format!("resize {c}x{r}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The reply bytes of both engines after `bytes`, judged against an entry of
/// kind [`Kind::Reply`]. Ghostty answers with its own defaults (its version
/// string is `libghostty`), kimbo-vt with its own.
fn compare_reply_with(
    entry: Option<&Difference>,
    cols: u16,
    rows: u16,
    bytes: &[u8],
) -> Result<(), Vec<String>> {
    let kimbo = kimbo_pty_output(cols, rows, bytes);
    let ghostty = ghostty_pty_output(cols, rows, bytes);
    let result = if kimbo == ghostty {
        Ok(())
    } else {
        // The crate version is not part of the recorded difference.
        let norm = |b: &[u8]| escape(b).replace(kimbo_vt::VERSION, "<version>");
        Err(vec![format!(
            "reply: kimbo=\"{}\" ghostty=\"{}\"",
            norm(&kimbo),
            norm(&ghostty)
        )])
    };
    judge(entry, result)
}

/// A named reply case: both engines answer `bytes` with their own defaults
/// and the bytes must be equal, unless the entry of that `name` in
/// `differences.toml` (kind `reply`) records exactly the difference.
pub fn differential_reply(name: &str, cols: u16, rows: u16, bytes: &[u8]) {
    let entry = differences().into_iter().find(|d| d.name == name);
    if let Err(diffs) = compare_reply_with(entry.as_ref(), cols, rows, bytes) {
        panic!(
            "differential reply case {name:?} ({cols}x{rows}, input {}):\n{}",
            escape(bytes),
            diffs.join("\n")
        );
    }
}

fn compare_with(
    entry: Option<&Difference>,
    cols: u16,
    rows: u16,
    bytes: &[u8],
) -> Result<(), Vec<String>> {
    let scrollback = Config::default().scrollback_lines;
    let kimbo = kimbo_dump(cols, rows, scrollback, bytes);
    let ghostty = ghostty_dump(cols, rows, scrollback, bytes);
    judge(entry, compare_dumps_at_limit(&kimbo, &ghostty, scrollback))
}

/// Apply a `differences.toml` entry to a comparison result. The entry's
/// `diffs` must equal the differences found, line for line: an extra line
/// is a new difference and a missing one means the case changed, so both
/// fail. A matching pending entry passes but is reported.
fn judge(entry: Option<&Difference>, result: Result<(), Vec<String>>) -> Result<(), Vec<String>> {
    let Some(entry) = entry else {
        return result;
    };
    let found = match result {
        Ok(()) => {
            return Err(vec![format!(
                "differences.toml entry {:?} is stale: the engines now agree",
                entry.name
            )])
        }
        Err(found) => found,
    };
    let mut out: Vec<String> = found
        .iter()
        .filter(|l| !entry.diffs.contains(l))
        .map(|l| format!("not in differences.toml entry {:?}: {l}", entry.name))
        .collect();
    out.extend(entry.diffs.iter().filter(|l| !found.contains(l)).map(|l| {
        format!(
            "recorded in entry {:?} but no longer found: {l}",
            entry.name
        )
    }));
    if !out.is_empty() {
        return Err(out);
    }
    if entry.status == Status::Pending {
        report_pending(&entry.name);
    }
    Ok(())
}

/// Print a pending entry where `cargo test` shows it even for a passing
/// test (written straight to stderr, past libtest's output capture), and
/// record it for [`take_reported_pending`].
fn report_pending(name: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "PENDING DIFFERENCE: {name}");
    PENDING.with(|p| p.borrow_mut().push(name.to_string()));
}

/// Pending entries matched on this thread since the last call.
pub fn take_reported_pending() -> Vec<String> {
    PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Re-run every entry of `differences.toml` and return the names of the
/// pending ones, or the problems: an entry whose case no longer differs
/// (stale) or differs in other ways than recorded.
pub fn check_differences() -> Result<Vec<String>, Vec<String>> {
    check_entries(&differences())
}

fn check_entries(entries: &[Difference]) -> Result<Vec<String>, Vec<String>> {
    let mut problems = Vec::new();
    let mut pending = Vec::new();
    for e in entries {
        let bytes = unescape(&e.input);
        let result = match e.kind {
            Kind::Grid => compare_with(Some(e), e.cols, e.rows, &bytes),
            Kind::Reply => compare_reply_with(Some(e), e.cols, e.rows, &bytes),
        };
        match result {
            Ok(()) if e.status == Status::Pending => pending.push(e.name.clone()),
            Ok(()) => {}
            Err(p) => problems.extend(p),
        }
    }
    take_reported_pending();
    if problems.is_empty() {
        Ok(pending)
    } else {
        Err(problems)
    }
}

/// The inverse of [`escape`]: `\xNN`, `\n`, `\r`, `\t`, `\\`, `\'` and
/// `\"` become bytes, everything else is taken as is.
pub fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'x' if i + 3 < b.len() => {
                    let hex = std::str::from_utf8(&b[i + 2..i + 4]).expect("ascii");
                    out.push(u8::from_str_radix(hex, 16).expect("hex escape"));
                    i += 4;
                    continue;
                }
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                c => out.push(c),
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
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
    /// Terminal size the case runs at.
    pub cols: u16,
    pub rows: u16,
    /// The exact difference lines the case produces (as `GridDump::diff`
    /// writes them). Any other line fails the case.
    pub diffs: Vec<String>,
    /// What the entry compares: the grid (the default) or the bytes written
    /// to the pty.
    #[serde(default)]
    pub kind: Kind,
}

/// What a `differences.toml` entry is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The two engines' grids differ (`GridDump::diff` lines).
    #[default]
    Grid,
    /// The bytes the engines write back to the program differ; `diffs` holds
    /// one `reply: kimbo=".." ghostty=".."` line per differing case.
    Reply,
}

thread_local! {
    static PENDING: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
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
        // The shipped file parses (it holds the recorded differences, if any).
        let all = differences();
        let mut names: Vec<_> = all.iter().map(|d| d.name.as_str()).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "differences.toml entry names are unique");
        let one: DifferencesFile = toml::from_str(
            r#"
            [[difference]]
            name = "n"
            input = "\\x1b[5;5H"
            kimbo = "a"
            ghostty = "b"
            reason = "r"
            status = "pending"
            cols = 10
            rows = 10
            diffs = ["cursor: kimbo=.. ghostty=.."]
            "#,
        )
        .unwrap();
        assert_eq!(one.difference[0].status, Status::Pending);
        assert_eq!(one.difference[0].input, escape(b"\x1b[5;5H"));
    }

    fn entry(status: Status, diffs: &[&str]) -> Difference {
        let mut e: Difference = toml::from_str(
            r#"
            name = "n"
            input = "x"
            kimbo = "a"
            ghostty = "b"
            reason = "r"
            status = "approved"
            cols = 5
            rows = 2
            diffs = []
            "#,
        )
        .unwrap();
        e.status = status;
        e.diffs = diffs.iter().map(|d| d.to_string()).collect();
        e
    }

    fn lines(d: &[&str]) -> Result<(), Vec<String>> {
        Err(d.iter().map(|d| d.to_string()).collect())
    }

    #[test]
    fn an_entry_does_not_hide_other_differences() {
        let known = "row 0 col 0: text kimbo=\"a\" ghostty=\"b\"";
        let other = "row 1 col 0: text kimbo=\"c\" ghostty=\"d\"";
        let e = entry(Status::Approved, &[known]);
        assert_eq!(judge(Some(&e), lines(&[known])), Ok(()));
        let err = judge(Some(&e), lines(&[known, other])).unwrap_err();
        assert!(err.iter().any(|l| l.contains(other)), "{err:?}");
        // A recorded line that no longer appears is a change too.
        assert!(judge(
            Some(&entry(Status::Approved, &[known, other])),
            lines(&[known])
        )
        .is_err());
    }

    #[test]
    fn a_pending_entry_is_reported_not_silent() {
        let known = "row 0 col 0: text kimbo=\"a\" ghostty=\"b\"";
        let e = entry(Status::Pending, &[known]);
        PENDING.with(|p| p.borrow_mut().clear());
        assert_eq!(judge(Some(&e), lines(&[known])), Ok(()));
        assert_eq!(PENDING.with(|p| p.borrow().clone()), ["n"]);
        // Pending does not hide unlisted lines either.
        assert!(judge(Some(&e), lines(&[known, "x"])).is_err());
    }

    #[test]
    fn a_listed_case_must_still_differ() {
        let mut e = entry(Status::Pending, &[]);
        e.input = "same".into();
        let err = compare_with(Some(&e), 5, 2, b"same").unwrap_err();
        assert!(err[0].contains("stale"), "{err:?}");
        // The whole-file check finds it too, pending or approved.
        assert!(check_entries(&[e.clone()]).is_err());
        e.status = Status::Approved;
        assert!(check_entries(&[e]).is_err());
    }

    #[test]
    fn unescape_inverts_escape() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(unescape(&escape(&bytes)), bytes);
        assert_eq!(unescape(&escape(b"\x1b[3J a\\b\"'")), b"\x1b[3J a\\b\"'");
    }
}
