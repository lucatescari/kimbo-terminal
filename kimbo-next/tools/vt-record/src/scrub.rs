//! Removes personal data from a recording before anyone else sees it.
//!
//! Every replacement has the byte length and the display width of what it
//! replaces, character by character, so a scrubbed recording puts every
//! cell, cursor move and frame boundary where the original did. Escape
//! sequences keep their structure: CSI parameters, OSC numbers, separators
//! and terminators are never altered. What sequences carry is scrubbed like
//! text: OSC payloads (titles, the OSC 7 working directory, OSC 8 link
//! URIs), DCS data and APC/PM/SOS strings. An OSC 52 clipboard payload is
//! replaced entirely, and the host in an OSC 7 `file://host/path` too.
//!
//! What is looked for:
//! - literals detected from the environment at scrub time ([`Secrets::detect`]):
//!   the user name, home path, host names, full name, git and gcloud
//!   identities, gcloud and firebase project ids, plus `--extra` strings;
//! - by shape: email addresses, tokens with a known prefix (`ya29.`,
//!   `AIza`, `sk-`, `ghp_` and similar), long base64 or hex runs, and
//!   GCP project ids after `--project`, `projects/` and similar.
//!
//! Text is searched with the escape sequences taken out, so a word that a
//! shell's syntax highlighting split into several colours is still found.

use crate::format::{Frame, Recording};
use regex::bytes::Regex;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

/// What a replaced string was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    User,
    Home,
    Host,
    Name,
    Email,
    Token,
    Project,
    Extra,
    Clipboard,
}

impl Category {
    fn label(self) -> &'static str {
        match self {
            Category::User => "user",
            Category::Home => "home",
            Category::Host => "host",
            Category::Name => "name",
            Category::Email => "email",
            Category::Token => "token",
            Category::Project => "project",
            Category::Extra => "extra",
            Category::Clipboard => "clipboard",
        }
    }

    /// The ASCII letters a replacement is spelled with: the label, then `x`.
    fn fill(self) -> &'static [u8] {
        match self {
            Category::User => b"user",
            Category::Home => b"home",
            Category::Host => b"host",
            Category::Name => b"name",
            Category::Email => b"mail",
            Category::Project => b"proj",
            Category::Token | Category::Extra | Category::Clipboard => b"x",
        }
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The literal strings to remove.
#[derive(Clone, Debug, Default)]
pub struct Secrets {
    literals: Vec<(Category, String)>,
}

impl Secrets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a literal (matched ignoring ASCII case). Surrounding white space
    /// is dropped; strings shorter than two characters and repeats are
    /// ignored.
    pub fn add(&mut self, category: Category, literal: &str) {
        let lit = literal.trim();
        if lit.chars().count() < 2 {
            return;
        }
        let lower = lit.to_ascii_lowercase();
        if self
            .literals
            .iter()
            .any(|(_, l)| l.to_ascii_lowercase() == lower)
        {
            return;
        }
        self.literals.push((category, lit.to_string()));
    }

    pub fn literals(&self) -> &[(Category, String)] {
        &self.literals
    }

    /// The literals of the person running this, from the environment: user
    /// name, home path, host names, full name, git identity, gcloud and
    /// firebase accounts and projects. Then `extra`.
    pub fn detect(extra: &[String]) -> Secrets {
        crate::scrub::detect::detect(extra)
    }
}

/// What a scrub replaced.
#[derive(Clone, Debug, Default)]
pub struct Report {
    counts: BTreeMap<Category, usize>,
    /// Distinct originals in the order they occur in the stream.
    originals: Vec<(Category, String)>,
    /// Stream position of each original's first occurrence, while scrubbing.
    first_seen: Vec<usize>,
}

impl Report {
    /// Replacements per category.
    pub fn counts(&self) -> BTreeMap<Category, usize> {
        self.counts.clone()
    }

    /// Every distinct original replaced, in the order first seen.
    pub fn originals(&self) -> &[(Category, String)] {
        &self.originals
    }

    fn record(&mut self, category: Category, original: String, at: usize) {
        *self.counts.entry(category).or_default() += 1;
        match self.originals.iter().position(|(_, o)| *o == original) {
            Some(i) => self.first_seen[i] = self.first_seen[i].min(at),
            None => {
                self.originals.push((category, original));
                self.first_seen.push(at);
            }
        }
    }

