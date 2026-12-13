//! The argument parser shared by the `harness = false` test targets.

#[path = "support/runner.rs"]
mod runner;

use runner::Selection;

fn parse(args: &[&str]) -> Selection {
    Selection::parse(args.iter().map(|s| s.to_string()))
}

const NAMES: [&str; 3] = ["bar_is_36px_tall", "lights_survive_resize", "glyphs_paint"];

fn chosen(args: &[&str]) -> Vec<&'static str> {
    let selection = parse(args);
    NAMES.into_iter().filter(|n| selection.selects(n)).collect()
}

#[test]
fn no_arguments_selects_everything() {
    assert_eq!(chosen(&[]), NAMES.to_vec());
}

#[test]
fn bare_argument_is_a_substring_filter() {
    assert_eq!(chosen(&["resize"]), vec!["lights_survive_resize"]);
}

#[test]
fn flag_values_are_not_filters() {
    // Before the fix "1" and "pretty" were read as filters and nothing ran.
    assert_eq!(chosen(&["--test-threads", "1"]), NAMES.to_vec());
    assert_eq!(
        chosen(&["--format", "pretty", "--color", "never"]),
        NAMES.to_vec()
    );
    assert_eq!(chosen(&["--test-threads=1"]), NAMES.to_vec());
}

#[test]
fn skip_drops_matching_tests() {
    assert_eq!(
        chosen(&["--skip", "resize"]),
        vec!["bar_is_36px_tall", "glyphs_paint"]
    );
    assert_eq!(
        chosen(&["--skip=bar", "--skip", "glyph"]),
        vec!["lights_survive_resize"]
    );
    assert_eq!(chosen(&["glyph", "--skip", "resize"]), vec!["glyphs_paint"]);
}

#[test]
fn exact_matches_whole_names_only() {
    assert_eq!(chosen(&["--exact", "glyphs"]), Vec::<&str>::new());
    assert_eq!(chosen(&["--exact", "glyphs_paint"]), vec!["glyphs_paint"]);
}

#[test]
fn ignored_only_selects_nothing() {
    assert_eq!(chosen(&["--ignored"]), Vec::<&str>::new());
}

#[test]
fn unmatched_filter_is_reported() {
    let selection = parse(&["no_such_test"]);
    assert!(selection.select(&NAMES).is_empty());
    assert_eq!(selection.filters, vec!["no_such_test".to_string()]);
}
