//! Test selection for the `harness = false` targets (pixels, vibrancy,
//! lifecycle). They cannot use libtest, so this reads libtest's command line
//! the way libtest does for the parts that matter here.
//!
//! - Bare arguments are name filters (substring, or whole name with
//!   `--exact`). A test runs when any filter matches.
//! - `--skip NAME` (or `--skip=NAME`) drops tests containing `NAME`.
//! - Flags that take a value (`--test-threads 1`, `--format pretty`, and so
//!   on) consume that value, so it is never read as a filter.
//! - `--ignored` runs only ignored tests. These targets have none, so it
//!   selects nothing.
//!
//! When filters were given and nothing matched, [`Selection::select`] says
//! so on stdout. The exit code stays 0, like libtest's "0 filtered out":
//! `cargo test NAME` passes `NAME` to every test target, so failing here
//! would break every filtered `cargo test` run that targets another file.

#![allow(
    dead_code,
    reason = "shared by many test binaries, each uses part of it"
)]

/// libtest flags whose value is the next argument (unless written
/// `--flag=value`).
const VALUE_FLAGS: &[&str] = &[
    "--skip",
    "--test-threads",
    "--format",
    "--logfile",
    "--color",
    "--shuffle-seed",
    "-Z",
];

#[derive(Debug, Default, PartialEq)]
pub struct Selection {
    pub filters: Vec<String>,
    pub skips: Vec<String>,
    pub exact: bool,
    pub ignored_only: bool,
}

impl Selection {
    pub fn from_args() -> Self {
        Self::parse(std::env::args().skip(1))
    }

    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut selection = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if !arg.starts_with('-') {
                selection.filters.push(arg);
                continue;
            }
            let (flag, inline) = match arg.split_once('=') {
                Some((flag, value)) => (flag.to_string(), Some(value.to_string())),
                None => (arg.clone(), None),
            };
            match flag.as_str() {
                "--exact" => selection.exact = true,
                "--ignored" => selection.ignored_only = true,
                f if VALUE_FLAGS.contains(&f) => {
                    let value = inline.or_else(|| args.next());
                    if f == "--skip" {
                        selection.skips.extend(value);
                    }
                }
                _ => {}
            }
        }
        selection
    }

    pub fn selects(&self, name: &str) -> bool {
        if self.ignored_only {
            return false;
        }
        let hit = |f: &String| {
            if self.exact {
                name == f
            } else {
                name.contains(f.as_str())
            }
        };
        let filtered_in = self.filters.is_empty() || self.filters.iter().any(hit);
        let skipped = self.skips.iter().any(|s| {
            if self.exact {
                name == s
            } else {
                name.contains(s.as_str())
            }
        });
        filtered_in && !skipped
    }

    /// The selected names, in order. Prints libtest's "running N tests"
    /// line, and a note when filters were given but matched nothing.
    pub fn select<'a>(&self, names: &[&'a str]) -> Vec<&'a str> {
        let selected: Vec<&'a str> = names.iter().copied().filter(|n| self.selects(n)).collect();
        println!("\nrunning {} tests", selected.len());
        if selected.is_empty() && !self.filters.is_empty() {
            println!(
                "0 tests matched the filter {:?} (of {}: {})",
                self.filters,
                names.len(),
                names.join(", ")
            );
        }
        selected
    }
}