    /// Put the originals in stream order (the views are scrubbed one after
    /// the other, and literals longest first).
    fn sort(&mut self) {
        let mut both: Vec<_> = std::mem::take(&mut self.first_seen)
            .into_iter()
            .zip(std::mem::take(&mut self.originals))
            .collect();
        both.sort_by_key(|(at, _)| *at);
        self.originals = both.into_iter().map(|(_, o)| o).collect();
    }

    /// The review summary: counts per category and the first 20 distinct
    /// originals, masked (`l***i`). Never shows an original in full.
    pub fn summary(&self) -> String {
        let mut s = String::from("replacements by category:\n");
        if self.counts.is_empty() {
            s.push_str("  (none)\n");
        }
        for (c, n) in &self.counts {
            s.push_str(&format!("  {c}: {n}\n"));
        }
        s.push_str("first 20 unique originals, masked:\n");
        for (c, o) in self.originals.iter().take(20) {
            s.push_str(&format!("  {:<9} {}\n", c.label(), mask(o)));
        }
        if self.originals.len() > 20 {
            s.push_str(&format!("  and {} more\n", self.originals.len() - 20));
        }
        s
    }
}

/// `s` masked for review: its first and last character around `***`, or
/// stars alone when it is too short to show any.
pub fn mask(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    match chars.len() {
        0..=2 => "*".repeat(chars.len()),
        _ => format!("{}***{}", chars[0], chars[chars.len() - 1]),
    }
}

/// A scrubbed byte stream.
pub struct Scrubbed {
    pub bytes: Vec<u8>,
    pub report: Report,
}

/// Scrub one stream of terminal output.
pub fn scrub(bytes: &[u8], secrets: &Secrets) -> Scrubbed {
    let mut out = bytes.to_vec();
    let mut done = vec![false; bytes.len()];
    let mut report = Report::default();
    let views = views(bytes);
    for view in &views {
        let mut pass = Pass {
            out: &mut out,
            done: &mut done,
            report: &mut report,
            positions: &view.positions,
            bytes: view.positions.iter().map(|&p| bytes[p]).collect(),
        };
        match view.kind {
            ViewKind::Clipboard => pass.clipboard(),
            ViewKind::Cwd => pass.uri_host(),
            ViewKind::Text => {}
        }
        pass.general(secrets);
    }
    report.sort();
    Scrubbed { bytes: out, report }
}

/// Scrub every output frame of a recording as one stream (a secret split
/// across frames is still found). Frames keep their lengths and order.
pub fn scrub_recording(rec: &Recording, secrets: &Secrets) -> (Recording, Report) {
    let all: Vec<u8> = rec
        .frames
        .iter()
        .filter_map(|f| match f {
            Frame::Output(b) => Some(b.as_slice()),
            Frame::Resize(..) => None,
        })
        .flatten()
        .copied()
        .collect();
    let Scrubbed { bytes, report } = scrub(&all, secrets);
    let mut pos = 0;
    let frames = rec
        .frames
        .iter()
        .map(|f| match f {
            Frame::Output(b) => {
                let f = Frame::Output(bytes[pos..pos + b.len()].to_vec());
                pos += b.len();
                f
            }
            Frame::Resize(c, r) => Frame::Resize(*c, *r),
        })
        .collect();
    (
        Recording {
            cols: rec.cols,
            rows: rec.rows,
            frames,
        },
        report,
    )
}

/// The self-check: every literal of `secrets` still found in `bytes`,
/// anywhere in the raw bytes (ignoring ASCII case) or in text or payloads
/// with the escape sequences taken out.
pub fn remaining(bytes: &[u8], secrets: &Secrets) -> Vec<(Category, String)> {
    let raw = bytes.to_ascii_lowercase();
    let views: Vec<Vec<u8>> = views(bytes)
        .iter()
        .map(|v| v.positions.iter().map(|&p| raw[p]).collect())
        .collect();
    secrets
        .literals
        .iter()
        .filter(|(_, lit)| {
            let needle = lit.to_ascii_lowercase().into_bytes();
            find(&raw, &needle, 0).is_some() || views.iter().any(|v| find(v, &needle, 0).is_some())
        })
        .cloned()
        .collect()
}

/// The first occurrence of `needle` in `hay` at or after `from`.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| hay[i..].starts_with(needle))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewKind {
    /// Printed text, or a payload scrubbed like text.
    Text,
    /// An OSC 52 clipboard payload (after the selection).
    Clipboard,
    /// An OSC 7 working directory URI.
    Cwd,
}

