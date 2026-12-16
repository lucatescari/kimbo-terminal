//! Platform-specific window work that gpui does not cover.

#[cfg(target_os = "macos")]
mod command_keys;
#[cfg(target_os = "macos")]
mod macos;
/// The blur probe (`KIMBO_NEXT_BLUR_PROBE`), spike 1c.
#[cfg(target_os = "macos")]
pub mod scrim_probe;

#[cfg(target_os = "macos")]
pub use command_keys::end_composition_on_command_keys;

#[cfg(target_os = "macos")]
pub use macos::{apply_vibrancy, Material};

/// Shows AppKit's standard About panel (name, version and icon from the
/// bundle), as today's Kimbo > About does. Does nothing off the main
/// thread (gpui's test platform runs tests on worker threads) and on other
/// platforms.
pub fn show_about_panel() {
    #[cfg(target_os = "macos")]
    macos::show_about_panel();
}

/// `-[NSApplication isActive]`: whether the app is the active app. False
/// off the main thread and on other platforms.
pub fn app_is_active() -> bool {
    #[cfg(target_os = "macos")]
    return macos::app_is_active();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Whether the key being handled is a repeat of a key held down. A close
/// action ignores repeats, so holding ⌘W a moment closes one pane, not
/// one per repeat and then the tab. False off the main thread (gpui's
/// test platform) and on other platforms.
pub fn key_is_held() -> bool {
    #[cfg(target_os = "macos")]
    return macos::key_is_held();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Plays `wav` (a WAV file's bytes) through AppKit's `NSSound`, which
/// returns at once and plays in the background. Does nothing off the main
/// thread (gpui's test platform) and on other platforms.
pub fn play_wav(wav: Vec<u8>) {
    #[cfg(target_os = "macos")]
    macos::play_wav(wav);
    #[cfg(not(target_os = "macos"))]
    drop(wav);
}

/// Plays the user's macOS alert sound once (`NSBeep`), without blocking.
/// Does nothing off the main thread (gpui's test platform) and on other
/// platforms.
pub fn alert_sound() {
    #[cfg(target_os = "macos")]
    macos::alert_sound();
}
