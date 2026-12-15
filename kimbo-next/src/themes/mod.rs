//! The themes Kimbo Next ships and how they are found. The built-ins are
//! kimbo-config's two plus the ported classic pair; lookup keeps the 1c
//! order (own themes, today's themes, built-ins, Kimbo Dark).

pub mod builtin;
pub mod catalog;
pub mod filter;
pub mod library;
pub mod preview;

use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use kimbo_config::look::{Format, LookTheme, Origin, ThemeDirs, ThemeEntry};

use crate::data::MAX_THEME_BYTES;

/// `O_NONBLOCK` from `<fcntl.h>` (no `libc` dependency for one flag).
#[cfg(any(target_os = "macos", target_os = "ios"))]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
const O_NONBLOCK: i32 = 0o4000;

/// The bytes of a theme file in a themes folder, or `None`. kimbo-config's
/// loader reads with an unbounded `fs::read`, so Kimbo Next reads the files
/// itself: a regular file (a symlink only to one) of at most
/// [`MAX_THEME_BYTES`]. A FIFO, a device or a folder named `*.json` would
/// block or never end; it is skipped and logged, as is an oversized file.
fn read_folder_theme(path: &Path) -> Option<Vec<u8>> {
    let skip = |why: &str| {
        log::warn!("skipping theme {}: {why}", path.display());
        None
    };
    // A missing file is the common case (lookup tries each folder): quiet.
    let link = std::fs::symlink_metadata(path).ok()?;
    let target = if link.file_type().is_symlink() {
        match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => return skip("a broken link"),
        }
    } else {
        link
    };
    if !target.is_file() {
        return skip("not a regular file");
    }
    if target.len() > MAX_THEME_BYTES {
        return skip("larger than 256 KiB");
    }
    // The path may be swapped for a FIFO after the check: open without
    // blocking and check the opened file again.
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
    else {
        return skip("cannot be opened");
    };
    match file.metadata() {
        Ok(m) if m.is_file() => {}
        _ => return skip("not a regular file"),
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_THEME_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return skip("cannot be read");
    }
    if bytes.len() as u64 > MAX_THEME_BYTES {
        return skip("larger than 256 KiB");
    }
    Some(bytes)
}

/// kimbo-config's slug rule: a slug names a file, never a path.
fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `dir/slug.json` through [`read_folder_theme`], parsed and resolved the
/// way kimbo-config's loader does it.
fn read_theme(dir: &Path, slug: &str, is_kimbo_dir: bool) -> Option<LookTheme> {
    let path = dir.join(format!("{slug}.json"));
    let bytes = read_folder_theme(&path)?;
    let sparse = match kimbo_config::look::parse(&bytes) {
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
    let tokens = kimbo_config::look::resolve(&sparse);
    let name = if sparse.name.is_empty() {
        slug.to_string()
    } else {
        sparse.name
    };
    Some(LookTheme {
        slug: slug.to_string(),
        name,
        base: sparse.base,
        author: sparse.author,
        version: sparse.version,
        origin,
        tokens,
    })
}

fn read_in(slug: &str, dirs: &ThemeDirs) -> Option<LookTheme> {
    if !valid_slug(slug) {
        return None;
    }
    read_theme(&dirs.own, slug, false).or_else(|| {
        dirs.kimbo
            .as_deref()
            .and_then(|d| read_theme(d, slug, true))
    })
}

/// The theme for `slug`, in the 1c order: own themes, today's themes, the
/// built-ins (Kimbo Next's four), else Kimbo Dark. Folder files are read
/// through [`read_folder_theme`] (regular files of at most 256 KiB).
pub fn load(slug: &str, dirs: &ThemeDirs) -> LookTheme {
    read_in(slug, dirs)
        .or_else(|| builtin::builtin(slug))
        .unwrap_or_else(|| builtin::builtin("kimbo-dark").expect("kimbo-dark is built in"))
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

/// The built-ins first in [`builtin::BUILTIN_SLUGS`] order (a user file
/// shadowing one takes its place), then `own` by slug, then today's by
/// slug, each slug once and each entry the one [`load`] returns. The order
/// of kimbo-config's `list`, with the classic pair after Kimbo Light.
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
    for slug in builtin::BUILTIN_SLUGS {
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

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-themes-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn dirs(root: &std::path::Path) -> ThemeDirs {
        ThemeDirs {
            own: root.join("own"),
            kimbo: Some(root.join("kimbo")),
        }
    }

    #[test]
    fn classic_slugs_load_and_list_after_the_first_two() {
        let tmp = temp("classic");
        let d = dirs(&tmp);
        let t = load("kimbo-classic-light", &d);
        assert_eq!(t.slug, "kimbo-classic-light");
        assert_eq!(t.origin, Origin::Builtin);
        assert_eq!(load("nope", &d).slug, "kimbo-dark");
        let slugs: Vec<_> = list(&d).into_iter().map(|e| e.slug).collect();
        assert_eq!(slugs, builtin::BUILTIN_SLUGS);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn a_fifo_and_an_oversized_file_are_skipped_quickly() {
        let tmp = temp("unsafe");
        let d = dirs(&tmp);
        std::fs::create_dir_all(&d.own).unwrap();
        std::fs::write(
            d.own.join("good.json"),
            r##"{"name":"Good","base":"dark","tokens":{"bg":"#000000"}}"##,
        )
        .unwrap();
        // A valid theme padded past the cap: only the size makes it unsafe.
        let mut big = br##"{"name":"Big","base":"dark","tokens":{"bg":"#111111"}}"##.to_vec();
        big.resize(300 * 1024, b' ');
        std::fs::write(d.own.join("big.json"), big).unwrap();
        let fifo = d.own.join("pipe.json");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());

        // A FIFO read would block forever: run on a thread with a deadline.
        let (tx, rx) = std::sync::mpsc::channel();
        let dd = d.clone();
        std::thread::spawn(move || {
            let slugs: Vec<String> = list(&dd).into_iter().map(|e| e.slug).collect();
            let big = load("big", &dd).slug;
            let pipe = load("pipe", &dd).slug;
            let good = load("good", &dd).name;
            let _ = tx.send((slugs, big, pipe, good));
        });
        let (slugs, big, pipe, good) = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("listing a themes folder with a FIFO must not block");
        assert!(slugs.contains(&"good".to_string()), "{slugs:?}");
        assert!(!slugs.contains(&"big".to_string()), "{slugs:?}");
        assert!(!slugs.contains(&"pipe".to_string()), "{slugs:?}");
        assert_eq!(&slugs[..4], &builtin::BUILTIN_SLUGS);
        assert_eq!(big, "kimbo-dark");
        assert_eq!(pipe, "kimbo-dark");
        assert_eq!(good, "Good");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn a_user_file_shadows_a_classic_and_keeps_its_place() {
        let tmp = temp("shadow");
        let d = dirs(&tmp);
        std::fs::create_dir_all(&d.own).unwrap();
        std::fs::write(
            d.own.join("kimbo-classic-dark.json"),
            r##"{"name":"Mine","base":"dark","tokens":{"bg":"#000000"}}"##,
        )
        .unwrap();
        assert!(matches!(
            load("kimbo-classic-dark", &d).origin,
            Origin::Own(_)
        ));
        let entries = list(&d);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[2].slug, "kimbo-classic-dark");
        assert_eq!(entries[2].name, "Mine");
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
