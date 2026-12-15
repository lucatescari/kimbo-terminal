//! Finding themes: kimbo-next's own folder, then today's folder (read only),
//! then the built-ins.

use std::path::{Path, PathBuf};

use super::format::{parse, Format};
use super::tokens::{Base, Tokens};
use super::{base_tokens, resolve};

/// The theme folders themselves, for example `.../kimbo-next/themes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeDirs {
    pub own: PathBuf,
    pub kimbo: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    /// A file in `own`, in either format.
    Own(PathBuf),
    KimboLegacy(PathBuf),
    KimboNew(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LookTheme {
    pub slug: String,
    pub name: String,
    pub base: Base,
    pub author: String,
    pub version: String,
    pub origin: Origin,
    pub tokens: Tokens,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeEntry {
    pub slug: String,
    pub name: String,
    pub base: Base,
    pub origin: Origin,
}

pub const BUILTIN_SLUGS: [&str; 2] = ["kimbo-dark", "kimbo-light"];

pub fn builtin(slug: &str) -> Option<LookTheme> {
    let (base, bytes) = match slug {
        "kimbo-dark" => (Base::Dark, include_str!("../themes/next/kimbo-dark.json")),
        "kimbo-light" => (Base::Light, include_str!("../themes/next/kimbo-light.json")),
        _ => return None,
    };
    let sparse = parse(bytes.as_bytes()).expect("embedded built-in theme parses");
    Some(LookTheme {
        slug: slug.to_string(),
        name: or_slug(sparse.name, slug),
        base,
        author: sparse.author,
        version: sparse.version,
        origin: Origin::Builtin,
        tokens: base_tokens(base).clone(),
    })
}

fn or_slug(name: String, slug: &str) -> String {
    if name.is_empty() {
        slug.to_string()
    } else {
        name
    }
}

/// A slug names a file, never a path.
fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Reads `dir/slug.json`. A missing or unparseable file is `None`.
fn read_theme(dir: &Path, slug: &str, is_kimbo_dir: bool) -> Option<LookTheme> {
    let path = dir.join(format!("{slug}.json"));
    let bytes = std::fs::read(&path).ok()?;
    let sparse = match parse(&bytes) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("skipping theme {}: {e}", path.display());
            return None;
        }
    };
    let origin = match (is_kimbo_dir, sparse.format) {
        (false, _) => Origin::Own(path),
        (true, Format::Legacy) => Origin::KimboLegacy(path),
        (true, Format::New) => Origin::KimboNew(path),
    };
    let tokens = resolve(&sparse);
    Some(LookTheme {
        slug: slug.to_string(),
        name: or_slug(sparse.name, slug),
        base: sparse.base,
        author: sparse.author,
        version: sparse.version,
        origin,
        tokens,
    })
}

/// The theme for `slug`: `own`, then `kimbo`, then the built-ins, else Kimbo
/// Dark. The returned `slug` is the one that was found (`kimbo-dark` on a
/// miss), so a caller that wants to keep the name it was configured with
/// must hold on to it itself.
pub fn load(slug: &str, dirs: &ThemeDirs) -> LookTheme {
    if valid_slug(slug) {
        if let Some(t) = read_theme(&dirs.own, slug, false) {
            return t;
        }
        if let Some(t) = dirs
            .kimbo
            .as_deref()
            .and_then(|d| read_theme(d, slug, true))
        {
            return t;
        }
        if let Some(t) = builtin(slug) {
            return t;
        }
    }
    builtin("kimbo-dark").expect("kimbo-dark is built in")
}

fn slugs_in(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut slugs: Vec<String> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? != "json" {
                return None;
            }
            let stem = p.file_stem()?.to_str()?.to_string();
            valid_slug(&stem).then_some(stem)
        })
        .collect();
    slugs.sort();
    slugs
}

