//! The terminal font and its cell metrics.
//!
//! The family is `TerminalFont::family` when the text system has it, else
//! [`FALLBACK_FAMILY`]. A cell is as wide as the advance of `"M"` and as
//! tall as `size * line_height`, rounded to whole device pixels so rows sit
//! on the pixel grid at any scale factor.

use gpui::{px, Font, FontFeatures, FontStyle, FontWeight, Pixels, SharedString, Size, TextSystem};
use kimbo_config::look::{TerminalFont, GEIST_MONO, JETBRAINS_MONO};

use crate::look::fonts::JETBRAINS_NERD_FAMILY;

/// The family used when the configured one is not installed. Kimbo bundles
/// it.
pub const FALLBACK_FAMILY: &str = GEIST_MONO;

/// The family to draw with: `wanted` when `available` lists it; the bundled
/// JetBrainsMono Nerd Font when `wanted` is `JetBrains Mono` and that is not
/// installed; else [`FALLBACK_FAMILY`].
pub fn choose_family(available: &[String], wanted: &str) -> SharedString {
    let has = |family: &str| available.iter().any(|name| name == family);
    if !wanted.is_empty() && has(wanted) {
        SharedString::from(wanted.to_string())
    } else if wanted == JETBRAINS_MONO && has(JETBRAINS_NERD_FAMILY) {
        SharedString::from(JETBRAINS_NERD_FAMILY)
    } else {
        SharedString::from(FALLBACK_FAMILY)
    }
}

/// `size * line_height` in logical pixels, rounded to whole device pixels
/// at `scale`, and never smaller than one device pixel.
pub fn cell_height(size: f32, line_height: f32, scale: f32) -> f32 {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    ((size * line_height * scale).round().max(1.0)) / scale
}

/// Ligatures off: contextual alternates (`calt`) and standard ligatures
/// (`liga`). gpui's `FontFeatures::disable_ligatures` turns off only
/// `calt`, and Geist Mono joins `->` and `--` through `liga`.
pub fn no_ligatures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![
        ("calt".into(), 0),
        ("liga".into(), 0),
    ]))
}

/// The font for a cell. With `ligatures` the font's own features apply
/// (`calt` and `liga` on, as `FontFeatures::default()`): a style run is
/// shaped as one line, so a ligature glyph spans its cells, and the row
/// cache keeps every glyph on its cell. Without, [`no_ligatures`].
pub fn cell_font(family: &SharedString, bold: bool, italic: bool, ligatures: bool) -> Font {
    Font {
        family: family.clone(),
        features: if ligatures {
            FontFeatures::default()
        } else {
            no_ligatures()
        },
        fallbacks: None,
        weight: if bold {
            // Geist Mono ships SemiBold, not Bold.
            if family.as_ref() == GEIST_MONO {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::BOLD
            }
        } else {
            FontWeight::NORMAL
        },
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    }
}

/// The font and cell size a terminal view draws with.
#[derive(Clone, Debug, PartialEq)]
pub struct CellMetrics {
    pub family: SharedString,
    pub font_size: Pixels,
    pub cell_width: Pixels,
    pub cell_height: Pixels,
    /// The scale factor `cell_height` was rounded for.
    pub scale: f32,
}

impl CellMetrics {
    /// Measures `font` with the text system at `scale`.
    ///
    /// `families` is the installed list ([`crate::look::fonts::installed_families`]),
    /// read once instead of on every measure.
    pub fn measure(
        text_system: &TextSystem,
        families: &[String],
        font: &TerminalFont,
        scale: f32,
    ) -> Self {
        let family = choose_family(families, &font.family);
        let size = if font.size.is_finite() && font.size > 0.0 {
            font.size
        } else {
            TerminalFont::default().size
        };
        let line_height = if font.line_height.is_finite() && font.line_height > 0.0 {
            font.line_height
        } else {
            1.0
        };
        let font_size = px(size);
        let font_id = text_system.resolve_font(&cell_font(&family, false, false, false));
        let cell_width = match text_system.advance(font_id, font_size, 'M') {
            Ok(advance) if advance.width > px(0.0) => advance.width,
            // A font without "M" (or a text system that measures nothing):
            // the usual monospace ratio.
            _ => px(size * 0.6),
        };
        CellMetrics {
            family,
            font_size,
            cell_width,
            cell_height: px(cell_height(size, line_height, scale)),
            scale,
        }
    }

