//! The one conversion between the rows a view shows and the engine's rows.
//!
//! Screen row `r` (0 at the top of the view) shows engine row
//! `r - offset`, numbered as in [`crate::engine::TerminalEngine::read_row`]:
//! 0 is the top of the program's screen, negative rows are history.

use std::ops::RangeInclusive;

/// `rows` screen rows, scrolled `offset` rows back into history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Viewport {
    pub rows: u16,
    pub offset: usize,
}

impl Viewport {
    pub(crate) fn new(rows: u16, offset: usize) -> Self {
        Self { rows, offset }
    }

    fn offset(self) -> isize {
        isize::try_from(self.offset).unwrap_or(isize::MAX)
    }

    /// The engine row shown at screen row `screen`.
    pub(crate) fn engine_row(self, screen: usize) -> isize {
        isize::try_from(screen)
            .unwrap_or(isize::MAX)
            .saturating_sub(self.offset())
    }

    /// The screen row engine row `y` is shown on; `None` off screen.
    pub(crate) fn screen_row(self, y: isize) -> Option<usize> {
        let screen = usize::try_from(y.checked_add(self.offset())?).ok()?;
        (screen < usize::from(self.rows)).then_some(screen)
    }

    /// The engine rows on screen, top first. Empty for a view of no rows.
    pub(crate) fn engine_rows(self) -> RangeInclusive<isize> {
        let top = -self.offset();
        top..=top + self.rows as isize - 1
    }
}

#[cfg(test)]
mod tests {
    use super::Viewport;

    #[test]
    fn at_the_bottom_screen_and_engine_rows_agree() {
        let v = Viewport::new(24, 0);
        assert_eq!(v.engine_row(0), 0);
        assert_eq!(v.engine_row(23), 23);
        assert_eq!(v.screen_row(5), Some(5));
        assert_eq!(v.screen_row(24), None);
        assert_eq!(v.screen_row(-1), None);
        assert_eq!(v.engine_rows(), 0..=23);
    }

    #[test]
    fn scrolled_back_the_top_rows_are_history() {
        let v = Viewport::new(24, 10);
        assert_eq!(v.engine_row(0), -10);
        assert_eq!(v.engine_row(23), 13);
        assert_eq!(v.screen_row(-10), Some(0));
        assert_eq!(v.screen_row(-11), None);
        assert_eq!(v.screen_row(13), Some(23));
        assert_eq!(v.screen_row(14), None);
        assert_eq!(v.engine_rows(), -10..=13);
    }

    #[test]
    fn no_rows_shows_nothing() {
        let v = Viewport::new(0, 3);
        assert!(v.engine_rows().is_empty());
        assert_eq!(v.screen_row(-3), None);
    }
}
