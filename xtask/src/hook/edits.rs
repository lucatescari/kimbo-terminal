//! The files Claude edited in a session, recorded by the pre-edit hook for
//! the stop hook. Kept under `target/`, so `cargo clean` forgets them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn file(root: &Path, session: &str) -> PathBuf {
    let safe: String = session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    root.join("target")
        .join("xtask")
        .join("hook-state")
        .join(format!("{safe}.edits"))
}

pub fn record(root: &Path, session: &str, rel: &Path) {
    let path = file(root, session);
    let line = format!("{}\n", rel.display());
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        })
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    if let Err(err) = written {
        eprintln!("kimbo hooks: could not record the edit: {err}");
    }
}

/// The recorded files, each once, relative to the root.
pub fn list(root: &Path, session: &str) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(file(root, session)).unwrap_or_default();
    let set: BTreeSet<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    set.into_iter().map(PathBuf::from).collect()
}

pub fn clear(root: &Path, session: &str) {
    let path = file(root, session);
    if path.exists() {
        if let Err(err) = std::fs::remove_file(&path) {
            eprintln!("kimbo hooks: could not clear {}: {err}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_each_file_once_and_clears() {
        let root = std::env::temp_dir().join(format!("kimbo-edits-{}", std::process::id()));
        record(&root, "s/1", Path::new("src/a.rs"));
        record(&root, "s/1", Path::new("src/b.rs"));
        record(&root, "s/1", Path::new("src/a.rs"));
        record(&root, "other", Path::new("src/c.rs"));
        assert_eq!(
            list(&root, "s/1"),
            vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
        );
        clear(&root, "s/1");
        assert!(list(&root, "s/1").is_empty());
        assert_eq!(list(&root, "other"), vec![PathBuf::from("src/c.rs")]);
        std::fs::remove_dir_all(&root).expect("temp root removed");
    }
}
