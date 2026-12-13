//! Platform-specific window work that gpui does not cover.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{apply_vibrancy, Material};
