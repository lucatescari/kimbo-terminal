//! The reader's text size (⌘+, ⌘- and ⌘0 while it has the keys). Every
//! reader shares it, until the app quits.

use gpui::{px, App, Global, Pixels};

const STEP: f32 = 0.1;
const SMALLEST: f32 = 0.7;
const LARGEST: f32 = 2.0;

/// How much larger than designed the text is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TextSize(f32);

impl Default for TextSize {
    fn default() -> Self {
        Self(1.0)
    }
}

impl Global for TextSize {}

impl TextSize {
    pub(super) fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    pub(super) fn larger(self) -> Self {
        Self((self.0 + STEP).min(LARGEST))
    }

    pub(super) fn smaller(self) -> Self {
        Self((self.0 - STEP).max(SMALLEST))
    }

    /// `length` as designed, at this size.
    pub(super) fn px(self, length: f32) -> Pixels {
        px(length * self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_readable() {
        let many = |step: fn(TextSize) -> TextSize| {
            (0..50).fold(TextSize::default(), |size, _| step(size))
        };
        assert_eq!(many(TextSize::larger).px(10.0), px(20.0));
        assert_eq!(many(TextSize::smaller).px(10.0), px(7.0));
    }
}
