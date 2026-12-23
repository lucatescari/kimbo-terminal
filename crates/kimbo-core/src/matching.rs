//! Ordering what matches a search.

/// The indices of `scores` above 0, best first; equal scores keep their
/// input order.
pub fn rank(scores: &[u32]) -> Vec<usize> {
    let mut hits: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] > 0).collect();
    hits.sort_by(|&a, &b| scores[b].cmp(&scores[a]));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_come_first_and_ties_keep_their_order() {
        assert_eq!(rank(&[0, 20, 80, 0, 20, 80]), [2, 5, 1, 4]);
        assert_eq!(rank(&[0, 0]), [0usize; 0]);
    }
}
