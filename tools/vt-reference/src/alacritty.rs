//! alacritty_terminal, the third engine in the benchmarks. Not part of the
//! differential comparison: Ghostty is the reference for correctness.

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

/// An alacritty terminal and its parser.
pub struct AlacrittyTerminal {
    term: Term<VoidListener>,
    parser: Processor<StdSyncHandler>,
}

impl AlacrittyTerminal {
    /// A terminal of `cols` x `rows` keeping `scrollback` lines of history.
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let size = TermSize::new(usize::from(cols), usize::from(rows));
        AlacrittyTerminal {
            term: Term::new(config, &size, VoidListener),
            parser: Processor::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Rows of scrollback kept.
    pub fn scrollback_rows(&self) -> usize {
        use alacritty_terminal::grid::Dimensions;
        self.term.grid().history_size()
    }
}

/// Feed `bytes` to a fresh alacritty terminal with the default 10_000 lines
/// of scrollback, for the benchmarks.
pub fn alacritty_feed(cols: u16, rows: u16, bytes: &[u8]) -> AlacrittyTerminal {
    let mut t = AlacrittyTerminal::new(cols, rows, 10_000);
    t.feed(bytes);
    t
}
