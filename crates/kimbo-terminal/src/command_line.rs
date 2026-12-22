//! The command line a pane's shell runs first.

/// `argv` as one line for `<shell> -c`. It hands back to an interactive login
/// `shell` afterwards, so the pane outlives the command.
pub(crate) fn command_line(argv: &[String], shell: &str) -> String {
    let quoted: Vec<String> = argv.iter().map(|a| shell_quote(a)).collect();
    format!("{}; exec {} -l", quoted.join(" "), shell_quote(shell))
}

/// Single-quote a string for safe inclusion in a `sh -c` command line.
///
/// Needed because a pane can be opened running a command Kimbo assembled from
/// data it read off disk — a Claude session id, a path — and that string ends
/// up inside a shell command. Wrapping in single quotes disables every form of
/// shell interpretation; the only character that needs care is the single
/// quote itself, which is closed, escaped and reopened.
fn shell_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    // A pane can be opened running a command Kimbo built from data it read off
    // disk. That string reaches a shell, so quoting is the boundary that keeps
    // a filename or a session id from becoming a command.
    #[test]
    fn wraps_plain_values_in_single_quotes() {
        assert_eq!(shell_quote("claude"), "'claude'");
        assert_eq!(
            shell_quote("6523937f-34ba-4eec-b5f8-615d4958802f"),
            "'6523937f-34ba-4eec-b5f8-615d4958802f'"
        );
    }

    #[test]
    fn neutralises_shell_metacharacters() {
        for raw in [
            "a; rm -rf /",
            "$(whoami)",
            "`id`",
            "a && b",
            "a | b",
            "a > /tmp/x",
            "~/secrets",
            "*",
        ] {
            let q = shell_quote(raw);
            assert!(q.starts_with('\'') && q.ends_with('\''), "{q} not quoted");
            // Everything between the outer quotes is literal: the only way out
            // of a single-quoted string is a quote character, and the inner
            // content must contain none that are unescaped.
            let inner = &q[1..q.len() - 1];
            assert!(
                !inner.contains('\'') || inner.contains(r"'\''"),
                "{q} escapes badly"
            );
        }
    }

    #[test]
    fn escapes_embedded_single_quotes() {
        // The one character that can terminate the quoting. Closed, escaped,
        // reopened — the classic '\'' dance.
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        // A crafted value trying to break out and append a command stays inert.
        let hostile = "x'; rm -rf ~; echo '";
        let q = shell_quote(hostile);
        assert!(
            !q.contains("; rm -rf ~; echo ") || q.contains(r"'\''"),
            "{q}"
        );
    }
}
