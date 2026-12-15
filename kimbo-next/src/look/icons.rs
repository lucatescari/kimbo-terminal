//! The icons of the design (16 px, stroke 1.5, round caps and joins) and
//! the asset source that serves them to gpui's `svg()` element. The SVG
//! files are compiled into the binary.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// An icon the chrome draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Split,
    Settings,
    Close,
    Plus,
    Search,
}

impl Icon {
    pub const ALL: [Icon; 5] = [
        Icon::Split,
        Icon::Settings,
        Icon::Close,
        Icon::Plus,
        Icon::Search,
    ];

    /// The asset path [`KimboAssets`] serves it at.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Split => "icons/split.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Close => "icons/close.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::Search => "icons/search.svg",
        }
    }
}

macro_rules! asset {
    ($name:literal) => {
        (
            concat!("icons/", $name),
            include_bytes!(concat!("../../assets/icons/", $name)) as &[u8],
        )
    };
}

/// Every bundled asset: its path and its bytes.
const ASSETS: [(&str, &[u8]); 6] = [
    asset!("split.svg"),
    asset!("settings.svg"),
    asset!("close.svg"),
    asset!("plus.svg"),
    asset!("search.svg"),
    asset!("dot.svg"),
];

/// Kimbo's bundled assets for gpui (`Application::with_assets`).
pub struct KimboAssets;

impl AssetSource for KimboAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ASSETS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_served() {
        for icon in Icon::ALL {
            let bytes = KimboAssets
                .load(icon.path())
                .unwrap()
                .unwrap_or_else(|| panic!("{icon:?} is not bundled"));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains(r#"viewBox="0 0 24 24""#), "{icon:?}");
            assert!(text.contains(r#"stroke-width="1.5""#), "{icon:?}");
        }
        assert!(KimboAssets.load("icons/missing.svg").unwrap().is_none());
        assert_eq!(KimboAssets.list("icons/").unwrap().len(), 6);
    }
}
