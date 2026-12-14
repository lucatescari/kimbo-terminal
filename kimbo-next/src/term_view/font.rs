//! The terminal font and its cell metrics.
//!
//! The family is `FontConfig::family` when the text system has it, else
//! [`FALLBACK_FAMILY`]. A cell is as wide as the advance of `"M"` and as
//! tall as `size * line_height`, rounded to whole device pixels so rows sit
//! on the pixel grid at any scale factor.

use gpui::{px, Font, FontFeatures, FontStyle, FontWeight, Pixels, SharedString, Size, TextSystem};
use kimbo_config::config::FontConfig;

/// The family used when the configured one is not installed. Every macOS
/// has it.
pub const FALLBACK_FAMILY: &str = "Menlo";

/// The family to draw with: `wanted` when `available` lists it, else
/// [`FALLBACK_FAMILY`].
pub fn choose_family(available: &[String], wanted: &str) -> SharedString {
    if !wanted.is_empty() && available.iter().any(|name| name == wanted) {
        SharedString::from(wanted.to_string())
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

/// The font for a cell. Ligatures are off: a terminal draws one glyph per
/// cell, and a ligature would join cells.
pub fn cell_font(family: &SharedString, bold: bool, italic: bool) -> Font {
    Font {
        family: family.clone(),
        features: FontFeatures::disable_ligatures(),
        fallbacks: None,
        weight: if bold {
            FontWeight::BOLD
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
    pub fn measure(text_system: &TextSystem, font: &FontConfig, scale: f32) -> Self {
        let family = choose_family(&text_system.all_font_names(), &font.family);
        let size = if font.size.is_finite() && font.size > 0.0 {
            font.size as f32
        } else {
            FontConfig::default().size as f32
        };
        let line_height = if font.line_height.is_finite() && font.line_height > 0.0 {
            font.line_height as f32
        } else {
            1.0
        };
        let font_size = px(size);
        let font_id = text_system.resolve_font(&cell_font(&family, false, false));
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

    /// The cell size in whole logical pixels, for the engine's size reports
    /// (CSI 14 t and friends).
    pub fn cell_px(&self) -> (u16, u16) {
        let w = f32::from(self.cell_width)
            .round()
            .clamp(1.0, f32::from(u16::MAX));
        let h = f32::from(self.cell_height)
            .round()
            .clamp(1.0, f32::from(u16::MAX));
        (w as u16, h as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_falls_back_to_menlo() {
        let installed = vec!["Menlo".to_string(), "SF Mono".to_string()];
        assert_eq!(choose_family(&installed, "SF Mono").as_ref(), "SF Mono");
        assert_eq!(choose_family(&installed, "Not A Font").as_ref(), "Menlo");
        assert_eq!(choose_family(&installed, "").as_ref(), "Menlo");
        assert_eq!(choose_family(&[], "SF Mono").as_ref(), "Menlo");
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
