//! The icons of the design (24 x 24 viewBox drawn at 16 px, stroke 1.5,
//! round caps and joins) and the asset source that serves them to gpui's
//! `svg()` element. The SVG files are compiled into the binary.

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
    SplitDown,
    ChevronRight,
    ChevronLeft,
    Sliders,
    Theme,
    Type,
    Keyboard,
    Folder,
    Terminal,
    Copy,
    Check,
    Info,
    Alert,
}

impl Icon {
    pub const ALL: [Icon; 18] = [
        Icon::Split,
        Icon::Settings,
        Icon::Close,
        Icon::Plus,
        Icon::Search,
        Icon::SplitDown,
        Icon::ChevronRight,
        Icon::ChevronLeft,
        Icon::Sliders,
        Icon::Theme,
        Icon::Type,
        Icon::Keyboard,
        Icon::Folder,
        Icon::Terminal,
        Icon::Copy,
        Icon::Check,
        Icon::Info,
        Icon::Alert,
    ];

    /// The asset path [`KimboAssets`] serves it at.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Split => "icons/split.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Close => "icons/close.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::Search => "icons/search.svg",
            Icon::SplitDown => "icons/split-down.svg",
            Icon::ChevronRight => "icons/chevron-right.svg",
            Icon::ChevronLeft => "icons/chevron-left.svg",
            Icon::Sliders => "icons/sliders.svg",
            Icon::Theme => "icons/theme.svg",
            Icon::Type => "icons/type.svg",
            Icon::Keyboard => "icons/keyboard.svg",
            Icon::Folder => "icons/folder.svg",
            Icon::Terminal => "icons/terminal.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::Check => "icons/check.svg",
            Icon::Info => "icons/info.svg",
            Icon::Alert => "icons/alert.svg",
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
const ASSETS: [(&str, &[u8]); 19] = [
    asset!("split.svg"),
    asset!("settings.svg"),
    asset!("close.svg"),
    asset!("plus.svg"),
    asset!("search.svg"),
    asset!("split-down.svg"),
    asset!("chevron-right.svg"),
    asset!("chevron-left.svg"),
    asset!("sliders.svg"),
    asset!("theme.svg"),
    asset!("type.svg"),
    asset!("keyboard.svg"),
    asset!("folder.svg"),
    asset!("terminal.svg"),
    asset!("copy.svg"),
    asset!("dot.svg"),
    asset!("check.svg"),
    asset!("info.svg"),
    asset!("alert.svg"),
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
        assert_eq!(Icon::ALL.len(), 18);
        for icon in Icon::ALL {
            let bytes = KimboAssets
                .load(icon.path())
                .unwrap()
                .unwrap_or_else(|| panic!("{icon:?} is not bundled"));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains(r#"viewBox="0 0 24 24""#), "{icon:?}");
            assert!(text.contains(r#"stroke-width="1.5""#), "{icon:?}");
            assert!(text.contains(r#"stroke-linecap="round""#), "{icon:?}");
            assert!(text.contains(r#"stroke-linejoin="round""#), "{icon:?}");
        }
        assert!(KimboAssets.load("icons/missing.svg").unwrap().is_none());
        assert_eq!(KimboAssets.list("icons/").unwrap().len(), 19);
        let mut paths: Vec<_> = Icon::ALL.iter().map(|i| i.path()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), Icon::ALL.len(), "every icon has its own file");
    }
}
