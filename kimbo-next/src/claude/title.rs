//! The activity glyph a TUI puts at the front of the terminal title.
//! Today's `title-activity.ts`: Codex's spinner means working; Claude
//! Code's glyphs are stripped and say nothing (the monitor owns Claude's
//! dot); every other title is left as it arrived.

/// The ten-frame braille spinner Codex animates in the title while it
/// works (codex-cli 0.153.4).
pub const CODEX_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// Claude Code's title prefix: two frames while working, one at rest.
pub const CLAUDE_GLYPHS: [char; 3] = ['◐', '◑', '✳'];

/// A title with its recognised glyph taken off, and whether that glyph
/// means the program is working.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleActivity {
    pub title: String,
    pub busy: bool,
}

/// Splits `t` into the label and what its leading glyph says. Matches
/// only at the start and only with a space after the glyph.
pub fn classify_title(t: &str) -> TitleActivity {
    let mut chars = t.chars();
    if let (Some(first), Some(' ')) = (chars.next(), chars.next()) {
        let rest = chars.as_str().to_string();
        if CODEX_SPINNER.contains(&first) {
            return TitleActivity {
                title: rest,
                busy: true,
            };
        }
        if CLAUDE_GLYPHS.contains(&first) {
            return TitleActivity {
                title: rest,
                busy: false,
            };
        }
    }
    TitleActivity {
        title: t.to_string(),
        busy: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ta(title: &str, busy: bool) -> TitleActivity {
        TitleActivity {
            title: title.into(),
            busy,
        }
    }

    #[test]
    fn codex_spinner_is_busy() {
        assert_eq!(classify_title("⠋ codex"), ta("codex", true));
        assert_eq!(CODEX_SPINNER.len(), 10);
        for frame in CODEX_SPINNER {
            assert_eq!(classify_title(&format!("{frame} codex")), ta("codex", true));
        }
    }

    #[test]
    fn claude_glyphs_are_stripped_not_busy() {
        for t in ["◐ my-project", "◑ my-project", "✳ my-project"] {
            assert_eq!(classify_title(t), ta("my-project", false));
        }
        assert_eq!(CLAUDE_GLYPHS, ['◐', '◑', '✳']);
    }

    #[test]
    fn everything_else_is_left_alone() {
        assert_eq!(classify_title("my-project"), ta("my-project", false));
        assert_eq!(classify_title("⠋codex"), ta("⠋codex", false));
        assert_eq!(
            classify_title("build ⠋ running"),
            ta("build ⠋ running", false)
        );
        assert_eq!(classify_title("| building"), ta("| building", false));
        assert_eq!(classify_title("◴ waiting"), ta("◴ waiting", false));
        assert_eq!(classify_title(""), ta("", false));
        assert_eq!(classify_title("⠋ "), ta("", true));
    }
}
