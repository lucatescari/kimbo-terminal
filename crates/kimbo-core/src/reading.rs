//! How the reader and the terminals share a window's width.

/// The reader's share of the width until the user drags its edge.
pub const SHARE: f32 = 0.46;
/// Neither side gets narrower than this.
pub const MIN_WIDTH: f32 = 320.0;

/// The reader's width in `total`, for the `share` the user chose. `None`
/// when there is no room for both: the reader covers the terminals then.
pub fn width(total: f32, share: f32) -> Option<f32> {
    (total >= 2.0 * MIN_WIDTH).then(|| (total * share).clamp(MIN_WIDTH, total - MIN_WIDTH))
}

/// The share that puts the reader's left edge `x` into `total`.
pub fn share_at(total: f32, x: f32) -> f32 {
    if total > 0.0 {
        ((total - x) / total).clamp(0.0, 1.0)
    } else {
        SHARE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_keep_room() {
        assert_eq!(width(1000.0, 0.5), Some(500.0));
        assert_eq!(width(1000.0, 0.9), Some(680.0));
        assert_eq!(width(1000.0, 0.1), Some(320.0));
        assert_eq!(width(640.0, 0.5), Some(320.0));
        assert_eq!(width(639.0, 0.5), None);
    }

    #[test]
    fn the_edge_follows_the_pointer() {
        assert_eq!(share_at(1000.0, 600.0), 0.4);
        assert_eq!(share_at(1000.0, 1200.0), 0.0);
        assert_eq!(share_at(0.0, 5.0), SHARE);
    }
}
