//! The themes Kimbo Next ships and how they are found. The built-ins are
//! kimbo-config's two plus the ported classic pair; lookup keeps the 1c
//! order (own themes, today's themes, built-ins, Kimbo Dark).

pub mod builtin;
pub mod library;
pub mod preview;

use kimbo_config::look::{LookTheme, ThemeDirs, ThemeEntry};

/// The theme for `slug`, in the 1c order: own themes, today's themes, the
/// built-ins (Kimbo Next's four), else Kimbo Dark. kimbo-config's loader
/// knows only its own two built-ins, so a slug it answers with Kimbo Dark
/// for is tried against the classic pair here.
pub fn load(slug: &str, dirs: &ThemeDirs) -> LookTheme {
    let found = kimbo_config::look::load(slug, dirs);
    if found.slug != slug {
        if let Some(t) = builtin::builtin(slug) {
            return t;
        }
    }
    found
}

/// [`kimbo_config::look::list`] with the classic pair after Kimbo Light. A
/// user file that shadows a classic slug takes the classic's place, as it
/// does for the first two.
pub fn list(dirs: &ThemeDirs) -> Vec<ThemeEntry> {
    let mut entries = kimbo_config::look::list(dirs);
    let classics = &builtin::BUILTIN_SLUGS[2..];
    entries.retain(|e| !classics.contains(&e.slug.as_str()));
    let at = 2.min(entries.len());
    let classic = classics.iter().map(|slug| {
        let t = load(slug, dirs);
        ThemeEntry {
            slug: t.slug,
            name: t.name,
            base: t.base,
            origin: t.origin,
        }
    });
    entries.splice(at..at, classic);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::look::Origin;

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