/// Built-ins first, then `own` by slug, then `kimbo` by slug. A slug already
/// listed is skipped, and each entry is the one `load` would return (a user
/// file that shadows a built-in takes its place in the first two rows).
pub fn list(dirs: &ThemeDirs) -> Vec<ThemeEntry> {
    let mut out: Vec<ThemeEntry> = Vec::new();
    let mut push = |t: LookTheme| {
        if !out.iter().any(|e| e.slug == t.slug) {
            out.push(ThemeEntry {
                slug: t.slug,
                name: t.name,
                base: t.base,
                origin: t.origin,
            });
        }
    };
    for slug in BUILTIN_SLUGS {
        push(load(slug, dirs));
    }
    for slug in slugs_in(&dirs.own) {
        if let Some(t) = read_theme(&dirs.own, &slug, false) {
            push(t);
        }
    }
    if let Some(kimbo) = &dirs.kimbo {
        for slug in slugs_in(kimbo) {
            if let Some(t) = read_theme(kimbo, &slug, true) {
                push(t);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::color::Color;
    use std::fs;
    use std::path::Path;

    fn new_file(dir: &Path, slug: &str, bg: &str) {
        fs::create_dir_all(dir).unwrap();
        let body = format!(
            r##"{{"name":"{slug} name","base":"dark","tokens":{{"bg":"{bg}","fg":"#EEEEEE"}}}}"##
        );
        fs::write(dir.join(format!("{slug}.json")), body).unwrap();
    }

    fn legacy_file(dir: &Path, slug: &str, bg: &str) {
        fs::create_dir_all(dir).unwrap();
        let body = format!(
            r##"{{"name":"{slug} legacy","type":"dark","colors":{{"terminal.background":"{bg}","terminal.foreground":"#EEEEEE"}}}}"##
        );
        fs::write(dir.join(format!("{slug}.json")), body).unwrap();
    }

    fn dirs(root: &Path) -> ThemeDirs {
        ThemeDirs {
            own: root.join("own"),
            kimbo: Some(root.join("kimbo")),
        }
    }

    fn c(s: &str) -> Color {
        Color::parse(s).unwrap()
    }

    #[test]
    fn lookup_order_own_then_kimbo_then_builtin() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        new_file(&d.own, "ocean", "#0A0B0C");
        legacy_file(d.kimbo.as_ref().unwrap(), "ocean", "#101112");
        let t = load("ocean", &d);
        assert_eq!(t.origin, Origin::Own(d.own.join("ocean.json")));
        assert_eq!(t.tokens.bg, c("#0A0B0C"));
        fs::remove_file(d.own.join("ocean.json")).unwrap();
        let t = load("ocean", &d);
        assert_eq!(
            t.origin,
            Origin::KimboLegacy(d.kimbo.as_ref().unwrap().join("ocean.json"))
        );
        assert_eq!(t.tokens.bg, c("#101112"));
        new_file(d.kimbo.as_ref().unwrap(), "fresh", "#202122");
        assert!(matches!(load("fresh", &d).origin, Origin::KimboNew(_)));
        let t = load("kimbo-light", &d);
        assert_eq!(t.origin, Origin::Builtin);
        assert_eq!(t.tokens, builtin("kimbo-light").unwrap().tokens);
    }

    #[test]
    fn user_file_shadows_builtin() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        new_file(&d.own, "kimbo-dark", "#000000");
        let t = load("kimbo-dark", &d);
        assert_eq!(t.tokens.bg, c("#000000"));
        assert!(matches!(t.origin, Origin::Own(_)));
        let listed = list(&d);
        assert_eq!(listed[0].slug, "kimbo-dark");
        assert!(matches!(listed[0].origin, Origin::Own(_)));
    }

    #[test]
    fn not_found_is_kimbo_dark() {
        let tmp = tempfile::tempdir().unwrap();
        let t = load("nope", &dirs(tmp.path()));
        assert_eq!(t.slug, "kimbo-dark");
        assert_eq!(t.tokens, builtin("kimbo-dark").unwrap().tokens);
    }

    #[test]
    fn hostile_slugs_fall_back_to_kimbo_dark() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        fs::create_dir_all(&d.own).unwrap();
        // Parent of `own`, reachable by "../secret", with a distinct bg.
        new_file(tmp.path(), "secret", "#ABCDEF");
        fs::write(tmp.path().join("own").join("x.json"), "{}").unwrap();
        for slug in ["../secret", "a/b", "", ".", "..", "x\\y"] {
            let t = load(slug, &d);
            assert_eq!(t.slug, "kimbo-dark", "{slug:?}");
            assert_ne!(t.tokens.bg, c("#ABCDEF"), "{slug:?}");
            assert_eq!(t.origin, Origin::Builtin, "{slug:?}");
        }
    }

    #[test]
    fn bad_files_are_skipped_by_list() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        fs::create_dir_all(&d.own).unwrap();
        fs::write(d.own.join("broken.json"), b"{").unwrap();
        fs::write(d.own.join("notheme.json"), br#"{"name":"x"}"#).unwrap();
        fs::write(d.own.join("readme.txt"), b"hi").unwrap();
        new_file(&d.own, "good", "#111111");
        let slugs: Vec<_> = list(&d).into_iter().map(|e| e.slug).collect();
        assert_eq!(slugs, ["kimbo-dark", "kimbo-light", "good"]);
        assert_eq!(load("broken", &d).slug, "kimbo-dark");
    }

    #[test]
    fn list_orders_own_then_kimbo_and_skips_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let k = d.kimbo.clone().unwrap();
        new_file(&d.own, "zeta", "#111111");
        new_file(&d.own, "alpha", "#111111");
        legacy_file(&k, "alpha", "#222222");
        legacy_file(&k, "beta", "#222222");
        let got: Vec<_> = list(&d).into_iter().map(|e| (e.slug, e.origin)).collect();
        assert_eq!(got[2].0, "alpha");
        assert!(matches!(got[2].1, Origin::Own(_)));
        assert_eq!(got[3].0, "zeta");
        assert_eq!(got[4].0, "beta");
        assert!(matches!(got[4].1, Origin::KimboLegacy(_)));
        assert_eq!(got.len(), 5);
    }

    #[test]
    fn loading_never_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let k = d.kimbo.clone().unwrap();
        fs::create_dir_all(&k).unwrap();
        fs::write(
            k.join("kimbo-dark.json"),
            include_bytes!("../themes/kimbo-dark.json"),
        )
        .unwrap();
        fs::write(
            k.join("kimbo-light.json"),
            include_bytes!("../themes/kimbo-light.json"),
        )
        .unwrap();
        new_file(&k, "fresh", "#303132");
        let snapshot = || {
            let mut v: Vec<_> = fs::read_dir(&k)
                .unwrap()
                .map(|e| {
                    let p = e.unwrap().path();
                    let m = fs::metadata(&p).unwrap().modified().unwrap();
                    (p.clone(), fs::read(&p).unwrap(), m)
                })
                .collect();
            v.sort();
            v
        };
        let before = snapshot();
        let entries = list(&d);
        for e in &entries {
            load(&e.slug, &d);
        }
        load("missing", &d);
        assert_eq!(snapshot(), before);
        assert!(!d.own.exists(), "own folder must stay absent");
    }
}
