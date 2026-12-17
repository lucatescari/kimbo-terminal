//! Which prompt a jump goes to (today's `prompt-jump.ts`
//! `pickTargetMarkerLine`).

/// The row to bring to the top of the viewport. `rows` are the prompt
/// starts, oldest first; `top` is the viewport's top row, in the same
/// numbering. Backwards: the last start above `top`, else the first.
/// Forwards: the first start below `top`, else the last. `None` without
/// prompts.
pub fn pick_prompt(rows: &[isize], top: isize, forward: bool) -> Option<isize> {
    let mut sorted = rows.to_vec();
    sorted.sort_unstable();
    if forward {
        sorted
            .iter()
            .copied()
            .find(|&r| r > top)
            .or_else(|| sorted.last().copied())
    } else {
        sorted
            .iter()
            .copied()
            .rev()
            .find(|&r| r < top)
            .or_else(|| sorted.first().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: [isize; 3] = [5, 20, 40];

    #[test]
    fn prev_picks_the_highest_prompt_above_the_top() {
        assert_eq!(pick_prompt(&LINES, 25, false), Some(20));
    }

    #[test]
    fn next_picks_the_lowest_prompt_below_the_top() {
        assert_eq!(pick_prompt(&LINES, 25, true), Some(40));
    }

    #[test]
    fn prev_clamps_to_the_first_when_above_all() {
        assert_eq!(pick_prompt(&LINES, 3, false), Some(5));
    }

    #[test]
    fn next_clamps_to_the_last_when_below_all() {
        assert_eq!(pick_prompt(&LINES, 100, true), Some(40));
    }

    #[test]
    fn no_prompts_pick_nothing() {
        assert_eq!(pick_prompt(&[], 10, false), None);
        assert_eq!(pick_prompt(&[], 10, true), None);
    }

    #[test]
    fn a_prompt_on_the_top_row_is_skipped_both_ways() {
        assert_eq!(pick_prompt(&LINES, 20, false), Some(5));
        assert_eq!(pick_prompt(&LINES, 20, true), Some(40));
    }

    #[test]
    fn history_rows_are_negative_and_unsorted_input_is_fine() {
        assert_eq!(pick_prompt(&[4, -7], -2, true), Some(4));
        assert_eq!(pick_prompt(&[4, -7], -2, false), Some(-7));
    }
}