/// A run of scrubbable bytes, by position in the stream: either all the
/// printed text (escape sequences taken out) or one sequence's payload.
struct View {
    kind: ViewKind,
    positions: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    EscInter,
    Csi,
    Osc,
    DcsHead,
    /// DCS data or an APC/PM/SOS string, up to ST.
    Str,
}

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Split `bytes` into the printed text and the payloads of OSC, DCS and
/// APC/PM/SOS sequences. Bytes in neither (escape sequence structure,
/// OSC numbers, separators, terminators) are never scrubbed.
fn views(bytes: &[u8]) -> Vec<View> {
    let mut text = Vec::new();
    let mut payloads = Vec::new();
    let mut state = State::Ground;
    let mut seq: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match state {
            State::Ground => {
                if b == ESC {
                    state = State::Esc;
                } else {
                    text.push(i);
                }
            }
            State::Esc => {
                state = match b {
                    b'[' => State::Csi,
                    b']' => State::Osc,
                    b'P' => State::DcsHead,
                    b'X' | b'^' | b'_' => State::Str,
                    0x20..=0x2f => State::EscInter,
                    ESC => State::Esc,
                    _ => State::Ground,
                };
                seq.clear();
            }
            State::EscInter => {
                state = match b {
                    0x20..=0x2f => State::EscInter,
                    ESC => State::Esc,
                    _ => State::Ground,
                }
            }
            State::Csi => {
                state = match b {
                    0x40..=0x7e | CAN | SUB => State::Ground,
                    ESC => State::Esc,
                    _ => State::Csi,
                }
            }
            State::DcsHead => {
                state = match b {
                    0x40..=0x7e => State::Str,
                    CAN | SUB => State::Ground,
                    ESC => State::Esc,
                    _ => State::DcsHead,
                }
            }
            State::Osc | State::Str => {
                let st = b == ESC && bytes.get(i + 1) == Some(&b'\\');
                let end =
                    st || b == CAN || b == SUB || b == ESC || (state == State::Osc && b == BEL);
                if end {
                    if state == State::Osc {
                        payloads.extend(osc_payload(bytes, &seq));
                    } else {
                        payloads.push(View {
                            kind: ViewKind::Text,
                            positions: std::mem::take(&mut seq),
                        });
                    }
                    seq.clear();
                    state = if st {
                        i += 1;
                        State::Ground
                    } else if b == ESC {
                        State::Esc
                    } else {
                        State::Ground
                    };
                } else {
                    seq.push(i);
                }
            }
        }
        i += 1;
    }
    // A sequence cut off at the end of the recording: its payload so far.
    match state {
        State::Osc => payloads.extend(osc_payload(bytes, &seq)),
        State::Str => payloads.push(View {
            kind: ViewKind::Text,
            positions: seq,
        }),
        _ => {}
    }
    let mut all = vec![View {
        kind: ViewKind::Text,
        positions: text,
    }];
    all.extend(payloads);
    all
}

/// The scrubbable part of one OSC (the bytes between `ESC ]` and its
/// terminator): everything after the number and its `;`. OSC 52 splits into
/// the selection (text) and the data (replaced entirely).
fn osc_payload(bytes: &[u8], seq: &[usize]) -> Vec<View> {
    let semi = seq.iter().position(|&p| bytes[p] == b';');
    let number: Vec<u8> = seq[..semi.unwrap_or(seq.len())]
        .iter()
        .map(|&p| bytes[p])
        .collect();
    if !number.iter().all(u8::is_ascii_digit) {
        // Not a numbered OSC: all of it is payload.
        return vec![View {
            kind: ViewKind::Text,
            positions: seq.to_vec(),
        }];
    }
    let Some(semi) = semi else {
        return Vec::new();
    };
    let rest = &seq[semi + 1..];
    match number.as_slice() {
        b"52" => {
            let sel_end = rest.iter().position(|&p| bytes[p] == b';');
            match sel_end {
                Some(s) => vec![
                    View {
                        kind: ViewKind::Text,
                        positions: rest[..s].to_vec(),
                    },
                    View {
                        kind: ViewKind::Clipboard,
                        positions: rest[s + 1..].to_vec(),
                    },
                ],
                None => vec![View {
                    kind: ViewKind::Text,
                    positions: rest.to_vec(),
                }],
            }
        }
        b"7" => vec![View {
            kind: ViewKind::Cwd,
            positions: rest.to_vec(),
        }],
        _ => vec![View {
            kind: ViewKind::Text,
            positions: rest.to_vec(),
        }],
    }
}

