//! The icons of the design (24 x 24 viewBox drawn at 16 px, stroke 1.5,
//! round caps and joins) and the asset source that serves them to gpui's
//! `svg()` element, with the mascot's three PNGs
//! ([`crate::mascot::sprite`]). Every file is compiled into the binary, so
//! the app bundle carries no asset files.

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
    /// Lucide `info`, `circle-check`, `circle-alert` and `shield-alert`:
    /// the toasts' icons (see THIRD_PARTY_NOTICES.md).
    Info,
    CircleCheck,
    CircleAlert,
    ShieldAlert,
    SlidersVertical,
    Layers,
    KimboTerminal,
    Spark,
    Code,
    InfoCircle,
    ChevronDown,
    ChevronUp,
    ArrowUp,
    ArrowDown,
    /// The theme card's uninstall X (smaller than [`Icon::Close`]).
    Remove,
}

impl Icon {
    pub const ALL: [Icon; 31] = [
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
        Icon::CircleCheck,
        Icon::CircleAlert,
        Icon::ShieldAlert,
        Icon::SlidersVertical,
        Icon::Layers,
        Icon::KimboTerminal,
        Icon::Spark,
        Icon::Code,
        Icon::InfoCircle,
        Icon::ChevronDown,
        Icon::ChevronUp,
        Icon::ArrowUp,
        Icon::ArrowDown,
        Icon::Remove,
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
            Icon::CircleCheck => "icons/circle-check.svg",
            Icon::CircleAlert => "icons/circle-alert.svg",
            Icon::ShieldAlert => "icons/shield-alert.svg",
            Icon::SlidersVertical => "icons/sliders-vertical.svg",
            Icon::Layers => "icons/layers.svg",
            Icon::KimboTerminal => "icons/smile-terminal.svg",
            Icon::Spark => "icons/claude.svg",
            Icon::Code => "icons/code.svg",
            Icon::InfoCircle => "icons/info-circle.svg",
            Icon::ChevronDown => "icons/chevron-down.svg",
            Icon::ChevronUp => "icons/chevron-up.svg",
            Icon::ArrowUp => "icons/arrow-up.svg",
            Icon::ArrowDown => "icons/arrow-down.svg",
            Icon::Remove => "icons/remove.svg",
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

macro_rules! mascot {
    ($name:literal) => {
        (
            concat!("mascot/", $name),
            include_bytes!(concat!("../../assets/mascot/", $name)) as &[u8],
        )
    };
}

/// The app icon (today's `src-ui/public/app-icon.png`, 256 x 256): where
/// Kimbo the app is meant, as in the About page and the welcome popup.
pub const APP_ICON: &str = "app-icon.png";

/// Every bundled asset: its path and its bytes.
const ASSETS: [(&str, &[u8]); 36] = [
    (
        APP_ICON,
        include_bytes!("../../assets/app-icon.png") as &[u8],
    ),
    mascot!("kimbo_normal.png"),
    mascot!("kimbo_happy.png"),
    mascot!("kimbo_surprised.png"),
    asset!("remove.svg"),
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
    asset!("arrow-up.svg"),
    asset!("arrow-down.svg"),
    asset!("dot.svg"),
    asset!("check.svg"),
    asset!("info.svg"),
    asset!("circle-check.svg"),
    asset!("circle-alert.svg"),
    asset!("shield-alert.svg"),
    asset!("sliders-vertical.svg"),
    asset!("layers.svg"),
    asset!("smile-terminal.svg"),
    asset!("claude.svg"),
    asset!("code.svg"),
    asset!("info-circle.svg"),
    asset!("chevron-down.svg"),
    asset!("chevron-up.svg"),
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
        assert_eq!(Icon::ALL.len(), 31);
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
        assert_eq!(KimboAssets.list("icons/").unwrap().len(), 32);
        assert_eq!(KimboAssets.list("mascot/").unwrap().len(), 3);
        let icon = KimboAssets
            .load(APP_ICON)
            .unwrap()
            .expect("the app icon is bundled");
        assert_eq!(&icon[1..4], b"PNG");
        let mut paths: Vec<_> = Icon::ALL.iter().map(|i| i.path()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), Icon::ALL.len(), "every icon has its own file");
    }
}
