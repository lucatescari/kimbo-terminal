//! Kimbo's scripts as the commands in Claude's settings. Claude runs a
//! command through a shell, so a path a shell would take apart is quoted.
//! Settings written before that hold the bare path.

use serde_json::Value;

/// `path` as a shell command: bare when a shell takes it as one word, so
/// settings that hold it already stay as they are.
pub(super) fn command(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/._-".contains(&b);
    if path.bytes().all(plain) {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Whether `text` runs the script at `path`, quoted or bare.
pub(super) fn runs(text: &str, path: &str) -> bool {
    text == path || text == command(path)
}

/// Whether a hook `entry` in Claude's settings runs the script at `path`.
pub(super) fn entry_runs(entry: &Value, path: &str) -> bool {
    entry
        .get("hooks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|hook| hook.get("command")?.as_str())
        .any(|text| runs(text, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_path_a_shell_would_change_is_quoted() {
        let plain = "/Users/some.one/.claude/kimbo-notify_2.sh";
        assert_eq!(command(plain), plain);
        assert_eq!(command("/Volumes/My Disk/x.sh"), "'/Volumes/My Disk/x.sh'");
        assert_eq!(command("/a's/$HOME;x"), r"'/a'\''s/$HOME;x'");
        assert_eq!(command("/Jürg/x.sh"), "'/Jürg/x.sh'");
    }

    #[test]
    fn both_forms_are_kimbos_and_nothing_else_is() {
        let path = "/a b/x.sh";
        assert!(runs(path, path) && runs("'/a b/x.sh'", path));
        assert!(!runs("/a", path) && !runs("'/a b/x.sh' --more", path));
    }
}
