//! The look token model: colours, tokens, both theme file formats and the
//! rule that turns a sparse theme into a full token set. Pure Rust, no UI.

pub mod color;
#[cfg(test)]
mod contract;
pub mod derive;
pub mod format;
pub mod settings;
pub mod store;
pub mod tokens;

pub use color::{contrast, from_oklab, mix, oklab_distance, to_oklab, Color, Oklab};
pub use derive::{
    base_tokens, derive_rule, infer_base, resolve, SURFACE_STEPS_DARK, SURFACE_STEPS_LIGHT,
    TEXT_STEPS_DARK, TEXT_STEPS_LIGHT,
};
pub use format::{
    parse, Format, ParseError, ParseWarning, SparseTheme, LEGACY_KEY_MAP, LEGACY_UNUSED_KEYS,
};
pub use settings::{
    own_config_with_theme, read_layered, Corner, LookSettings, MascotSettings, TerminalFont, GEIST,
    GEIST_MONO, JETBRAINS_MONO,
};
pub use store::{builtin, list, load, LookTheme, Origin, ThemeDirs, ThemeEntry, BUILTIN_SLUGS};
pub use tokens::{Base, TokenKey, Tokens};
