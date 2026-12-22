//! The licence texts of every crate the shipped programs contain, as one
//! file for the app bundle. Most of the licences ask for that.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// The programs in the app bundle.
const SHIPPED: [&str; 3] = ["kimbo", "kimbo-claude-statusline", "kimbo-claude-notify"];
const TARGET: &str = "aarch64-apple-darwin";
/// What a licence file's name starts with, in capitals.
const FILE_NAMES: [&str; 5] = ["LICEN", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"];

const MIT: &str = "\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Crate {
    name: String,
    version: String,
    licence: String,
    authors: String,
    repository: String,
    texts: Vec<String>,
}

/// `cargo xtask licences <file>`: writes the texts to `file`.
pub fn run(root: &Path, args: &[String]) -> Result<bool> {
    let [out] = args else {
        bail!("usage: cargo xtask licences <file>");
    };
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(["--filter-platform", TARGET])
        .current_dir(root)
        .output()
        .context("cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let mut crates = Vec::new();
    for package in shipped_packages(&metadata, &SHIPPED)? {
        crates.push(read_crate(package)?);
    }
    crates.sort();
    std::fs::write(out, render(&crates)?).with_context(|| format!("writing {out}"))?;
    println!("{} crates in {out}", crates.len());
    Ok(true)
}

/// The packages from a registry that the programs `roots` link, found over
/// their normal dependencies: build and test dependencies do not ship.
fn shipped_packages<'a>(metadata: &'a Value, roots: &[&str]) -> Result<Vec<&'a Value>> {
    let packages: HashMap<&str, &Value> = array(&metadata["packages"])
        .iter()
        .map(|p| (text(&p["id"]), p))
        .collect();
    let nodes: HashMap<&str, &Value> = array(&metadata["resolve"]["nodes"])
        .iter()
        .map(|n| (text(&n["id"]), n))
        .collect();
    let mut queue: Vec<&str> = packages
        .iter()
        .filter(|(_, p)| p["source"].is_null() && roots.contains(&text(&p["name"])))
        .map(|(id, _)| *id)
        .collect();
    if queue.len() != roots.len() {
        bail!("not all of {roots:?} are in the workspace");
    }
    let mut seen: BTreeSet<&str> = queue.iter().copied().collect();
    while let Some(id) = queue.pop() {
        let node = nodes.get(id).with_context(|| format!("no node {id}"))?;
        for dep in array(&node["deps"]) {
            let ships = array(&dep["dep_kinds"]).iter().any(|k| k["kind"].is_null());
            let dep = text(&dep["pkg"]);
            if ships && seen.insert(dep) {
                queue.push(dep);
            }
        }
    }
    seen.into_iter()
        .map(|id| packages.get(id).copied().context("a node has no package"))
        .filter(|p| p.as_ref().map_or(true, |p| !p["source"].is_null()))
        .collect()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn read_crate(package: &Value) -> Result<Crate> {
    let manifest = Path::new(text(&package["manifest_path"]));
    let dir = manifest.parent().context("a manifest has a folder")?;
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_uppercase();
        if FILE_NAMES.iter().any(|f| name.starts_with(f)) && entry.path().is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    let mut texts = Vec::new();
    for file in files {
        let bytes = std::fs::read(&file).with_context(|| file.display().to_string())?;
        texts.push(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"));
    }
    let authors: Vec<&str> = array(&package["authors"]).iter().map(text).collect();
    Ok(Crate {
        name: text(&package["name"]).to_owned(),
        version: text(&package["version"]).to_owned(),
        licence: text(&package["license"]).to_owned(),
        authors: authors.join(", "),
        repository: text(&package["repository"]).to_owned(),
        texts,
    })
}

/// The list of crates, then each text once with the crates it belongs to.
/// A crate without a licence file gets the MIT text when it offers MIT, and
/// is an error otherwise.
fn render(crates: &[Crate]) -> Result<String> {
    let mut by_text: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = String::from(
        "Kimbo contains the Rust crates below. Their licence texts follow the list.\n\n",
    );
    for c in crates {
        let id = format!("{} {}", c.name, c.version);
        writeln!(out, "{id}: {} {}", c.licence, c.repository)?;
        if c.texts.is_empty() {
            let offers_mit = c
                .licence
                .split(|ch: char| !(ch.is_alphanumeric() || "-.".contains(ch)))
                .any(|word| word == "MIT");
            if !offers_mit {
                bail!("{id} ({}) has no licence file", c.licence);
            }
            let holder = if c.authors.is_empty() {
                format!("the {} authors", c.name)
            } else {
                c.authors.clone()
            };
            let text = format!("MIT License\n\nCopyright (c) {holder}\n\n{MIT}");
            by_text.entry(text).or_default().push(id);
            continue;
        }
        for text in &c.texts {
            by_text
                .entry(text.trim_end().to_owned() + "\n")
                .or_default()
                .push(id.clone());
        }
    }
    let line = "=".repeat(78);
    for (text, ids) in by_text {
        write!(out, "\n{line}\n{}\n{line}\n\n{text}", ids.join(", "))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn krate(name: &str, licence: &str, texts: &[&str]) -> Crate {
        Crate {
            name: name.into(),
            version: "1.0.0".into(),
            licence: licence.into(),
            authors: "Ann".into(),
            repository: format!("https://x/{name}"),
            texts: texts.iter().map(|t| (*t).to_string()).collect(),
        }
    }

    #[test]
    fn a_shared_text_is_printed_once_with_all_its_crates() {
        let out = render(&[
            krate("a", "ISC", &["shared text\n"]),
            krate("b", "ISC", &["shared text"]),
        ])
        .unwrap();
        assert_eq!(out.matches("shared text").count(), 1, "{out}");
        assert!(out.contains("\na 1.0.0, b 1.0.0\n"), "{out}");
        assert!(out.contains("a 1.0.0: ISC https://x/a\n"), "{out}");
    }

    #[test]
    fn a_crate_without_a_file_gets_the_mit_text_or_fails() {
        let out = render(&[krate("a", "Zlib OR Apache-2.0 OR MIT", &[])]).unwrap();
        assert!(out.contains("Copyright (c) Ann\n\nPermission is hereby granted"));
        let error = render(&[krate("a", "MIT-0", &[])]).unwrap_err().to_string();
        assert_eq!(error, "a 1.0.0 (MIT-0) has no licence file");
    }

    /// The app links `lib`, which links `deep`. `build` and `dev` are only
    /// needed to build and test, and `other` belongs to another program.
    #[test]
    fn only_what_ships_is_listed() {
        let dep = |id: &str, kind: Value| json!({"pkg": id, "dep_kinds": [{"kind": kind}]});
        let package = |id: &str, source: Value| json!({"id": id, "name": id, "source": source});
        let node = |id: &str, deps: Vec<Value>| json!({"id": id, "deps": deps});
        let metadata = json!({
            "packages": [
                package("app", Value::Null),
                package("own", Value::Null),
                package("tool", Value::Null),
                package("lib", json!("registry")),
                package("deep", json!("registry")),
                package("build", json!("registry")),
                package("dev", json!("registry")),
                package("other", json!("registry")),
            ],
            "resolve": {"nodes": [
                node("app", vec![
                    dep("own", Value::Null),
                    dep("build", json!("build")),
                    dep("dev", json!("dev")),
                ]),
                node("own", vec![dep("lib", Value::Null)]),
                node("tool", vec![dep("other", Value::Null)]),
                node("lib", vec![dep("deep", Value::Null)]),
                node("deep", vec![]),
                node("build", vec![]),
                node("dev", vec![]),
                node("other", vec![]),
            ]},
        });
        let names: Vec<&str> = shipped_packages(&metadata, &["app"])
            .unwrap()
            .into_iter()
            .map(|p| text(&p["name"]))
            .collect();
        assert_eq!(names, ["deep", "lib"]);
        assert!(shipped_packages(&metadata, &["missing"]).is_err());
    }
}
