//! PostToolUse on Edit|Write|MultiEdit: formats an edited Rust file with
//! rustfmt, then checks the lines the edit added for what clippy reports
//! only at the end of the turn, or not at all: a suppression without a
//! reason, `unsafe` without a `SAFETY` comment, a comment the rules in
//! AGENTS.md ban, an em dash in user-facing text. Exit 2 hands the findings to Claude while the edit is fresh.

use std::path::Path;

use super::diff::{self, Change};
use super::{relative, Event, Verdict};
use crate::cmd;

pub fn check(root: &Path, event: &Event) -> Verdict {
    let Some(file) = &event.file else {
        return Verdict::Allow;
    };
    let Some(rel) = relative(root, file) else {
        return Verdict::Allow;
    };
    let path = root.join(&rel);
    if !path.is_file() {
        return Verdict::Allow;
    }
    let is_rust = rel.extension().is_some_and(|e| e == "rs");
    let mut findings = Vec::new();
    if is_rust {
        if let Some(error) = rustfmt(root, &rel) {
            findings.push(format!("rustfmt could not format it:\n{error}"));
        }
    }
    let change = diff::against_head(root, &rel);
    if is_rust {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        findings.extend(rust_findings(&change, &lines));
    } else if rel == Path::new("CHANGELOG.md") {
        findings.extend(dash_findings(&change, |_| true));
    }
    if findings.is_empty() {
        return Verdict::Allow;
    }
    Verdict::Block(format!(
        "kimbo hooks: {} needs a fix:\n{}",
        rel.display(),
        findings
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

fn rustfmt(root: &Path, rel: &Path) -> Option<String> {
    let argv = vec![
        "rustfmt".to_owned(),
        "--edition".to_owned(),
        "2021".to_owned(),
        rel.display().to_string(),
    ];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    match cmd::run(&argv, root, &[], Some(deadline)) {
        Ok(out) if !out.success && !out.timed_out => Some(cmd::tail(&out.output, 15)),
        _ => None,
    }
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//") || t.starts_with("/*") || t.starts_with('*')
}

/// Whether `line` opens unsafe code: a block, fn, impl, trait or extern.
fn opens_unsafe(line: &str) -> bool {
    if is_comment(line) {
        return false;
    }
    let mut rest = line;
    while let Some(at) = rest.find("unsafe") {
        let before = rest[..at].chars().next_back();
        let after = rest[at + "unsafe".len()..].trim_start();
        let word_start = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let opens = ["{", "fn ", "impl", "trait ", "extern"]
            .iter()
            .any(|p| after.starts_with(p));
        if word_start && opens {
            return true;
        }
        rest = &rest[at + "unsafe".len()..];
    }
    false
}

/// Whether a safety note (a comment starting with SAFETY and a colon, or a
/// `# Safety` doc section) sits on the line or in the few lines above it.
fn has_safety_note(lines: &[&str], number: usize) -> bool {
    let at = number.saturating_sub(1);
    let from = at.saturating_sub(4);
    lines
        .get(from..=at.min(lines.len().saturating_sub(1)))
        .unwrap_or(&[])
        .iter()
        .any(|l| l.contains("SAFETY:") || l.contains("# Safety"))
}

fn rust_findings(change: &Change, lines: &[&str]) -> Vec<String> {
    let mut findings = Vec::new();
    for (number, line) in &change.added {
        let suppression = line.contains("#[allow(")
            || line.contains("#![allow(")
            || line.contains("#[expect(")
            || line.contains("#![expect(");
        if suppression && !is_comment(line) && !line.contains("reason") {
            findings.push(format!(
                "line {number}: a suppression needs its reason: #[expect(lint, reason = \"...\")]. \
                 Better, fix what the lint names."
            ));
        }
        if let Some(rule) = crate::comments::finding(line) {
            findings.push(format!("line {number}: {rule}."));
        }
        if opens_unsafe(line) && !has_safety_note(lines, *number) {
            findings.push(format!(
                "line {number}: unsafe code needs a `// SAFETY:` comment above it saying why it is sound."
            ));
        }
    }
    findings.extend(dash_findings(change, |line| {
        !is_comment(line) && line.contains('"')
    }));
    findings
}

/// Em dashes on added lines `wanted` picks: user-facing text uses plain
/// sentences (AGENTS.md).
fn dash_findings(change: &Change, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    change
        .added
        .iter()
        .filter(|(_, line)| line.contains('\u{2014}') && wanted(line))
        .map(|(number, _)| {
            format!("line {number}: user-facing text uses plain sentences, no em dashes.")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(lines: &[&str]) -> Change {
        Change {
            added: lines
                .iter()
                .enumerate()
                .map(|(i, l)| (i + 1, (*l).to_owned()))
                .collect(),
            removed: Vec::new(),
        }
    }

    fn findings(lines: &[&str]) -> Vec<String> {
        rust_findings(&change(lines), lines)
    }

    #[test]
    fn a_banned_comment_on_an_added_line_is_flagged() {
        let found = findings(&["    // TODO: later", "    let x = 1; // why"]);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("line 1: a TODO-style marker"));
        assert!(found[1].starts_with("line 2: a comment after code"));
        assert!(findings(&["    // The reader drains first."]).is_empty());
    }

    #[test]
    fn flags_a_suppression_without_a_reason() {
        assert_eq!(findings(&["#[allow(dead_code)]", "fn a() {}"]).len(), 1);
        assert_eq!(findings(&["    #![expect(clippy::all)]"]).len(), 1);
        assert!(findings(&["#[expect(dead_code, reason = \"held\")]"]).is_empty());
        assert!(findings(&["// #[allow(dead_code)] was here"]).is_empty());
    }

    #[test]
    fn flags_unsafe_without_a_safety_comment() {
        assert_eq!(
            findings(&["    let n = unsafe { libc::getpid() };"]).len(),
            1
        );
        assert_eq!(findings(&["unsafe impl Send for X {}"]).len(), 1);
        assert!(findings(&[
            "    // SAFETY: getpid has no preconditions.",
            "    let n = unsafe { libc::getpid() };"
        ])
        .is_empty());
        assert!(findings(&["#![forbid(unsafe_code)]", "// unsafe { } in a comment"]).is_empty());
        assert!(findings(&["let not_unsafe = 1;", "fn is_unsafe() {}"]).is_empty());
    }

    #[test]
    fn flags_em_dashes_in_strings_only() {
        assert_eq!(findings(&["let s = \"Saved \u{2014} done\";"]).len(), 1);
        assert!(findings(&["// a comment \u{2014} fine"]).is_empty());
        let log = change(&["- Fixed a crash \u{2014} on quit"]);
        assert_eq!(dash_findings(&log, |_| true).len(), 1);
    }
}
