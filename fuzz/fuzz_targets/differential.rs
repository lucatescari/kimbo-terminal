//! Arbitrary bytes through kimbo-vt and Ghostty (libghostty-vt vt-1.0.2)
//! at 80x24. Fails on any difference that `differences.toml` does not
//! record for exactly this input, except the one approved difference that
//! any input can reach (see `known_alt_scrollback`).
#![no_main]

use libfuzzer_sys::fuzz_target;

/// The approved "alt ED 22" entry of differences.toml, for any input: on
/// the alternate screen kimbo-vt keeps no scrollback, while Ghostty keeps
/// the rows its page-granular pruning of a zero budget leaves when ED 22
/// scrolls the screen up. The only difference is then the scrollback row
/// count, with kimbo-vt at 0, the alternate screen active and an ED 22
/// (`CSI 22 J` or `CSI ? 22 J`) somewhere in the input.
fn known_alt_scrollback(data: &[u8], diffs: &[String]) -> bool {
    diffs
        .iter()
        .all(|d| d.starts_with("scrollback rows: kimbo=0 ghostty="))
        && has_ed_22(data)
        && vt_reference::kimbo_dump(80, 24, 10_000, data).alt_screen
}

/// An ED 22 or its DECSED form (`CSI ? 22 J`, which scrolls the same way),
/// with an ESC or C1 introducer.
fn has_ed_22(data: &[u8]) -> bool {
    [&b"\x1b[22J"[..], b"\x1b[?22J", b"\x9b22J", b"\x9b?22J"]
        .iter()
        .any(|form| data.windows(form.len()).any(|w| w == *form))
}

fuzz_target!(|data: &[u8]| {
    if let Err(diffs) = vt_reference::compare(80, 24, data) {
        if known_alt_scrollback(data, &diffs) {
            return;
        }
        panic!(
            "kimbo-vt and Ghostty differ on {}:\n{}",
            vt_reference::escape(data),
            diffs.join("\n")
        );
    }
});
