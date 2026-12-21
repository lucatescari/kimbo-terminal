//! Which test targets in `tests/` open real windows. They run a real gpui
//! `Application`, take the keyboard and catch the user's own typing, so they
//! never run unattended or two at once. This list is the one source of truth;
//! AGENTS.md describes it.

use std::io;
use std::path::Path;

const WINDOW_TARGETS: &[&str] = &[
    "accessibility",
    "bench_cli",
    "blur_probe",
    "lifecycle",
    "pixels",
    "term_ime",
    "vibrancy",
    "window_menu",
];

pub fn opens_windows(target: &str) -> bool {
    target.ends_with("_appkit") || WINDOW_TARGETS.contains(&target)
}

/// The names of the root package's test targets, one per `tests/*.rs`.
pub fn all(root: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(root.join("tests"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "rs") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_owned());
            }
        }
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_and_listed_targets_open_windows() {
        for name in [
            "keys_appkit",
            "os_appkit",
            "pixels",
            "lifecycle",
            "bench_cli",
        ] {
            assert!(opens_windows(name), "{name}");
        }
    }

    #[test]
    fn pixel_suites_and_model_tests_are_headless() {
        for name in [
            "term_pixels",
            "theme_pixels",
            "tabs",
            "pane",
            "appkit_helpers",
        ] {
            assert!(!opens_windows(name), "{name}");
        }
    }

    #[test]
    fn finds_this_repos_targets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let names = all(&root).expect("tests/ exists");
        assert!(names.contains(&"pixels".to_owned()));
        assert!(names.contains(&"theme_pixels".to_owned()));
        assert!(!names.iter().any(|n| n.ends_with(".rs")));
    }
}