/// Scrubbing one view.
struct Pass<'a> {
    out: &'a mut [u8],
    done: &'a mut [bool],
    report: &'a mut Report,
    positions: &'a [usize],
    /// The view's original bytes.
    bytes: Vec<u8>,
}

impl Pass<'_> {
    /// Replace the view bytes `start..end` (whole characters) and count it,
    /// unless every byte there was already replaced.
    fn replace(&mut self, start: usize, end: usize, category: Category) {
        let range = &self.positions[start..end];
        if range.iter().all(|&p| self.done[p]) {
            return;
        }
        let original = String::from_utf8_lossy(&self.bytes[start..end]).into_owned();
        let mut fill = Fill::new(category);
        let mut k = start;
        while k < end {
            let len = utf8_len(self.bytes[k]).min(end - k);
            let chunk = &self.bytes[k..k + len];
            let mut buf = [0u8; 4];
            let new: &[u8] = match std::str::from_utf8(chunk)
                .ok()
                .and_then(|s| s.chars().next())
            {
                Some(c) => fill.next(c).encode_utf8(&mut buf).as_bytes(),
                // Not UTF-8: one byte, replaced by a letter.
                None => {
                    buf[0] = fill.letter();
                    &buf[..1]
                }
            };
            let len = new.len();
            for (j, &nb) in new.iter().enumerate() {
                let p = self.positions[k + j];
                if !self.done[p] {
                    self.out[p] = nb;
                    self.done[p] = true;
                }
            }
            k += len;
        }
        self.report.record(category, original, range[0]);
    }

    /// OSC 52 data: every byte becomes `A` (still valid base64), unless it
    /// is the `?` query.
    fn clipboard(&mut self) {
        if self.bytes.is_empty() || self.bytes == b"?" {
            return;
        }
        let original = String::from_utf8_lossy(&self.bytes).into_owned();
        for &p in self.positions {
            self.out[p] = b'A';
            self.done[p] = true;
        }
        self.report
            .record(Category::Clipboard, original, self.positions[0]);
    }

    /// The host of an OSC 7 `scheme://host/path` URI.
    fn uri_host(&mut self) {
        let Some(at) = find(&self.bytes, b"://", 0) else {
            return;
        };
        let start = at + 3;
        let end = self.bytes[start..]
            .iter()
            .position(|&b| b == b'/')
            .map_or(self.bytes.len(), |n| start + n);
        let host = &self.bytes[start..end];
        if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
            self.replace(start, end, Category::Host);
        }
    }

    /// Literals, then the shapes, over the whole view.
    fn general(&mut self, secrets: &Secrets) {
        let lower = self.bytes.to_ascii_lowercase();
        let mut literals: Vec<&(Category, String)> = secrets.literals.iter().collect();
        // Longest first, so the home path is one replacement, not a user
        // name inside a path.
        literals.sort_by_key(|(_, l)| std::cmp::Reverse(l.len()));
        for (category, lit) in literals {
            let needle = lit.to_ascii_lowercase().into_bytes();
            let mut from = 0;
            while let Some(i) = find(&lower, &needle, from) {
                self.replace(i, i + needle.len(), *category);
                from = i + needle.len();
            }
        }
        let p = patterns();
        // Tokens with a known prefix: the prefix stays, the rest goes.
        for m in captures(&p.prefixed, &self.bytes, 2) {
            self.replace(m.0, m.1, Category::Token);
        }
        for m in captures(&p.email, &self.bytes, 0) {
            self.replace(m.0, m.1, Category::Email);
        }
        for m in captures(&p.project, &self.bytes, 1) {
            self.replace(m.0, m.1, Category::Project);
        }
        for m in captures(&p.long_run, &self.bytes, 0) {
            // A run that overlaps a replacement already made (the prefix of
            // a prefixed token, say) is left to that replacement.
            let touched = self.positions[m.0..m.1].iter().any(|&p| self.done[p]);
            if !touched && looks_like_token(&self.bytes[m.0..m.1]) {
                self.replace(m.0, m.1, Category::Token);
            }
        }
    }
}

