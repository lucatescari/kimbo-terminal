//! Files dropped on a pane (today's `drag-drop.ts`): each path is POSIX
//! single-quoted, the paths are joined with one space, and the text is
//! pasted into the pane under the pointer through the engine's paste
//! encoding (bracketed when the program asked).
//!
//! A control character in a name would act on the line editor if it
//! reached the tty (^A moves the cursor out of the quotes, ^Y yanks, and a
//! later newline then runs what was typed). The engine's paste turns the
//! worst of them (ESC, ^C, ^U, ^W, ...) into spaces, and this module goes
//! further: every control character except the newline, and every byte
//! that is not UTF-8, is written as an ANSI-C quoted octal escape
//! (`$'\001'`) between the single-quoted runs. No control byte other than
//! the newline is ever sent (as CR, the line ending every paste sends); a
//! newline inside single quotes only continues the quoted word.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// `path` as one shell word: single-quoted runs, with each `'` written as
/// `\'` and each `\` as `\\` outside the quotes (fish lets a backslash
/// escape a quote inside single quotes; POSIX shells do not, and every
/// shell reads both escapes the same way unquoted). Control characters
/// other than `\n` (C0, DEL, C1) and bytes that are not UTF-8 are written
/// as `$'\ooo'` escapes outside the quotes.
pub fn quote_path(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    let mut out = String::with_capacity(bytes.len() + 2);
    // Whether a single-quoted run is open.
    let mut open = false;
    let quoted = |out: &mut String, open: &mut bool, c: char| {
        if c == '\'' || c == '\\' {
            if *open {
                out.push('\'');
                *open = false;
            }
            out.push('\\');
            out.push(c);
            return;
        }
        if !*open {
            out.push('\'');
            *open = true;
        }
        out.push(c);
    };
    let escaped = |out: &mut String, open: &mut bool, raw: &[u8]| {
        if *open {
            out.push('\'');
            *open = false;
        }
        out.push_str("$'");
        for b in raw {
            out.push_str(&format!("\\{b:03o}"));
        }
        out.push('\'');
    };
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() && c != '\n' {
                let mut buf = [0u8; 4];
                escaped(&mut out, &mut open, c.encode_utf8(&mut buf).as_bytes());
            } else {
                quoted(&mut out, &mut open, c);
            }
        }
        if !chunk.invalid().is_empty() {
            escaped(&mut out, &mut open, chunk.invalid());
        }
    }
    if open || out.is_empty() {
        if !open {
            out.push('\'');
        }
        out.push('\'');
    }
    out
}

/// Each path quoted ([`quote_path`]), joined with one space; no trailing
/// space or newline.
pub fn join_paths_for_paste(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| quote_path(p))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The hint shown on the pane under a file drag of `n` paths.
pub fn drop_hint(n: usize) -> String {
    if n == 1 {
        "Drop to paste 1 path".into()
    } else {
        format!("Drop to paste {n} paths")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn q(s: &str) -> String {
        quote_path(Path::new(s))
    }

    #[test]
    fn quote_path_survives_hostile_names() {
        assert_eq!(q("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(q("/tmp/it's"), "'/tmp/it'\\''s'");
        assert_eq!(q("/tmp/$(rm -rf ~)"), "'/tmp/$(rm -rf ~)'");
        assert_eq!(q("/tmp/`x`"), "'/tmp/`x`'");
        assert_eq!(q("/tmp/a\nb"), "'/tmp/a\nb'");
        assert_eq!(q("/tmp/Grüße"), "'/tmp/Grüße'");
    }

    /// fish lets `\` escape a quote inside single quotes, so a backslash
    /// is written outside the quotes, where every shell reads `\\` as one.
    #[test]
    fn backslash_is_written_outside_the_quotes() {
        assert_eq!(q(r"/a\"), r"'/a'\\");
        assert_eq!(q(r"\x"), r"\\'x'");
        assert_eq!(
            q(r"/tmp/a\' ; touch ~/p ; '"),
            r"'/tmp/a'\\\'' ; touch ~/p ; '\'"
        );
    }

    /// Control characters other than the newline never reach the tty as
    /// such: ^A, ESC, a tab, DEL and a C1 control become octal escapes.
    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(q("/tmp/a\u{1}b"), "'/tmp/a'$'\\001''b'");
        assert_eq!(q("/x\u{1b}[201~"), "'/x'$'\\033''[201~'");
        assert_eq!(q("\t"), "$'\\011'");
        assert_eq!(q("/a\u{7f}"), "'/a'$'\\177'");
        assert_eq!(q("/a\u{9b}"), "'/a'$'\\302\\233'");
        let raw = Path::new(OsStr::from_bytes(b"/a\xffb"));
        assert_eq!(quote_path(raw), "'/a'$'\\377''b'");
        for s in ["/tmp/a\u{1}b\u{19}c\r", "\u{3}\u{15}x"] {
            let out = q(s);
            assert!(!out.chars().any(|c| c.is_control()), "{s:?} gave {out:?}");
        }
        assert_eq!(q(""), "''");
    }

    #[test]
    fn join_and_hint() {
        let paths = [PathBuf::from("/a"), PathBuf::from("/b c")];
        assert_eq!(join_paths_for_paste(&paths), "'/a' '/b c'");
        assert_eq!(drop_hint(1), "Drop to paste 1 path");
        assert_eq!(drop_hint(3), "Drop to paste 3 paths");
    }
}
