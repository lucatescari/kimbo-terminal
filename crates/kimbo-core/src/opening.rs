//! What opening a file would do. macOS opens a script or an app by running
//! it, and the text a click lands on may name something else than the file
//! behind it, so the file itself is judged.

use std::path::Path;

/// Extensions macOS runs, installs or follows instead of showing.
const RUNS: &[&str] = &[
    "action",
    "afploc",
    "app",
    "appex",
    "bundle",
    "command",
    "configprofile",
    "fileloc",
    "ftploc",
    "inetloc",
    "jar",
    "kext",
    "mobileconfig",
    "mpkg",
    "osax",
    "pkg",
    "plugin",
    "prefpane",
    "pyw",
    "qlgenerator",
    "saver",
    "service",
    "shortcut",
    "smbloc",
    "term",
    "terminal",
    "tool",
    "url",
    "vncloc",
    "webloc",
    "workflow",
    "xpc",
];

/// Scripts an editor opens, with or without an execute bit.
const SOURCE: &[&str] = &[
    "awk", "bash", "cjs", "fish", "js", "ksh", "lua", "mjs", "php", "pl", "ps1", "py", "r", "rb",
    "sh", "swift", "tcl", "ts", "zsh",
];

/// How many leading bytes [`FileFacts::head`] needs.
pub const HEAD_LEN: usize = 4;

/// What is known about a file, links on the way followed.
#[derive(Clone, Copy, Debug)]
pub struct FileFacts<'a> {
    /// Where the file really is.
    pub path: &'a Path,
    pub is_dir: bool,
    /// Someone may execute it.
    pub executable: bool,
    /// Its first [`HEAD_LEN`] bytes, fewer when it is shorter.
    pub head: &'a [u8],
}

/// Whether opening the file would run something rather than show it.
pub fn runs_when_opened(file: &FileFacts<'_>) -> bool {
    let extension = file
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    let known = |list: &[&str]| extension.as_deref().is_some_and(|e| list.contains(&e));
    if known(RUNS) {
        return true;
    }
    if file.is_dir || !file.executable {
        return false;
    }
    let no_extension = extension.as_deref().is_none_or(str::is_empty);
    no_extension || is_binary_program(file.head) || (file.head.starts_with(b"#!") && !known(SOURCE))
}

/// A Mach-O file, thin or universal, in either byte order.
fn is_binary_program(head: &[u8]) -> bool {
    matches!(
        head,
        [0xfe, 0xed, 0xfa, 0xce | 0xcf]
            | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe | 0xbf]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(path: &str, is_dir: bool, executable: bool, head: &[u8]) -> bool {
        runs_when_opened(&FileFacts {
            path: Path::new(path),
            is_dir,
            executable,
            head,
        })
    }

    #[test]
    fn documents_and_folders_are_shown() {
        assert!(!runs("/w/README.md", false, false, b"# Hi"));
        assert!(!runs("/w/LICENSE", false, false, b"MIT "));
        assert!(!runs("/w/src", true, true, b""));
        assert!(!runs("/w/node.js", true, true, b""), "a folder with a dot");
        assert!(!runs("/w/empty", false, false, b""));
    }

    #[test]
    fn apps_scripts_and_link_files_run_whatever_their_mode() {
        for name in [
            "X.app",
            "setup.command",
            "a.tool",
            "b.TERMINAL",
            "c.webloc",
            "d.pkg",
        ] {
            assert!(runs(&format!("/w/{name}"), false, false, b""), "{name}");
        }
        assert!(runs("/w/X.app", true, true, b""));
    }

    #[test]
    fn an_executable_without_an_extension_runs() {
        assert!(runs("/w/install", false, true, b"#!/b"));
        assert!(runs("/w/tool", false, true, &[0xcf, 0xfa, 0xed, 0xfe]));
        assert!(runs("/w/tool", false, true, b""));
    }

    #[test]
    fn an_executable_under_a_false_name_runs() {
        assert!(runs("/w/notes.txt", false, true, &[0xca, 0xfe, 0xba, 0xbe]));
        assert!(runs("/w/setup.v2", false, true, b"#!/b"));
    }

    #[test]
    fn source_code_with_an_execute_bit_is_shown() {
        for name in ["build.sh", "run.py", "cli.JS"] {
            assert!(!runs(&format!("/w/{name}"), false, true, b"#!/u"), "{name}");
        }
    }

    #[test]
    fn a_document_from_a_drive_that_marks_all_files_executable_is_shown() {
        assert!(!runs("/Volumes/USB/report.pdf", false, true, b"%PDF"));
        assert!(!runs(
            "/Volumes/USB/photo.jpg",
            false,
            true,
            &[0xff, 0xd8, 0xff, 0xe0]
        ));
    }
}
