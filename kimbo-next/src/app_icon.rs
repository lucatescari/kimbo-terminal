//! The Dock icon setting (Settings > Appearance > App icon).
//!
//! The bundle's icon follows the Mac's appearance on its own: macOS 26 and
//! later read the light and dark artwork from `Assets.car`
//! (`scripts/bundle-app.sh`). Automatic leaves it at that. Light and Dark
//! set `NSApplication.applicationIconImage` to that artwork while Kimbo
//! Next runs; the bundle on disk is never changed (changing it would break
//! the code signature).

use gpui::{App, Global};

use crate::settings::model::AppIcon;

/// The Light artwork, shaped and with macOS's margins, as the Dock draws
/// it (`scripts/make-app-icon.sh` renders it from the bundle's icon).
#[cfg(not(feature = "crossover"))]
pub const DOCK_LIGHT: &[u8] = include_bytes!("../assets/app-icon/dock-light.png");
/// The Dark artwork, likewise.
#[cfg(not(feature = "crossover"))]
pub const DOCK_DARK: &[u8] = include_bytes!("../assets/app-icon/dock-dark.png");
/// The crossover build ("Kimbo") shows today's Kimbo icon, never the NEXT
/// band (`scripts/make-app-icon.sh --kimbo`).
#[cfg(feature = "crossover")]
pub const DOCK_LIGHT: &[u8] = include_bytes!("../assets/app-icon/kimbo-dock-light.png");
/// The Dark artwork, likewise.
#[cfg(feature = "crossover")]
pub const DOCK_DARK: &[u8] = include_bytes!("../assets/app-icon/kimbo-dock-dark.png");

/// The picture the running app's icon is set to: `None` hands the icon
/// back to macOS (the bundle's, which follows the appearance).
pub fn picture(icon: AppIcon) -> Option<&'static [u8]> {
    match icon {
        AppIcon::Automatic => None,
        AppIcon::Light => Some(DOCK_LIGHT),
        AppIcon::Dark => Some(DOCK_DARK),
    }
}

/// Where the choice goes instead of AppKit: a test seam. Installed, every
/// icon the app sets is handed to it and AppKit is not called.
pub struct IconSeam(pub Box<dyn Fn(AppIcon)>);

impl Global for IconSeam {}

/// Sends every icon change to `seam` instead of AppKit (tests).
pub fn set_seam(cx: &mut App, seam: impl Fn(AppIcon) + 'static) {
    cx.set_global(IconSeam(Box::new(seam)));
}

/// At launch: Light or Dark sets the running app's icon; Automatic does
/// nothing at all, so macOS shows the bundle's icon as it picks it.
pub(crate) fn apply_at_launch(icon: AppIcon, cx: &App) {
    if icon != AppIcon::Automatic {
        set(icon, cx);
    }
}

/// On a change: sets the running app's icon (Automatic hands it back to
/// macOS).
pub(crate) fn set(icon: AppIcon, cx: &App) {
    if let Some(seam) = cx.try_global::<IconSeam>() {
        (seam.0)(icon);
        return;
    }
    crate::platform::set_app_icon(picture(icon));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both pictures are 1024 x 1024 PNGs on macOS's grid (a clear margin
    /// round the shape), Light on a light tile and Dark on a dark one;
    /// Automatic sets none.
    #[test]
    fn each_choice_has_its_picture() {
        assert_eq!(picture(AppIcon::Automatic), None);
        for (icon, light_tile) in [(AppIcon::Light, true), (AppIcon::Dark, false)] {
            let png = picture(icon).expect("a picture");
            let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
                .expect("a PNG")
                .to_rgba8();
            assert_eq!(img.dimensions(), (1024, 1024), "{icon:?}");
            assert_eq!(img.get_pixel(20, 20)[3], 0, "{icon:?}: clear margin");
            // The tile above the window, inside the shape.
            let tile = img.get_pixel(512, 160);
            assert_eq!(tile[3], 255, "{icon:?}: the tile is opaque");
            let lum = (u32::from(tile[0]) + u32::from(tile[1]) + u32::from(tile[2])) / 3;
            assert_eq!(lum > 128, light_tile, "{icon:?}: tile {tile:?}");
        }
    }
}
