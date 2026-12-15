//! The fonts Kimbo ships. They are compiled into the binary and registered
//! with gpui's text system at start, so the look does not depend on what the
//! Mac has installed.

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{App, Global};

/// The Nerd Font symbols-only face: the fallback for Private Use Area glyphs
/// (prompt icons, powerline) when the terminal family does not carry them.
pub const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";
/// JetBrains Mono patched with Nerd Font glyphs, the bundled stand-in for a
/// saved `JetBrains Mono` that is not installed.
pub const JETBRAINS_NERD_FAMILY: &str = "JetBrainsMono Nerd Font Mono";

macro_rules! font {
    ($name:literal) => {
        Cow::Borrowed(&include_bytes!(concat!("../../assets/fonts/", $name))[..])
    };
}

fn bundled() -> Vec<Cow<'static, [u8]>> {
    vec![
        font!("Geist-Regular.ttf"),
        font!("Geist-Medium.ttf"),
        font!("Geist-SemiBold.ttf"),
        font!("GeistMono-Regular.ttf"),
        font!("GeistMono-Medium.ttf"),
        font!("GeistMono-SemiBold.ttf"),
        font!("GeistMono-Italic.ttf"),
        font!("GeistMono-SemiBoldItalic.ttf"),
        font!("JetBrainsMonoNerdFontMono-Regular.ttf"),
        font!("SymbolsNerdFontMono-Regular.ttf"),
    ]
}

/// The installed family names, read once after registration.
struct Installed(Arc<[String]>);

impl Global for Installed {}

/// Registers the bundled fonts. A second call does nothing.
pub fn register(cx: &mut App) {
    if cx.has_global::<Installed>() {
        return;
    }
    if let Err(error) = cx.text_system().add_fonts(bundled()) {
        log::error!("could not register the bundled fonts: {error}");
    }
    let names: Arc<[String]> = cx.text_system().all_font_names().into();
    cx.set_global(Installed(names));
}

/// Every family the text system lists, bundled ones included. Cached by
/// [`register`]; before it, read from the text system each call.
pub fn installed_families(cx: &App) -> Arc<[String]> {
    match cx.try_global::<Installed>() {
        Some(installed) => installed.0.clone(),
        None => cx.text_system().all_font_names().into(),
    }
}