fn captures(re: &Regex, hay: &[u8], group: usize) -> Vec<(usize, usize)> {
    re.captures_iter(hay)
        .filter_map(|c| c.get(group).map(|m| (m.start(), m.end())))
        .collect()
}

struct Patterns {
    prefixed: Regex,
    email: Regex,
    project: Regex,
    long_run: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        prefixed: Regex::new(
            r"(?-u)(?:^|[^A-Za-z0-9])(ya29\.|AIza|sk-|ghp_|gho_|ghu_|ghs_|ghr_|github_pat_|glpat-|xox[abposr]-)([A-Za-z0-9_.\-]{16,})",
        )
        .expect("prefixed token pattern"),
        email: Regex::new(
            r"(?-u)[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}",
        )
        .expect("email pattern"),
        project: Regex::new(
            r"(?-u)(?:--project[= ]|projects?/|project = |project: |[Uu]sing project |Project ID: )([a-z][a-z0-9\-]{4,28}[a-z0-9])",
        )
        .expect("project pattern"),
        long_run: Regex::new(r"(?-u)[A-Za-z0-9+/_\-]{32,}={0,2}").expect("long run pattern"),
    })
}

/// A long run of base64 or hex characters that is a key, a hash or an id
/// rather than a path or a word: hex with digits and letters, or mixed
/// case with digits and few slashes.
fn looks_like_token(run: &[u8]) -> bool {
    let core: &[u8] = {
        let mut end = run.len();
        while end > 0 && run[end - 1] == b'=' {
            end -= 1;
        }
        &run[..end]
    };
    let digit = core.iter().any(u8::is_ascii_digit);
    let hexish = core.iter().all(|b| b.is_ascii_hexdigit() || *b == b'-');
    if hexish {
        let hex = core.iter().filter(|b| b.is_ascii_hexdigit()).count();
        return hex >= 32 && digit && core.iter().any(u8::is_ascii_alphabetic);
    }
    let upper = core.iter().any(u8::is_ascii_uppercase);
    let lower = core.iter().any(u8::is_ascii_lowercase);
    let slashes = core.iter().filter(|&&b| b == b'/').count();
    upper && lower && digit && slashes * 16 <= core.len()
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xf0..=0xf7 => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}

/// The replacement characters for one match.
struct Fill {
    letters: &'static [u8],
    i: usize,
}

/// Replacements for non-ASCII characters, by UTF-8 length and width in
/// columns (checked against kimbo-vt's width table in the tests).
const WIDE_FILL: [(usize, u8, char); 5] = [
    (2, 1, '\u{f8}'),    // ø
    (3, 1, '\u{1e8b}'),  // ẋ
    (3, 2, '\u{ff58}'),  // fullwidth x
    (4, 1, '\u{1d431}'), // mathematical bold x
    (4, 2, '\u{20000}'), // a CJK Extension B ideograph
];

impl Fill {
    fn new(category: Category) -> Self {
        Self {
            letters: category.fill(),
            i: 0,
        }
    }

    fn letter(&mut self) -> u8 {
        let l = self.letters.get(self.i).copied().unwrap_or(b'x');
        self.i += 1;
        l
    }

    /// The replacement for `c`. ASCII punctuation and white space stay, so
    /// do zero-width characters (combining marks, joiners, variation
    /// selectors, which carry no letters and change how neighbours join);
    /// everything else becomes a letter or a filler character of the same
    /// byte length and width.
    fn next(&mut self, c: char) -> char {
        if c.is_ascii() {
            return if c.is_ascii_alphanumeric() {
                self.letter() as char
            } else {
                c
            };
        }
        let width = kimbo_vt::unicode::width(c);
        if width == 0 {
            return c;
        }
        self.i += 1;
        WIDE_FILL
            .iter()
            .find(|(len, w, _)| *len == c.len_utf8() && *w == width)
            .map(|(_, _, f)| *f)
            .unwrap_or_else(|| {
                panic!(
                    "no replacement of {} bytes and width {width} for U+{:04X}",
                    c.len_utf8(),
                    c as u32
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fillers_have_the_length_and_width_they_stand_for() {
        for (len, width, c) in WIDE_FILL {
            assert_eq!(c.len_utf8(), len, "{c:?}");
            assert_eq!(kimbo_vt::unicode::width(c), width, "{c:?}");
            assert!(!kimbo_vt::unicode::props(c).emoji_vs_base(), "{c:?}");
        }
    }
}

mod detect;
