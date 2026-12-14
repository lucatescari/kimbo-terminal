//! Where recordings may be written.
//!
//! The repository is public. A raw recording holds whatever the session
//! showed, so the tool never writes one into a git work tree, with one
//! exception: `kimbo-next/recordings/local/` in this repository, which is
//! git-ignored. Scrubbed copies follow the same rule; a recording reaches
//! `crates/kimbo-vt/tests/recordings/` only when a person moves it there
//! after the owner approved it.

use std::path::{Component, Path, PathBuf};

/// The root of this repository (the checkout the tool was built from).
pub fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize().unwrap_or(root)
}

/// The git-ignored folder for local recordings in the repository at `root`.
pub fn local_dir(root: &Path) -> PathBuf {
    root.join("kimbo-next").join("recordings").join("local")
}

/// Resolve `out` and check that a recording may be written there: outside
/// every git work tree, or inside the local folder of the repository at
/// `repo_root` (created if missing). Returns the resolved path.
pub fn check_out_path(out: &Path, repo_root: &Path) -> Result<PathBuf, String> {
    let root = repo_root
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", repo_root.display()))?;
    let allowed = local_dir(&root);
    let rule = format!(
        "recordings are only written outside git work trees or to {}",
        allowed.display()
    );
    let refuse = |why: &str| format!("refusing to write {}: {why}; {rule}", out.display());

    let resolved = resolve(out).map_err(|e| refuse(&e))?;
    if resolved.file_name().is_none() || resolved.parent().is_none() {
        return Err(refuse("not a file path"));
    }
    if resolved.is_symlink() {
        return Err(refuse("it is a symbolic link"));
    }
    let parent = resolved.parent().expect("checked above");
    let in_local = parent.starts_with(&allowed);
    if !in_local {
        if parent.starts_with(&root) {
            return Err(refuse("it is inside the repository"));
        }
        if let Some(tree) = parent.ancestors().find(|a| a.join(".git").exists()) {
            return Err(refuse(&format!(
                "it is inside the git work tree {}",
                tree.display()
            )));
        }
    }
    if !parent.is_dir() {
        if !in_local {
            return Err(refuse("its folder does not exist"));
        }
        std::fs::create_dir_all(parent)
            .map_err(|e| refuse(&format!("cannot create {}: {e}", parent.display())))?;
    }
    Ok(resolved)
}

/// `path` made absolute with `.` and `..` removed and every symbolic link
/// in the part that exists resolved. Components that do not exist yet are
/// appended as they are (they cannot be links).
fn resolve(path: &Path) -> Result<PathBuf, String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("no current folder: {e}"))?
            .join(path)
    };
    let mut lexical = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other),
        }
    }
    let mut existing = lexical.as_path();
    let mut rest = Vec::new();
    loop {
        // A dangling link counts as existing so it is resolved (and fails).
        if existing.exists() || existing.is_symlink() {
            break;
        }
        rest.push(existing.file_name().ok_or("no existing folder")?);
        existing = existing.parent().ok_or("no existing folder")?;
    }
    let file_is_link = rest.is_empty() && existing.is_symlink();
    let mut out = if file_is_link {
        // Keep the link itself so the caller sees it and refuses it.
        let parent = existing.parent().ok_or("no parent folder")?;
        let name = existing.file_name().ok_or("no file name")?;
        parent
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", parent.display()))?
            .join(name)
    } else {
        existing
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", existing.display()))?
    };
    for c in rest.into_iter().rev() {
        out.push(c);
    }
    Ok(out)
}
