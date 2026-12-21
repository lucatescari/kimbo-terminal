//! PreToolUse on Edit|Write|MultiEdit|NotebookEdit: blocks edits to what
//! decides what the checks enforce (lint and deny configs, the hook
//! settings, the git hooks): those are the person's. Records every other
//! edited file for the stop hook.

use std::path::Path;

use super::{edits, relative, Event, Verdict};

/// What `rel` is, when it is protected.
fn protected(rel: &Path) -> Option<&'static str> {
    let name = rel.file_name()?.to_str()?;
    if matches!(
        name,
        "clippy.toml" | ".clippy.toml" | "deny.toml" | "rustfmt.toml" | ".rustfmt.toml"
    ) {
        return Some("a lint or deny config");
    }
    if rel == Path::new(".claude/settings.json") {
        return Some("the Claude Code hook settings");
    }
    if rel.starts_with(".githooks") {
        return Some("a git hook");
    }
    None
}

pub fn check(root: &Path, event: &Event) -> Verdict {
    let Some(file) = &event.file else {
        return Verdict::Allow;
    };
    let Some(rel) = relative(root, file) else {
        return Verdict::Allow;
    };
    if let Some(kind) = protected(&rel) {
        return Verdict::Block(format!(
            "kimbo hooks: {} is {kind}, which the person owns. Don't change it to get past a check: \
             fix the code, or tell the person what you would change and why.",
            rel.display()
        ));
    }
    edits::record(root, &event.session, &rel);
    Verdict::Allow
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_the_check_configs() {
        for file in [
            "clippy.toml",
            "deny.toml",
            "crates/kimbo-vt/rustfmt.toml",
            ".claude/settings.json",
            ".githooks/pre-commit",
        ] {
            assert!(protected(Path::new(file)).is_some(), "{file}");
        }
    }

    #[test]
    fn leaves_code_and_local_settings_editable() {
        for file in [
            "src/main.rs",
            "Cargo.toml",
            ".claude/settings.local.json",
            "xtask/src/hook/stop.rs",
        ] {
            assert!(protected(Path::new(file)).is_none(), "{file}");
        }
    }

    #[test]
    fn blocks_an_edit_and_records_none() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let event = Event {
            session: format!("pre-edit-test-{}", std::process::id()),
            file: Some(root.join("deny.toml")),
            ..Event::default()
        };
        assert!(matches!(check(&root, &event), Verdict::Block(m) if m.contains("deny.toml")));
        assert!(edits::list(&root, &event.session).is_empty());
    }

    #[test]
    fn records_an_allowed_edit() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let event = Event {
            session: format!("pre-edit-record-{}", std::process::id()),
            file: Some(root.join("src/lib.rs")),
            ..Event::default()
        };
        assert_eq!(check(&root, &event), Verdict::Allow);
        assert_eq!(
            edits::list(&root, &event.session),
            vec![Path::new("src/lib.rs")]
        );
        edits::clear(&root, &event.session);
    }
}