    pub fn cell_size(&self) -> Size<Pixels> {
        Size {
            width: self.cell_width,
            height: self.cell_height,
        }
    }

    /// The cell size in whole device pixels, for the engine's size reports
    /// (CSI 14 t and friends), pixel mouse reports (mode 1016) and image
    /// sizes. Device pixels, as Ghostty and kitty report them: on a 2x
    /// screen a cell 8 x 17 points wide is 16 x 34. Programs then size
    /// images to the screen's real resolution.
    pub fn cell_px(&self) -> (u16, u16) {
        let device = |logical: Pixels| {
            (f32::from(logical) * self.scale)
                .round()
                .clamp(1.0, f32::from(u16::MAX)) as u16
        };
        (device(self.cell_width), device(self.cell_height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_falls_back_to_geist_mono() {
        let installed = vec!["Geist Mono".to_string(), "SF Mono".to_string()];
        assert_eq!(choose_family(&installed, "SF Mono").as_ref(), "SF Mono");
        assert_eq!(
            choose_family(&installed, "Not A Font").as_ref(),
            "Geist Mono"
        );
        assert_eq!(choose_family(&installed, "").as_ref(), "Geist Mono");
        assert_eq!(choose_family(&[], "SF Mono").as_ref(), "Geist Mono");
    }

    #[test]
    fn jetbrains_mono_maps_to_bundled_nerd_font() {
        let without = vec!["Geist Mono".to_string(), JETBRAINS_NERD_FAMILY.to_string()];
        assert_eq!(
            choose_family(&without, "JetBrains Mono").as_ref(),
            JETBRAINS_NERD_FAMILY
        );
        let with = vec![
            "Geist Mono".to_string(),
            "JetBrains Mono".to_string(),
            JETBRAINS_NERD_FAMILY.to_string(),
        ];
        assert_eq!(
            choose_family(&with, "JetBrains Mono").as_ref(),
            "JetBrains Mono"
        );
    }

    #[test]
    fn bold_is_semibold_for_geist_mono_only() {
        let geist = SharedString::from("Geist Mono");
        let menlo = SharedString::from("Menlo");
        assert_eq!(
            cell_font(&geist, true, false, false).weight,
            FontWeight::SEMIBOLD
        );
        assert_eq!(
            cell_font(&menlo, true, false, false).weight,
            FontWeight::BOLD
        );
        assert_eq!(
            cell_font(&geist, false, false, false).weight,
            FontWeight::NORMAL
        );
    }

    #[test]
    fn cell_px_is_in_device_pixels() {
        let metrics = |width: f32, height: f32, scale: f32| CellMetrics {
            family: "Geist Mono".into(),
            font_size: px(14.0),
            cell_width: px(width),
            cell_height: px(height),
            scale,
        };
        // A 2x screen: 8.4 x 17 points are 16.8 (17) x 34 device pixels.
        assert_eq!(metrics(8.4, 17.0, 2.0).cell_px(), (17, 34));
        // A 1x screen: points and pixels are the same.
        assert_eq!(metrics(8.4, 17.0, 1.0).cell_px(), (8, 17));
        // Never zero.
        assert_eq!(metrics(0.1, 0.1, 1.0).cell_px(), (1, 1));
    }

    #[test]
    fn cell_height_for_geist_default() {
        assert_eq!(cell_height(12.5, 1.6, 2.0), 20.0);
    }

    #[test]
    fn cell_height_rounds_to_device_pixels() {
        // 14 * 1.2 = 16.8: 33.6 device px at 2x rounds to 34, so 17.0.
        assert_eq!(cell_height(14.0, 1.2, 2.0), 17.0);
        // At 1x 16.8 rounds to 17.
        assert_eq!(cell_height(14.0, 1.2, 1.0), 17.0);
        // 13 * 1.2 = 15.6: 31.2 at 2x rounds to 31, so 15.5.
        assert_eq!(cell_height(13.0, 1.2, 2.0), 15.5);
        // Never zero.
        assert_eq!(cell_height(0.01, 1.0, 2.0), 0.5);
    }
}
