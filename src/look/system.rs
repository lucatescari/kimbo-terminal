//! Colours that are the same in every theme: macOS's own, and shadows.

use gpui::{hsla, rgb, rgba, Hsla, Rgba};

/// The red of the close button.
pub fn close_light() -> Rgba {
    rgb(0xff5f57)
}

/// The yellow of the minimize button.
pub fn minimize_light() -> Rgba {
    rgb(0xfebc2e)
}

/// The green of the zoom button.
pub fn zoom_light() -> Rgba {
    rgb(0x28c840)
}

/// The rim of a coloured window button.
pub fn light_rim() -> Rgba {
    rgba(0x00000033)
}

/// The glyph on a coloured window button.
pub fn light_glyph() -> Rgba {
    rgba(0x0000008c)
}

/// A black shadow of the given strength, 0 to 1.
pub fn shadow(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 0.0, alpha)
}
