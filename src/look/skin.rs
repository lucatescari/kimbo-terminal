//! Kimbo's skins: how the mascot looks. Each skin has an id (saved in the
//! `kimboSkin` pref), a display name and one picture per expression.
//!
//! Adding a skin is its three PNGs (any size: the mascot contains them
//! in its box) under `assets/mascot/`, their lines in
//! `look::icons`' asset list, and one entry in [`SKINS`].

use std::sync::Mutex;

/// One of the three expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    /// `kimbo_normal.png`: idle, sleepy, focused and sad.
    Normal,
    /// `kimbo_happy.png`: happy, love and excited.
    Happy,
    /// `kimbo_surprised.png`: wave and curious.
    Surprised,
}

impl Picture {
    pub const ALL: [Picture; 3] = [Picture::Normal, Picture::Happy, Picture::Surprised];

    /// The asset path [`super::KimboAssets`] serves it at, in the Classic skin.
    pub fn path(self) -> &'static str {
        skin(DEFAULT_SKIN).path(self)
    }
}

/// A skin: its id, its name in the picker and its pictures.
#[derive(Debug, PartialEq, Eq)]
pub struct Skin {
    pub id: &'static str,
    pub name: &'static str,
    /// The asset paths of its normal, happy and surprised pictures.
    pub pictures: [&'static str; 3],
}

impl Skin {
    /// The asset path of its `picture`.
    pub fn path(&self, picture: Picture) -> &'static str {
        self.pictures[picture as usize]
    }
}

/// The skin a missing or unknown id falls back to.
pub use kimbo_core::settings::DEFAULT_SKIN;

/// Every skin, in the picker's order.
pub const SKINS: &[Skin] = &[Skin {
    id: "classic",
    name: "Classic",
    pictures: [
        "mascot/kimbo_normal.png",
        "mascot/kimbo_happy.png",
        "mascot/kimbo_surprised.png",
    ],
}];

/// Skins added at run time (test seam: a second skin made of the bundled
/// pictures, to watch a switch; the app adds none).
static EXTRA: Mutex<Vec<&'static Skin>> = Mutex::new(Vec::new());

/// Every skin, [`SKINS`] then the added ones, in the picker's order.
pub fn all() -> Vec<&'static Skin> {
    let extra = EXTRA.lock().map(|e| e.clone()).unwrap_or_default();
    SKINS.iter().chain(extra).collect()
}

/// Adds `skin` after the others unless its id is taken (test seam).
#[doc(hidden)]
pub fn register(skin: &'static Skin) {
    if all().iter().any(|s| s.id == skin.id) {
        return;
    }
    if let Ok(mut extra) = EXTRA.lock() {
        extra.push(skin);
    }
}

/// The index in [`all`] of `id`; an unknown id is the default skin's.
pub fn index_of(id: &str) -> usize {
    let all = all();
    all.iter()
        .position(|s| s.id == id)
        .or_else(|| all.iter().position(|s| s.id == DEFAULT_SKIN))
        .unwrap_or(0)
}

/// The skin at `index` in [`all`] (the default skin past the end).
pub fn at(index: usize) -> &'static Skin {
    all()
        .get(index)
        .copied()
        .unwrap_or_else(|| skin(DEFAULT_SKIN))
}

/// The skin `id` names; an unknown id is the default skin.
pub fn skin(id: &str) -> &'static Skin {
    let all = all();
    all.iter()
        .find(|s| s.id == id)
        .or_else(|| all.iter().find(|s| s.id == DEFAULT_SKIN))
        .copied()
        .unwrap_or(&SKINS[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::KimboAssets;
    use gpui::AssetSource as _;

    #[test]
    fn the_default_is_classic() {
        assert_eq!(DEFAULT_SKIN, "classic");
        assert_eq!(skin(DEFAULT_SKIN).name, "Classic");
        assert_eq!(
            skin("classic").path(Picture::Normal),
            "mascot/kimbo_normal.png"
        );
    }

    #[test]
    fn an_unknown_id_falls_back_to_classic() {
        assert_eq!(skin("no-such-skin").id, "classic");
        assert_eq!(skin("").id, "classic");
        assert_eq!(index_of("Classic"), index_of("classic"), "ids are exact");
    }

    #[test]
    fn every_skin_is_bundled_with_unique_ids() {
        for (i, s) in SKINS.iter().enumerate() {
            assert!(SKINS[..i].iter().all(|o| o.id != s.id), "{} twice", s.id);
            for p in Picture::ALL {
                let bytes = KimboAssets.load(s.path(p)).unwrap();
                assert!(bytes.is_some(), "{} {:?} is bundled", s.id, p);
            }
        }
    }
}
