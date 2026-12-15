//! The look token model: colours, tokens, both theme file formats and the
//! rule that turns a sparse theme into a full token set. Pure Rust, no UI.

pub mod color;
pub mod derive;
pub mod format;
pub mod tokens;

pub use color::{contrast, from_oklab, mix, oklab_distance, to_oklab, Color, Oklab};
pub use derive::{
    base_tokens, derive_rule, infer_base, resolve, SURFACE_STEPS_DARK, SURFACE_STEPS_LIGHT,
    TEXT_STEPS_DARK, TEXT_STEPS_LIGHT,
};
pub use format::{parse, Format, ParseWarning, SparseTheme, LEGACY_KEY_MAP, LEGACY_UNUSED_KEYS};
pub use tokens::{Base, TokenKey, Tokens};
