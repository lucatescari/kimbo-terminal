//! What keeps the structure from wearing down, beside the layers: which
//! workspace crate may build on which, how long a source file may get, and
//! what the drawing code (kit, views, shell) must leave to the layers below.

use std::path::Path;

use crate::layers::{is_test_file, layer, without_comments, without_tests};
use crate::packages::git;

/// The workspace crates each crate may depend on. gpui stays in the app:
/// none of these may name it.
const CRATES: &[(&str, &[&str])] = &[
    ("kimbo-vt", &[]),
    ("kimbo-config", &[]),
    ("kimbo-terminal", &[]),
    ("kimbo-workspace", &[]),
    ("kimbo-claude", &[]),
    ("kimbo-claude-notify", &[]),
    ("kimbo-claude-statusline", &[]),
    ("kimbo-core", &["kimbo-config", "kimbo-vt"]),
];

/// Lines a source file may have, unit tests and comments left out.
const MAX_LINES: usize = 700;

/// Files that were longer when the limit came, each with the length it may
/// not outgrow. Lower a number when its file shrinks; add none.
const LONG_FILES: &[(&str, usize)] = &[
    ("crates/kimbo-terminal/src/terminal.rs", 711),
    ("crates/kimbo-vt/src/input/key.rs", 954),
    ("crates/kimbo-vt/src/storage/page.rs", 840),
    ("src/claude/claude_install.rs", 835),
    ("src/engine/conformance.rs", 838),
    ("src/mascot/view.rs", 943),
    ("src/palette/mod.rs", 909),
];

/// Generated or plain data: length says nothing about it.
const DATA_FILES: &[&str] = &[
    "crates/kimbo-vt/src/terminal/x11_colors.rs",
    "crates/kimbo-vt/src/unicode/tables.rs",
];

/// The lowest layer that draws: the kit.
const KIT: u8 = 3;

/// Modules of the drawing layers this file leaves out: the design tokens
/// and the theme files are where colours and theme reads belong, and the
/// bench and the self-test measure and script the app from outside.
const NOT_DRAWING: &[&str] = &["look", "themes", "bench", "self_test", "main"];

/// What drawing code may not name, and where it belongs.
const LOWER_WORK: &[(&str, &str)] = &[
    (
        "std::fs::",
        "read files in a service (layer 1 or 2), off the UI thread",
    ),
    (
        "std::process::",
        "start programs in a service (layer 1 or 2)",
    ),
    ("Command::new", "start programs in a service (layer 1 or 2)"),
    ("std::net::", "use the network in a service (layer 1 or 2)"),
    (
        "thread::sleep",
        "wait with a timer of the background executor",
    ),
];

/// Lines that may name lower work, `(file, line)`.
const LOWER_WORK_ALLOWED: &[(&str, &str)] = &[
    // The temporary home of a shell in tests and benchmarks.
    ("src/term_view/mod.rs", "std::fs::create_dir_all(&home)"),
];

/// The problems of one crate manifest.
fn crate_problems(name: &str, manifest: &str) -> Vec<String> {
    let Some((_, allowed)) = CRATES.iter().find(|(n, _)| *n == name) else {
        return vec![format!(
            "crates/{name} is not in the crate table (xtask/src/structure.rs): \
             say what it may depend on"
        )];
    };
    dependencies(manifest)
        .into_iter()
        .filter(|dep| {
            dep.starts_with("gpui") || (dep.starts_with("kimbo-") && !allowed.contains(&&**dep))
        })
        .map(|dep| {
            format!("crates/{name} depends on {dep}: that turns the crates around, move the code")
        })
        .collect()
}

