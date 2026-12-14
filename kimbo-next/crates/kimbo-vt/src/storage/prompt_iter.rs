// Ported from Ghostty (MIT), src/terminal/PageList.zig at vt-1.0.2.

//! Finding the rows prompts start on (Ghostty's `PromptIterator`), from the
//! OSC 133 marks on the rows.
//!
//! A prompt is a row marked [`PromptKind::Prompt`] and the continuation
//! rows below it. A run of continuation rows with no prompt row above it
//! (a program that sent only continuations, or history that was cut off)
//! counts as a prompt starting at its first row: going down, the first row
//! met; going up, the top row of the run, or the row the walk started from
//! when the run reaches the oldest row or the limit.

use super::page_list::PageList;
use super::row::PromptKind;

/// Which way [`PageList::prompts`] walks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    /// From older rows to newer ones (Ghostty's `right_down`).
    Down,
    /// From newer rows to older ones (Ghostty's `left_up`).
    Up,
}

/// The rows prompts start on, in walk order. Rows are numbered as
/// [`PageList::row`] numbers them.
pub(crate) struct PromptIter<'a> {
    list: &'a PageList,
    current: Option<usize>,
    limit: Option<usize>,
    direction: Direction,
}

impl PageList {
    /// The rows prompts start on, walking `direction` from row `start` and
    /// stopping after row `limit` (inclusive) or at the end of the list.
    pub(crate) fn prompts(
        &self,
        direction: Direction,
        start: usize,
        limit: Option<usize>,
    ) -> PromptIter<'_> {
        PromptIter {
            list: self,
            current: (start < self.total_rows()).then_some(start),
            limit,
            direction,
        }
    }
}

impl PromptIter<'_> {
    fn mark(&self, y: usize) -> PromptKind {
        self.list.row(y).meta().prompt
    }

    fn next_down(&mut self) -> Option<usize> {
        let total = self.list.total_rows();
        let mut y = self.current?;
        loop {
            let at_limit = self.limit == Some(y);
            match self.mark(y) {
                PromptKind::None => {
                    if at_limit {
                        break;
                    }
                }
                PromptKind::Prompt | PromptKind::PromptContinuation => {
                    if at_limit {
                        self.current = None;
                        return Some(y);
                    }
                    // Skip the continuation rows that follow, up to the
                    // limit.
                    let mut end = y;
                    while end + 1 < total {
                        let next = end + 1;
                        match self.mark(next) {
                            PromptKind::PromptContinuation => {
                                if self.limit == Some(next) {
                                    break;
                                }
                            }
                            PromptKind::Prompt | PromptKind::None => {
                                self.current = Some(next);
                                return Some(y);
                            }
                        }
                        end = next;
                    }
                    self.current = None;
                    return Some(y);
                }
            }
            if y + 1 >= total {
                break;
            }
            y += 1;
        }
        self.current = None;
        None
    }

    fn next_up(&mut self) -> Option<usize> {
        let mut y = self.current?;
        loop {
            let at_limit = self.limit == Some(y);
            match self.mark(y) {
                PromptKind::None => {
                    if at_limit {
                        break;
                    }
                }
                PromptKind::Prompt => {
                    self.current = if at_limit { None } else { y.checked_sub(1) };
                    return Some(y);
                }
                PromptKind::PromptContinuation => {
                    if at_limit {
                        self.current = None;
                        return Some(y);
                    }
                    // Look for the prompt row above, or the first row that
                    // is not a prompt, whichever comes first.
                    let mut end = y;
                    while end > 0 {
                        let prior = end - 1;
                        if self.limit == Some(prior) {
                            break;
                        }
                        match self.mark(prior) {
                            PromptKind::None => {
                                self.current = Some(prior);
                                return Some(end);
                            }
                            PromptKind::PromptContinuation => {}
                            PromptKind::Prompt => {
                                self.current = prior.checked_sub(1);
                                return Some(prior);
                            }
                        }
                        end = prior;
                    }
                    // No rows above (history cut off): the row the walk
                    // started from, as Ghostty returns.
                    self.current = None;
                    return Some(y);
                }
            }
            if y == 0 {
                break;
            }
            y -= 1;
        }
        self.current = None;
        None
    }
}

impl Iterator for PromptIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self.direction {
            Direction::Down => self.next_down(),
            Direction::Up => self.next_up(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ghostty's test list: 2 columns, 20 rows, no scrollback, with the
    /// given rows marked.
    fn marked(marks: &[(u16, PromptKind)]) -> PageList {
        let mut list = PageList::new(2, 20, 0);
        assert_eq!(list.page_count(), 1);
        for &(y, kind) in marks {
            list.active_row_mut(y).set_prompt(kind);
        }
        list
    }

    use PromptKind::{Prompt as P, PromptContinuation as C};

    /// A prompt on row 3, a prompt with continuations on rows 6 to 8, and
    /// a continuation on row 12 with plain rows above it.
    const MARKS: [(u16, PromptKind); 5] = [(3, P), (6, P), (7, C), (8, C), (12, C)];

    // Ghostty: PageList.zig "PageList promptIterator left_up".
    #[test]
    fn page_list_prompt_iterator_left_up() {
        let list = marked(&MARKS);
        let bottom = list.total_rows() - 1;
        let starts: Vec<usize> = list.prompts(Direction::Up, bottom, Some(0)).collect();
        assert_eq!(starts, [12, 6, 3]);
    }

    // Ghostty: PageList.zig "PageList promptIterator right_down".
    #[test]
    fn page_list_prompt_iterator_right_down() {
        let list = marked(&MARKS);
        let starts: Vec<usize> = list.prompts(Direction::Down, 0, None).collect();
        assert_eq!(starts, [3, 6, 12]);
    }

    // Ghostty: PageList.zig "PageList promptIterator right_down continuation at start".
    #[test]
    fn page_list_prompt_iterator_right_down_continuation_at_start() {
        // Continuations on the first rows, as if history was cut off.
        let list = marked(&[(0, C), (1, C), (5, P)]);
        let starts: Vec<usize> = list.prompts(Direction::Down, 0, None).collect();
        assert_eq!(starts, [0, 5]);
    }

    // Ghostty: PageList.zig "PageList promptIterator right_down with prompt before continuation".
    #[test]
    fn page_list_prompt_iterator_right_down_with_prompt_before_continuation() {
        let list = marked(&[(2, P), (3, C), (4, C)]);
        // Starting on a continuation row takes it as the prompt start.
        let starts: Vec<usize> = list.prompts(Direction::Down, 3, None).collect();
        assert_eq!(starts, [3]);
    }

    // Ghostty: PageList.zig "PageList promptIterator right_down limit inclusive".
    #[test]
    fn page_list_prompt_iterator_right_down_limit_inclusive() {
        let list = marked(&[(5, P), (10, P)]);
        let starts: Vec<usize> = list.prompts(Direction::Down, 0, Some(5)).collect();
        assert_eq!(starts, [5]);
    }

    // Ghostty: PageList.zig "PageList promptIterator left_up limit inclusive".
    #[test]
    fn page_list_prompt_iterator_left_up_limit_inclusive() {
        let list = marked(&[(5, P), (10, P)]);
        let starts: Vec<usize> = list.prompts(Direction::Up, 15, Some(10)).collect();
        assert_eq!(starts, [10]);
    }

    #[test]
    fn prompt_iterator_from_past_the_end_finds_nothing() {
        let list = marked(&MARKS);
        assert_eq!(list.prompts(Direction::Down, 20, None).count(), 0);
    }
}
