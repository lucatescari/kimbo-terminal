//! The app crate's layers: each top-level module of `src/` sits in one, and
//! may import only its own layer or a lower one. Views (layer 4) do not
//! import other views; the shell composes them. There are no exceptions.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::packages::git;

const VIEWS: u8 = 4;

/// The layer of the top-level module `name`, or `None` for one not listed.
pub fn layer(name: &str) -> Option<u8> {
    Some(match name {
        "actions" | "log_err" | "links" | "file_drop" => 0,
        "engine" | "host" | "pane" | "images" | "platform" | "data" | "version" | "telemetry"
        | "app_icon" | "controls" | "log_file" | "documents" => 1,
        "settings" | "session" | "claude" | "updater" | "os" | "bell" | "keys" | "notice"
        | "release_notes" | "cli" | "system_alert" | "program_notice" | "program_status" => 2,
        "look" | "themes" | "ui" => 3,
        "term_view" | "chrome" | "palette" | "settings_ui" | "toast" | "confirm" | "whats_new"
        | "welcome" | "mascot" | "hud_view" | "reader" => VIEWS,
        "window" | "panes" | "tabs" | "menus" | "startup" | "lib" | "main" | "bench"
        | "self_test" | "settings_apply" => 5,
        _ => return None,
    })
}

/// Whether module `from` may import module `to`.
fn allowed(from: u8, to: u8) -> bool {
    to < from || (to == from && from != VIEWS)
}

/// The top-level modules `source` names through `crate::`, outside
/// comments and `#[cfg(test)]` modules. `use crate::{a, b::c}` names `a`
/// and `b`.
pub fn imports(source: &str) -> BTreeSet<String> {
    let code = without_tests(&without_comments(source));
    let mut out = BTreeSet::new();
    let mut rest = code.as_str();
    while let Some(at) = rest.find("crate::") {
        rest = &rest[at + "crate::".len()..];
        if let Some(group) = rest.strip_prefix('{') {
            out.extend(group_heads(group));
        } else {
            out.insert(ident(rest).to_owned());
        }
    }
    out.retain(|m| !m.is_empty() && m != "self");
    out
}

pub fn without_comments(source: &str) -> String {
    source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `source` without the `#[cfg(test)] mod name { ... }` blocks.
pub fn without_tests(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..at]);
        let after = &rest[at + "#[cfg(test)]".len()..];
        let item = after.trim_start();
        let is_block = item
            .strip_prefix("pub(crate) ")
            .unwrap_or(item)
            .starts_with("mod ")
            && item
                .find('{')
                .is_some_and(|b| item.find(';').is_none_or(|s| b < s));
        if !is_block {
            rest = after;
            continue;
        }
        let open = after.find('{').expect("checked above");
        let mut depth = 0usize;
        let mut end = after.len();
        for (i, c) in after[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// A source file compiled only for unit tests (`mod x_tests;` under
/// `#[cfg(test)]`).
pub fn is_test_file(rel: &str) -> bool {
    rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs")
}

fn ident(s: &str) -> &str {
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    &s[..end]
}

/// The first segment of each item of a `{...}` use group, `group` starting
/// after its `{`.
fn group_heads(group: &str) -> Vec<String> {
    let mut heads = Vec::new();
    let mut depth = 0usize;
    let mut at_item = true;
    for (i, c) in group.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => break,
            '}' => depth -= 1,
            ',' if depth == 0 => at_item = true,
            c if at_item && depth == 0 && (c.is_ascii_alphabetic() || c == '_') => {
                heads.push(ident(&group[i..]).to_owned());
                at_item = false;
            }
            _ => {}
        }
    }
    heads
}

/// A `from -> to` import that breaks the layers.
pub type Pair = (String, String);

/// The layer violations among the app's sources.
pub fn violations(root: &Path) -> anyhow::Result<BTreeSet<Pair>> {
    let mut found = BTreeSet::new();
    let src = root.join("src");
    let lib = std::fs::read_to_string(src.join("lib.rs"))?;
    let items = root_items(&lib, |module| {
        std::fs::read_to_string(src.join(format!("{module}.rs")))
            .or_else(|_| std::fs::read_to_string(src.join(module).join("mod.rs")))
            .unwrap_or_default()
    });
    let files = git(root, &["ls-files", "src"]).unwrap_or_default();
    for rel in files
        .lines()
        .filter(|f| f.ends_with(".rs") && !is_test_file(f))
    {
        let inside = Path::new(rel).strip_prefix("src").unwrap_or(Path::new(rel));
        let Some(top) = inside
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
        else {
            continue;
        };
        let from = top.trim_end_matches(".rs");
        let from_layer =
            layer(from).ok_or_else(|| anyhow::anyhow!("layers: src/{top} has no layer"))?;
        let source = std::fs::read_to_string(src.join(inside))?;
        for to in imports(&source) {
            let to = match layer(&to) {
                Some(_) => to,
                None => match items.get(&to) {
                    Some(module) => module.clone(),
                    None => continue,
                },
            };
            if to == from {
                continue;
            }
            if let Some(to_layer) = layer(&to) {
                if !allowed(from_layer, to_layer) {
                    found.insert((from.to_owned(), to));
                }
            }
        }
    }
    Ok(found)
}