/// The names in the `[dependencies]` tables, those for one platform
/// included, dev and build dependencies left out.
fn dependencies(manifest: &str) -> Vec<String> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if let Some(table) = line.strip_prefix('[') {
            let table = table.trim_end_matches(']');
            inside = table == "dependencies" || table.ends_with(".dependencies");
            if let Some((_, name)) = table.split_once("dependencies.") {
                if !table.contains("dev-") && !table.contains("build-") {
                    out.push(name.to_owned());
                }
            }
        } else if inside && !line.starts_with('#') {
            if let Some((name, _)) = line.split_once(['=', '.', ' ']) {
                out.push(name.trim().to_owned());
            }
        }
    }
    out
}

/// The lines that count towards a file's length.
fn length(source: &str) -> usize {
    without_tests(&without_comments(source))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

fn length_problem(rel: &str, source: &str, long: &[(&str, usize)]) -> Option<String> {
    if DATA_FILES.contains(&rel) {
        return None;
    }
    let lines = length(source);
    match long.iter().find(|(file, _)| *file == rel) {
        Some((_, limit)) if lines > *limit => Some(format!(
            "{rel} grew to {lines} lines of code, over its limit of {limit}: \
             put the new part in a module of its own"
        )),
        Some(_) if lines <= MAX_LINES => Some(format!(
            "{rel} is down to {lines} lines: take it off LONG_FILES (xtask/src/structure.rs)"
        )),
        None if lines > MAX_LINES => Some(format!(
            "{rel} has {lines} lines of code, more than {MAX_LINES}: split it by job"
        )),
        _ => None,
    }
}

/// Whether `rel` is drawing code: the kit, a view or the shell.
fn draws(rel: &str) -> bool {
    let Some(inside) = rel.strip_prefix("src/") else {
        return false;
    };
    let top = inside.split('/').next().unwrap_or(inside);
    let module = top.trim_end_matches(".rs");
    layer(module).is_some_and(|l| l >= KIT) && !NOT_DRAWING.contains(&module)
}

/// Whether `line` writes a colour out as numbers.
fn raw_colour(line: &str) -> bool {
    ["rgb(", "rgba(", "hsl(", "hsla("].iter().any(|call| {
        line.match_indices(call).any(|(at, _)| {
            let word_start = !line[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            let number = line[at + call.len()..]
                .trim_start()
                .starts_with(|c: char| c.is_ascii_digit());
            word_start && number
        })
    })
}

fn drawing_problems(rel: &str, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in without_tests(&without_comments(source)).lines() {
        let shown = line.trim();
        if raw_colour(line) {
            out.push(format!(
                "{rel}: `{shown}` is a raw colour: take a token from src/look, so themes reach it"
            ));
        }
        let allowed = LOWER_WORK_ALLOWED
            .iter()
            .any(|(file, text)| *file == rel && line.contains(text));
        if allowed {
            continue;
        }
        if let Some((_, instead)) = LOWER_WORK.iter().find(|(name, _)| line.contains(name)) {
            out.push(format!("{rel}: `{shown}` does not belong here: {instead}"));
        }
    }
    out
}

fn problems(root: &Path) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    let list = |pattern: &str| {
        git(root, &["ls-files", "-co", "--exclude-standard", pattern])
            .ok_or_else(|| anyhow::anyhow!("git ls-files failed"))
    };
    for rel in list("crates/*/Cargo.toml")?.lines() {
        let name = rel.split('/').nth(1).unwrap_or(rel);
        let path = root.join(rel);
        if path.is_file() {
            out.extend(crate_problems(name, &std::fs::read_to_string(path)?));
        }
    }
    let sources = list("src/*.rs")? + &list("crates/*/src/*.rs")?;
    for rel in sources.lines().filter(|f| !is_test_file(f)) {
        let path = root.join(rel);
        if !path.is_file() {
            continue;
        }
        let source = std::fs::read_to_string(path)?;
        out.extend(length_problem(rel, &source, LONG_FILES));
        if draws(rel) {
            out.extend(drawing_problems(rel, &source));
        }
    }
    Ok(out)
}

/// `cargo xtask structure`.
pub fn run(root: &Path, args: &[String]) -> anyhow::Result<bool> {
    anyhow::ensure!(args.is_empty(), "structure: usage: cargo xtask structure");
    let found = problems(root)?;
    for problem in &found {
        println!("{problem}");
    }
    Ok(found.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logic_crate_never_builds_on_gpui_or_the_wrong_crate() {
        let ok = "[package]\nname = \"kimbo-core\"\n[dependencies]\nkimbo-vt = { path = \"../kimbo-vt\" }\nregex = \"1\"\n[dev-dependencies]\ngpui = \"1\"\n";
        assert!(crate_problems("kimbo-core", ok).is_empty());
        for line in [
            "gpui = \"1\"",
            "gpui.workspace = true",
            "kimbo-claude = { path = \"x\" }",
        ] {
            let bad = format!("[target.'cfg(unix)'.dependencies]\n{line}\n");
            assert_eq!(crate_problems("kimbo-core", &bad).len(), 1, "{line}");
        }
        let table = "[dependencies.gpui]\nversion = \"1\"\n";
        assert_eq!(crate_problems("kimbo-vt", table).len(), 1);
        assert_eq!(crate_problems("kimbo-new", ok).len(), 1, "not in the table");
    }

    #[test]
    fn a_file_has_a_limit_and_a_long_one_may_not_grow() {
        let lines = |n: usize| "let a = 1;\n".repeat(n);
        let long = &[("src/old.rs", 900)];
        assert_eq!(length_problem("src/new.rs", &lines(700), long), None);
        assert!(length_problem("src/new.rs", &lines(701), long).is_some());
        assert_eq!(length_problem("src/old.rs", &lines(900), long), None);
        assert!(length_problem("src/old.rs", &lines(901), long).is_some());
        assert!(
            length_problem("src/old.rs", &lines(600), long)
                .is_some_and(|p| p.contains("LONG_FILES")),
            "a file that got short leaves the list"
        );
    }

    #[test]
    fn tests_and_comments_do_not_count_as_length() {
        let source = "/// Doc.\nfn f() {}\n\n// Why.\n#[cfg(test)]\nmod tests {\n    fn a() {}\n    fn b() {}\n}\n";
        assert_eq!(length(source), 1);
    }

    #[test]
    fn drawing_code_takes_its_colours_from_the_look() {
        for bad in [
            "rgb(0xff5f57)",
            "gpui::hsla(0.0, 0.0, 0.0, A)",
            "rgba( 0x00000033 )",
        ] {
            assert_eq!(drawing_problems("src/chrome/x.rs", bad).len(), 1, "{bad}");
        }
        for fine in ["look.rgba(TokenKey::Fg)", "a.to_rgb()", "// rgb(0xffffff)"] {
            assert!(
                drawing_problems("src/chrome/x.rs", fine).is_empty(),
                "{fine}"
            );
        }
    }

    #[test]
    fn drawing_code_leaves_files_and_programs_to_services() {
        for bad in [
            "std::fs::read(p)",
            "Command::new(\"ls\")",
            "std::thread::sleep(d)",
        ] {
            assert_eq!(drawing_problems("src/window/x.rs", bad).len(), 1, "{bad}");
        }
        let home = "if let Err(e) = std::fs::create_dir_all(&home) {";
        assert!(drawing_problems("src/term_view/mod.rs", home).is_empty());
        assert_eq!(drawing_problems("src/window/x.rs", home).len(), 1);
    }

    #[test]
    fn the_drawing_layers_are_the_kit_the_views_and_the_shell() {
        for rel in [
            "src/ui/button.rs",
            "src/chrome/tab_row.rs",
            "src/window.rs",
            "src/tabs/events.rs",
        ] {
            assert!(draws(rel), "{rel}");
        }
        for rel in [
            "src/look/mod.rs",
            "src/updater/download.rs",
            "src/bench.rs",
            "crates/kimbo-vt/src/lib.rs",
        ] {
            assert!(!draws(rel), "{rel}");
        }
    }
}
