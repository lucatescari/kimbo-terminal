//! Which themes ship with Kimbo.

/// Kimbo's built-ins, in the grid's order.
pub const BUILTIN_SLUGS: [&str; 4] = [
    "kimbo-dark",
    "kimbo-light",
    "kimbo-classic-dark",
    "kimbo-classic-light",
];

/// `slug` names a built-in theme: it cannot be imported over or removed.
pub fn is_builtin(slug: &str) -> bool {
    BUILTIN_SLUGS.contains(&slug)
}
