//! What an edit changed in one file, against `HEAD`.

use std::path::Path;

use crate::packages::git;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// Added lines with their 1-based line number in the new file.
    pub added: Vec<(usize, String)>,
    pub removed: Vec<String>,
}

/// `rel`'s change against `HEAD`. A file git does not track yet is all added.
pub fn against_head(root: &Path, rel: &Path) -> Change {
    let Some(rel_str) = rel.to_str() else {
        return Change::default();
    };
    let tracked = git(root, &["ls-files", "--error-unmatch", "--", rel_str]).is_some();
    if !tracked {
        let text = std::fs::read_to_string(root.join(rel)).unwrap_or_default();
        return Change {
            added: text
                .lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l.to_owned()))
                .collect(),
            removed: Vec::new(),
        };
    }
    git(root, &["diff", "HEAD", "-U0", "--", rel_str])
        .map(|d| parse(&d))
        .unwrap_or_default()
}

/// The `git diff -U0` text of one file.
pub fn parse(diff: &str) -> Change {
    let mut change = Change::default();
    let mut next_new = 0usize;
    for line in diff.lines() {
        if let Some(hunk) = line.strip_prefix("@@ ") {
            next_new = hunk
                .split_whitespace()
                .find_map(|part| part.strip_prefix('+'))
                .and_then(|range| range.split(',').next())
                .and_then(|start| start.parse().ok())
                .unwrap_or(0);
        } else if line.starts_with("+++") || line.starts_with("---") {
            continue;
        } else if let Some(text) = line.strip_prefix('+') {
            change.added.push((next_new, text.to_owned()));
            next_new += 1;
        } else if let Some(text) = line.strip_prefix('-') {
            change.removed.push(text.to_owned());
        }
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_added_lines_from_the_hunk_header() {
        let diff = "\
diff --git a/x.rs b/x.rs
--- a/x.rs
+++ b/x.rs
@@ -3,0 +4,2 @@ fn a() {
+    let b = 1;
+    let c = 2;
@@ -10 +12 @@
-    old();
+    new();
";
        let change = parse(diff);
        assert_eq!(
            change.added,
            vec![
                (4, "    let b = 1;".to_owned()),
                (5, "    let c = 2;".to_owned()),
                (12, "    new();".to_owned()),
            ]
        );
        assert_eq!(change.removed, vec!["    old();".to_owned()]);
    }
}