/// The items `crate::` names at the crate root (`lib` is the root's own
/// source), each with the top-level module that defines it: what
/// `pub use module::{..}` and `pub use module::*` bring up, and what the
/// root itself declares (`lib`). `module_source` reads a module's file.
pub fn root_items(lib: &str, module_source: impl Fn(&str) -> String) -> HashMap<String, String> {
    let code = without_tests(&without_comments(lib));
    let mut out = HashMap::new();
    for name in declared(&code) {
        out.insert(name, "lib".to_owned());
    }
    for stmt in code.split(';') {
        let Some(path) = stmt.trim().strip_prefix("pub use ") else {
            continue;
        };
        let path = path.trim();
        let module = ident(path);
        if layer(module).is_none() || module == "lib" {
            continue;
        }
        let rest = &path[module.len()..];
        if rest.trim() == "::*" {
            for name in declared(&module_source(module)) {
                out.insert(name, module.to_owned());
            }
            continue;
        }
        for leaf in rest.replace(['{', '}'], ",").split(',') {
            let leaf = leaf.trim();
            let name = match leaf.rsplit_once(" as ") {
                Some((_, alias)) => alias.trim(),
                None => leaf.rsplit("::").next().unwrap_or("").trim(),
            };
            if !name.is_empty() && name != "self" && name != "*" {
                out.insert(name.to_owned(), module.to_owned());
            }
        }
    }
    out
}

/// The names `source` declares at its top: `pub` items, and the actions
/// of an `actions!(namespace, [..])` block.
fn declared(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix("pub ") else {
            continue;
        };
        for kind in [
            "fn ", "struct ", "enum ", "const ", "static ", "type ", "trait ",
        ] {
            if let Some(name) = rest.strip_prefix(kind) {
                out.push(ident(name).to_owned());
            }
        }
    }
    if let Some(at) = source.find("actions!(") {
        let body = &source[at..];
        if let (Some(open), Some(close)) = (body.find('['), body.find(']')) {
            for line in body[open + 1..close].lines() {
                let name = ident(line.trim());
                if !name.is_empty() && name.starts_with(char::is_uppercase) {
                    out.push(name.to_owned());
                }
            }
        }
    }
    out
}

/// What to tell about the violation `from -> to`.
fn problem((from, to): &Pair) -> String {
    format!(
        "src/{from} imports {to}, a higher layer or another view: \
         move the code down, or pass it in from the shell"
    )
}

/// `cargo xtask layers`.
pub fn run(root: &Path, args: &[String]) -> anyhow::Result<bool> {
    anyhow::ensure!(args.is_empty(), "layers: usage: cargo xtask layers");
    let found = violations(root)?;
    for pair in &found {
        println!("{}", problem(pair));
    }
    Ok(found.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_paths_and_use_groups() {
        let source = "use crate::look::Look;\nuse crate::{ui::Button, keys::{a, b}, self};\nfn f() { crate::toast::show(); }\n";
        assert_eq!(
            imports(source),
            ["keys", "look", "toast", "ui"].map(String::from).into()
        );
    }

    #[test]
    fn leaves_out_comments_and_every_test_module() {
        let source = "/// See [`crate::mascot::sprite`].\n// crate::window\nuse crate::look::Look;\n#[cfg(test)]\npub(crate) mod test_support {\n    fn f() { if true { crate::keys::init(); } }\n}\nuse crate::ui::Button;\n#[cfg(test)]\nmod motion_tests;\n";
        assert_eq!(imports(source), ["look", "ui"].map(String::from).into());
        assert!(is_test_file("src/ui/motion_tests.rs"));
        assert!(!is_test_file("src/ui/motion.rs"));
    }

    #[test]
    fn crate_root_items_count_as_their_module() {
        let lib = "pub mod window;\npub use window::{open, KimboWindow as Root};\npub use actions::*;\npub use menus::APP_NAME;\npub fn save_for_exit() {}\n";
        let items = root_items(lib, |m| {
            match m {
            "actions" => "actions!(\n    kimbo,\n    [\n        /// Close it.\n        CloseTab,\n        NewTab,\n    ]\n);\n".into(),
            _ => String::new(),
        }
        });
        assert_eq!(items.get("Root").map(String::as_str), Some("window"));
        assert_eq!(items.get("open").map(String::as_str), Some("window"));
        assert_eq!(items.get("CloseTab").map(String::as_str), Some("actions"));
        assert_eq!(items.get("NewTab").map(String::as_str), Some("actions"));
        assert_eq!(items.get("APP_NAME").map(String::as_str), Some("menus"));
        assert_eq!(items.get("save_for_exit").map(String::as_str), Some("lib"));
        assert_eq!(items.get("KimboWindow"), None, "renamed by as");
    }

    #[test]
    fn leaves_out_the_unit_tests() {
        let source =
            "use crate::look::Look;\n#[cfg(test)]\nmod tests {\n    use crate::window::X;\n}\n";
        assert_eq!(imports(source), ["look"].map(String::from).into());
    }

    #[test]
    fn down_is_fine_up_and_sideways_between_views_are_not() {
        assert!(allowed(4, 3));
        assert!(allowed(2, 2));
        assert!(!allowed(2, 4));
        assert!(!allowed(4, 4));
    }

    #[test]
    fn a_violation_names_both_modules_and_the_way_out() {
        assert_eq!(
            problem(&("ui".to_owned(), "keys".to_owned())),
            "src/ui imports keys, a higher layer or another view: \
             move the code down, or pass it in from the shell"
        );
    }

    #[test]
    fn the_app_keeps_to_its_layers() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let found = violations(&root).expect("every src/ module is in the table");
        assert_eq!(found, BTreeSet::new());
    }
}
