//! Just enough shell parsing for the bash guard: a command line split into
//! simple commands, each a list of words, quotes honoured. It is a speed
//! bump, not a sandbox: a command hidden in a script is not seen.

/// Simple commands of `line`, split at `;`, `&`, `|`, newlines and parens.
pub fn commands(line: &str) -> Vec<Vec<String>> {
    let mut result: Vec<Vec<String>> = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    let end_word = |result: &mut Vec<Vec<String>>, word: &mut Option<String>| {
        if let Some(w) = word.take() {
            if let Some(last) = result.last_mut() {
                last.push(w);
            }
        }
    };
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                if let Some(next) = chars.next() {
                    word.get_or_insert_with(String::new).push(next);
                }
            } else {
                word.get_or_insert_with(String::new).push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            word.get_or_insert_with(String::new);
        } else if c == '\\' {
            if let Some(next) = chars.next() {
                if next != '\n' {
                    word.get_or_insert_with(String::new).push(next);
                }
            }
        } else if c == '\n' || ";&|()".contains(c) {
            end_word(&mut result, &mut word);
            result.push(Vec::new());
        } else if c.is_whitespace() {
            end_word(&mut result, &mut word);
        } else {
            word.get_or_insert_with(String::new).push(c);
        }
    }
    end_word(&mut result, &mut word);
    result.retain(|words| !words.is_empty());
    result
}

const PREFIXES: &[&str] = &["sudo", "command", "env", "time", "nohup", "exec", "nice"];

pub fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The index of the word that runs as the program, after `VAR=value`
/// assignments and prefixes such as `sudo` or `env`.
pub fn program_index(words: &[String]) -> Option<usize> {
    words
        .iter()
        .position(|w| !is_assignment(w) && !PREFIXES.contains(&w.as_str()))
}

/// Whether the program of `words` is `name` (a path to it counts).
pub fn runs(words: &[String], name: &str) -> Option<usize> {
    let at = program_index(words)?;
    let word = &words[at];
    (word == name || word.ends_with(&format!("/{name}"))).then_some(at)
}

/// The value of `VAR=` among the assignments before the program.
pub fn assigned<'a>(words: &'a [String], var: &str) -> Option<&'a str> {
    let end = program_index(words).unwrap_or(words.len());
    words[..end]
        .iter()
        .find_map(|w| w.strip_prefix(var)?.strip_prefix('='))
}

/// The command line a wrapper runs: `bash -c "..."`, `sh -c`, `eval ...`.
pub fn inner(words: &[String]) -> Option<String> {
    let at = program_index(words)?;
    if words[at] == "eval" {
        return Some(words[at + 1..].join(" "));
    }
    if ["sh", "bash", "zsh", "dash"]
        .iter()
        .any(|shell| runs(words, shell).is_some())
    {
        let c = words[at..]
            .iter()
            .position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))?
            + at;
        return words.get(c + 1).cloned();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<Vec<String>> {
        commands(line)
    }

    #[test]
    fn splits_commands_and_keeps_quotes_together() {
        assert_eq!(
            words(r#"cd a && git commit -m "fix: a; b" | cat"#),
            vec![
                vec!["cd", "a"],
                vec!["git", "commit", "-m", "fix: a; b"],
                vec!["cat"],
            ]
        );
        assert_eq!(
            words("echo 'x y'\nls"),
            vec![vec!["echo", "x y"], vec!["ls"]]
        );
    }

    #[test]
    fn finds_the_program_after_assignments_and_prefixes() {
        let cmd = &words("KIMBO_GUI_OK=1 sudo cargo test")[0];
        assert_eq!(program_index(cmd), Some(2));
        assert_eq!(runs(cmd, "cargo"), Some(2));
        assert_eq!(assigned(cmd, "KIMBO_GUI_OK"), Some("1"));
        assert!(runs(&words("echo cargo test")[0], "cargo").is_none());
        assert!(runs(&words("/usr/bin/git push")[0], "git").is_some());
    }

    #[test]
    fn unwraps_shell_wrappers() {
        let cmd = &words(r#"bash -lc "git push origin main""#)[0];
        assert_eq!(inner(cmd).as_deref(), Some("git push origin main"));
        let cmd = &words(r#"bash -c "git push origin main""#)[0];
        assert_eq!(inner(cmd).as_deref(), Some("git push origin main"));
        let cmd = &words("eval git push")[0];
        assert_eq!(inner(cmd).as_deref(), Some("git push"));
    }
}
