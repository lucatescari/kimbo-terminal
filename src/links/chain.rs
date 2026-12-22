//! Detection of a path split across a hanging-indent soft wrap: a TUI that
//! lays out its own rows leaves no wrapped flag, so the fragments are joined
//! by shape (an indented head after a row that ends in a path-like tail).
//! Nothing here decides anything; the caller links a chain only when the
//! joined path exists on disk.

use super::paths::{detect_paths, without_frame};

/// Rows in one chain, counting the row that starts it.
pub const MAX_CHAIN_ROWS: usize = 8;
/// Rows a chain can reach past its starting row.
pub const CHAIN_SPAN: usize = MAX_CHAIN_ROWS - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainPiece {
    /// Index into the `rows` passed in.
    pub row: usize,
    /// Char index of the fragment's first char in that row.
    pub start: usize,
    /// Char index just past its last char.
    pub end: usize,
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContinuationChain {
    pub pieces: Vec<ChainPiece>,
}

/// Leading whitespace then one run of non-whitespace: (indent, head) char
/// lengths.
fn indented_head(row: &str) -> Option<(usize, usize)> {
    let mut chars = row.chars().peekable();
    let mut indent = 0;
    while chars.next_if(|c| c.is_whitespace()).is_some() {
        indent += 1;
    }
    if indent == 0 {
        return None;
    }
    let mut head = 0;
    while chars.next_if(|c| !c.is_whitespace()).is_some() {
        head += 1;
    }
    (head > 0).then_some((indent, head))
}

/// The chains within `rows` that include row `target`: one per plausible
/// tail on the starting row, longest tail first.
pub fn detect_chains(rows: &[String], target: usize) -> Vec<ContinuationChain> {
    let rows: Vec<String> = rows.iter().map(|row| without_frame(row)).collect();
    let mut out = Vec::new();
    for start in target.saturating_sub(CHAIN_SPAN)..=target {
        let Some(first) = rows.get(start) else {
            continue;
        };
        let end = first.trim_end().chars().count();
        let tails: Vec<_> = detect_paths(first)
            .into_iter()
            .filter(|c| c.end == end)
            .collect();
        if tails.is_empty() {
            continue;
        }

        let mut continuations: Vec<ChainPiece> = Vec::new();
        for (row, text) in rows.iter().enumerate().skip(start + 1) {
            if continuations.len() + 1 >= MAX_CHAIN_ROWS {
                break;
            }
            let Some((indent, head)) = indented_head(text) else {
                break;
            };
            continuations.push(ChainPiece {
                row,
                start: indent,
                end: indent + head,
                raw: text.chars().skip(indent).take(head).collect(),
            });
        }
        if continuations.is_empty() || target > start + continuations.len() {
            continue;
        }

        for tail in tails {
            let mut pieces = vec![ChainPiece {
                row: start,
                start: tail.start,
                end: tail.end,
                raw: tail.raw,
            }];
            pieces.extend(continuations.iter().cloned());
            out.push(ContinuationChain { pieces });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_broken_inside_a_box_is_joined() {
        let boxed = rows(&[
            "\u{2502} see /tmp/kimbo/scratch/n \u{2502}",
            "\u{2502} ew-desktop.png           \u{2502}",
        ]);
        let chains = detect_chains(&boxed, 1);
        let joined: Vec<String> = chains
            .iter()
            .map(|c| c.pieces.iter().map(|p| p.raw.as_str()).collect())
            .collect();
        assert_eq!(joined, ["/tmp/kimbo/scratch/new-desktop.png"]);
        assert_eq!(fragments(&boxed, &chains[0].pieces)[1], "ew-desktop.png");
    }

    fn rows(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    const WIDE: [&str; 2] = [
        "  \u{203a} [image]/tmp/kimbo/scratch/n",
        "        ew-desktop.png      (109KB)",
    ];
    const NARROW: [&str; 3] = [
        "  \u{203a} [image]/tmp/kimbo/scra",
        "        tch/new-desk",
        "        top.png      (109KB)",
    ];

    fn fragments(rows: &[String], pieces: &[ChainPiece]) -> Vec<String> {
        pieces
            .iter()
            .map(|p| {
                rows[p.row]
                    .chars()
                    .skip(p.start)
                    .take(p.end - p.start)
                    .collect()
            })
            .collect()
    }

    fn tmp_chain(chains: &[ContinuationChain]) -> &ContinuationChain {
        chains
            .iter()
            .find(|c| c.pieces[0].raw.starts_with("/tmp"))
            .expect("chain")
    }

    #[test]
    fn chains_a_path_broken_once_from_the_row_that_starts_it() {
        let r = rows(&WIDE);
        let chains = detect_chains(&r, 0);
        assert_eq!(
            fragments(&r, &tmp_chain(&chains).pieces),
            ["/tmp/kimbo/scratch/n", "ew-desktop.png"]
        );
    }

    #[test]
    fn chains_the_same_path_when_asked_about_the_continuation_row() {
        let r = rows(&WIDE);
        let chains = detect_chains(&r, 1);
        assert_eq!(
            fragments(&r, &tmp_chain(&chains).pieces),
            ["/tmp/kimbo/scratch/n", "ew-desktop.png"]
        );
    }

    #[test]
    fn chains_a_path_broken_across_three_rows_asked_about_the_middle() {
        let r = rows(&NARROW);
        let chains = detect_chains(&r, 1);
        assert_eq!(
            fragments(&r, &tmp_chain(&chains).pieces),
            ["/tmp/kimbo/scra", "tch/new-desk", "top.png"]
        );
    }

    #[test]
    fn offers_the_tag_stripped_and_raw_fragments_as_separate_chains() {
        let r = rows(&["[image]/tmp/a/sho", "   t.png"]);
        let joined: Vec<String> = detect_chains(&r, 0)
            .iter()
            .map(|c| c.pieces.iter().map(|p| p.raw.as_str()).collect())
            .collect();
        assert_eq!(joined, ["image]/tmp/a/shot.png", "/tmp/a/shot.png"]);
    }

    #[test]
    fn only_chains_a_fragment_flush_against_the_end_of_its_row() {
        assert!(detect_chains(&rows(&["see /tmp/a/b and more", "    x.png"]), 0).is_empty());
    }

    #[test]
    fn requires_every_continuation_row_to_be_indented() {
        assert!(detect_chains(&rows(&["/tmp/a/b", "c.png"]), 0).is_empty());
    }

    #[test]
    fn ignores_a_continuation_row_that_is_only_whitespace() {
        assert!(detect_chains(&rows(&["/tmp/a/b", "        "]), 0).is_empty());
    }

    #[test]
    fn ignores_a_row_with_no_path_like_tail() {
        assert!(detect_chains(&rows(&["just words here", "    more.png"]), 0).is_empty());
    }

    #[test]
    fn returns_nothing_when_the_row_asked_about_is_outside_every_chain() {
        assert!(detect_chains(&rows(&["  /tmp/a/sho", "     t.png", "done"]), 2).is_empty());
    }

    #[test]
    fn chains_a_path_broken_across_eight_rows() {
        let r = rows(&[
            "/tmp/a",
            "   /bb",
            "   /cc",
            "   /dd",
            "   /ee",
            "   /ff",
            "   /gg",
            "   /hh.png",
        ]);
        let chain = &detect_chains(&r, 7)[0];
        assert_eq!(chain.pieces.len(), 8);
        let joined: String = chain.pieces.iter().map(|p| p.raw.as_str()).collect();
        assert_eq!(joined, "/tmp/a/bb/cc/dd/ee/ff/gg/hh.png");
    }

    #[test]
    fn still_stops_somewhere_so_a_hover_cannot_cost_unbounded_work() {
        let mut v = vec!["/tmp/a".to_string()];
        v.extend((0..20).map(|i| format!("   /{i}")));
        assert!(detect_chains(&v, 0)[0].pieces.len() <= MAX_CHAIN_ROWS);
    }

    #[test]
    fn chains_a_fragment_that_a_tui_padded_with_trailing_spaces() {
        let r = rows(&[
            "  \u{203a} [image]/tmp/kimbo/scratch/n     ",
            "        ew-desktop.png",
        ]);
        let chains = detect_chains(&r, 0);
        let chain = tmp_chain(&chains);
        let joined: String = chain.pieces.iter().map(|p| p.raw.as_str()).collect();
        assert_eq!(joined, "/tmp/kimbo/scratch/new-desktop.png");
        assert_eq!(fragments(&r, &chain.pieces)[0], "/tmp/kimbo/scratch/n");
    }
}
