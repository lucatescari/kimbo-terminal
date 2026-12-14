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
//! Literals that name a person, a machine or an account
//! ([`Category::sensitive`]) are also replaced piece by piece: every
//! four-character piece of one (see `piece_map`), wherever it appears, also
//! with backspaces applied (overstrike, typos). [`screen_check`] then plays
//! the result on kimbo-vt and fails on any whole sensitive literal or piece
//! of one visible at the end of a frame. Matching ignores ASCII case, and
//! combining marks between characters (see `marks`).

use crate::format::{Frame, Recording};
use regex::bytes::Regex;
use std::collections::{BTreeMap, HashMap};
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
    /// An account or repository in a git hosting URL.
    Account,
    /// An IP or MAC address.
    Address,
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
            Category::Account => "account",
            Category::Address => "address",
        }
    }

    /// The ASCII letters a replacement is spelled with. Always `x`: a
    /// readable label could itself spell a piece of a literal.
    fn fill(self) -> &'static [u8] {
        b"x"
    }

    /// Literals of this kind name a person, a machine or an account: the
    /// literal and every four-character piece of it (see `piece_map`) are
    /// replaced wherever they appear, and the screen check looks for them.
    pub fn sensitive(self) -> bool {
        matches!(
            self,
            Category::User
                | Category::Home
                | Category::Host
                | Category::Name
                | Category::Email
                | Category::Extra
                | Category::Account
        )
    }
}

/// Words of literals that are not personal: public folder names, generic
/// host name words, mail providers.
const PUBLIC_WORDS: [&str; 23] = [
    "users",
    "home",
    "root",
    "private",
    "volumes",
    "macbook",
    "imac",
    "mini",
    "studio",
    "local",
    "localdomain",
    "fritz",
    "lan",
    "gmail",
    "googlemail",
    "outlook",
    "hotmail",
    "icloud",
    "yahoo",
    "proton",
    "protonmail",
    "mail",
    "box",
];

/// Common top level domains. Where one stands as a whole label after a
/// `.` of an email or account literal, and the label before that `.` has
/// at least four characters, it is public, and so is every window that
/// holds a character of it: `e.co` and `le.c` of `jdoe@example.com` would
/// otherwise be replaced in every `google.com`. With a shorter label
/// (`jdoe@ab.co`) those windows are the name, and are kept.
const PUBLIC_TLDS: [&str; 18] = [
    "com", "net", "org", "io", "dev", "app", "co", "uk", "de", "ch", "at", "fr", "eu", "us",
    "info", "biz", "me", "ai",
];

/// The pieces looked for: every four-character window (ASCII-lowercased
/// bytes) of every sensitive literal, taken across punctuation, with the
/// index of its literal. A window made only of public words
/// ([`PUBLIC_WORDS`], where they stand as whole words of the literal)
/// and punctuation is left out (`/Use` of `/Users/jdoe`), and so is a
/// window that touches a top level domain label of an email or account
/// ([`PUBLIC_TLDS`]). A user or host literal that is nothing but public
/// words (a user called `mini`) keeps every window.
fn piece_map(secrets: &Secrets) -> HashMap<Vec<u8>, usize> {
    let mut map = HashMap::new();
    for (i, (category, lit)) in secrets.literals.iter().enumerate() {
        if !category.sensitive() {
            continue;
        }
        let chars: Vec<char> = lit.to_ascii_lowercase().chars().collect();
        if chars.len() < 4 {
            continue;
        }
        // Which characters are punctuation or part of a public word, and
        // which are part of a top level domain label.
        let mut public = vec![false; chars.len()];
        let mut tld = vec![false; chars.len()];
        // Email addresses and accounts hold domains; a user, host or
        // name literal with `.de` in it is a name.
        let domains = matches!(category, Category::Email | Category::Account);
        let mut k = 0;
        while k < chars.len() {
            if !chars[k].is_alphanumeric() {
                public[k] = true;
                k += 1;
                continue;
            }
            let end = (k..chars.len())
                .find(|&j| !chars[j].is_alphanumeric())
                .unwrap_or(chars.len());
            let word: String = chars[k..end].iter().collect();
            if PUBLIC_WORDS.contains(&word.as_str()) {
                public[k..end].iter_mut().for_each(|p| *p = true);
            }
            // The label before the `.`, which must be a real name.
            let label = chars[..k.saturating_sub(1)]
                .iter()
                .rev()
                .take_while(|c| c.is_alphanumeric())
                .count();
            if domains
                && k > 0
                && chars[k - 1] == '.'
                && label >= 4
                && PUBLIC_TLDS.contains(&word.as_str())
            {
                public[k..end].iter_mut().for_each(|p| *p = true);
                tld[k..end].iter_mut().for_each(|t| *t = true);
            }
            k = end;
        }
        let all_public = public.iter().all(|&p| p);
        let keep_all = all_public && matches!(category, Category::User | Category::Host);
        for ((w, flags), tlds) in chars.windows(4).zip(public.windows(4)).zip(tld.windows(4)) {
            if !keep_all && (flags.iter().all(|&p| p) || tlds.iter().any(|&t| t)) {
                continue;
            }
            let piece: String = w.iter().collect();
            map.entry(piece.into_bytes()).or_insert(i);
        }
    }
    map
}

/// [`piece_runs`] plus every whole sensitive literal (of any length) in
/// `lower`, merged into one list of byte ranges with their literal.
fn sensitive_runs(
    lower: &[u8],
    pieces: &HashMap<Vec<u8>, usize>,
    secrets: &Secrets,
) -> Vec<(usize, usize, usize)> {
    let mut runs = piece_runs(lower, pieces);
    for (i, (category, lit)) in secrets.literals.iter().enumerate() {
        if category.sensitive() {
            let needle = lit.to_ascii_lowercase().into_bytes();
            for at in find_all(lower, &needle) {
                runs.push((at, at + needle.len(), i));
            }
        }
    }
    runs
}

/// Combining marks (general categories Mn and Me), ZWNJ, ZWJ and
/// variation selectors: characters that add to the one before them.
fn marks() -> &'static Regex {
    static M: OnceLock<Regex> = OnceLock::new();
    M.get_or_init(|| {
        Regex::new(r"[\p{Mn}\p{Me}\x{200C}\x{200D}\x{FE00}-\x{FE0F}\x{E0100}-\x{E01EF}]+")
            .expect("marks pattern")
    })
}

/// The end of the run of combining marks that starts at `at` in `text`
/// (`at` itself when none does). Looks only at the characters there.
fn marks_end(text: &[u8], mut at: usize) -> usize {
    while at < text.len() && text[at] >= 0xc0 {
        let len = utf8_len(text[at]).min(text.len() - at);
        if !marks().is_match(&text[at..at + len]) {
            break;
        }
        at += len;
    }
    at
}

/// `text` with every combining mark taken out (see [`marks`]), and for
/// each byte kept, its index in `text`. `None` when `text` has none.
fn skeleton(text: &[u8]) -> Option<(Vec<u8>, Vec<usize>)> {
    let mut found = marks().find_iter(text).peekable();
    found.peek()?;
    let mut kept = Vec::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len());
    let mut at = 0;
    for m in found {
        kept.extend_from_slice(&text[at..m.start()]);
        map.extend(at..m.start());
        at = m.end();
    }
    kept.extend_from_slice(&text[at..]);
    map.extend(at..text.len());
    Some((kept, map))
}

/// [`sensitive_runs`] of `text` (any case) with combining marks between
/// characters ignored: `jd\u{301}oe` holds `jdoe`. Each range covers the
/// characters and the marks on them, those after its last character too.
fn marked_runs(
    text: &[u8],
    pieces: &HashMap<Vec<u8>, usize>,
    secrets: &Secrets,
) -> Vec<(usize, usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let Some((kept, map)) = skeleton(&lower) else {
        return sensitive_runs(&lower, pieces, secrets);
    };
    sensitive_runs(&kept, pieces, secrets)
        .into_iter()
        .map(|(s, e, li)| (map[s], marks_end(&lower, map[e - 1] + 1), li))
        .collect()
}

/// The view as a line editor shows it once backspaces are applied: a
/// backspace moves back one cell and the next character overwrites it
/// (man's `X\bX` bold and `_\bX` underline, a typo erased with
/// `\b \b`), CR returns to the start of the line, LF starts a new line.
/// Returns the visible text and, for each of its bytes, the cell it shows;
/// `cells` holds the view byte ranges of every character written to a
/// cell. `None` when the view has no backspace.
#[allow(clippy::type_complexity)]
fn overstruck(bytes: &[u8]) -> Option<(Vec<u8>, Vec<usize>, Vec<Vec<(usize, usize)>>)> {
    if !bytes.contains(&0x08) {
        return None;
    }
    let mut cells: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut visible = Vec::new();
    let mut cell_of = Vec::new();
    let mut line: Vec<usize> = Vec::new(); // cell indices of the current line
    let mut cursor: usize = 0;
    let flush = |line: &mut Vec<usize>,
                 cells: &Vec<Vec<(usize, usize)>>,
                 visible: &mut Vec<u8>,
                 cell_of: &mut Vec<usize>| {
        for &c in line.iter() {
            let (s, e) = *cells[c].last().expect("a written cell");
            visible.extend_from_slice(&bytes[s..e]);
            cell_of.extend(std::iter::repeat_n(c, e - s));
        }
        visible.push(b'\n');
        cell_of.push(usize::MAX);
        line.clear();
    };
    let mut k = 0;
    while k < bytes.len() {
        let b = bytes[k];
        match b {
            0x08 => {
                cursor = cursor.saturating_sub(1);
                k += 1;
            }
            b'\r' => {
                cursor = 0;
                k += 1;
            }
            b'\n' => {
                flush(&mut line, &cells, &mut visible, &mut cell_of);
                cursor = 0;
                k += 1;
            }
            0..=0x1f | 0x7f => k += 1,
            _ => {
                let len = utf8_len(b).min(bytes.len() - k);
                let len = if std::str::from_utf8(&bytes[k..k + len]).is_ok() {
                    len
                } else {
                    1
                };
                if cursor < line.len() {
                    cells[line[cursor]].push((k, k + len));
                } else {
                    cells.push(vec![(k, k + len)]);
                    line.push(cells.len() - 1);
                }
                cursor += 1;
                k += len;
            }
        }
    }
    flush(&mut line, &cells, &mut visible, &mut cell_of);
    Some((visible, cell_of, cells))
}

/// Sensitive literals and pieces in the overstruck view: for each, the view
/// byte indices of every character ever written to the cells it covers.
fn overstruck_hits(
    bytes: &[u8],
    pieces: &HashMap<Vec<u8>, usize>,
    secrets: &Secrets,
) -> Vec<(Vec<usize>, usize)> {
    let Some((visible, cell_of, cells)) = overstruck(bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (s, e, li) in marked_runs(&visible, pieces, secrets) {
        let mut ids: Vec<usize> = cell_of[s..e]
            .iter()
            .copied()
            .filter(|&c| c != usize::MAX)
            .collect();
        ids.dedup();
        let mut idx: Vec<usize> = ids
            .iter()
            .flat_map(|&c| cells[c].iter().flat_map(|&(a, b)| a..b))
            .collect();
        idx.sort_unstable();
        idx.dedup();
        out.push((idx, li));
    }
    out
}

/// The byte ranges of `lower` (ASCII-lowercased, any text) covered by a
/// piece of `map`, merged, each with the literal of its first piece.
fn piece_runs(lower: &[u8], map: &HashMap<Vec<u8>, usize>) -> Vec<(usize, usize, usize)> {
    if map.is_empty() {
        return Vec::new();
    }
    // Character starts.
    let mut starts = Vec::with_capacity(lower.len() + 1);
    let mut k = 0;
    while k < lower.len() {
        starts.push(k);
        let len = utf8_len(lower[k]).min(lower.len() - k);
        k += if std::str::from_utf8(&lower[k..k + len]).is_ok() {
            len
        } else {
            1
        };
    }
    starts.push(lower.len());
    let n = starts.len() - 1;
    let mut lit_at: Vec<Option<usize>> = vec![None; n];
    for c in 0..n.saturating_sub(3) {
        if let Some(&li) = map.get(&lower[starts[c]..starts[c + 4]]) {
            for slot in &mut lit_at[c..c + 4] {
                slot.get_or_insert(li);
            }
        }
    }
    let mut runs = Vec::new();
    let mut c = 0;
    while c < n {
        if let Some(li) = lit_at[c] {
            let s = c;
            while c < n && lit_at[c].is_some() {
                c += 1;
            }
            runs.push((starts[s], starts[c], li));
        } else {
            c += 1;
        }
    }
    runs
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
    /// Literals found in the stream itself (accounts in git URLs and in
    /// `gh auth status`), which the self-checks look for too.
    found: Vec<(Category, String)>,
}

impl Report {
    /// Replacements per category.
    pub fn counts(&self) -> BTreeMap<Category, usize> {
        self.counts.clone()
    }

    /// Literals the scrub found in the stream and added to the detected
    /// ones (accounts).
    pub fn found_literals(&self) -> &[(Category, String)] {
        &self.found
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
    // Accounts in git hosting URLs are replaced wherever else they appear.
    let mut secrets = secrets.clone();
    for view in &views {
        let vb: Vec<u8> = view.positions.iter().map(|&p| bytes[p]).collect();
        for (owner, _) in git_host_parts(&vb) {
            if let Some((s, e)) = owner {
                let name = String::from_utf8_lossy(&vb[s..e]).into_owned();
                if !secrets
                    .literals
                    .iter()
                    .any(|(_, l)| l.eq_ignore_ascii_case(&name))
                {
                    report.found.push((Category::Account, name.clone()));
                }
                secrets.add(Category::Account, &name);
            }
        }
    }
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
            ViewKind::Text | ViewKind::Link => {}
        }
        pass.general(&secrets, view.kind);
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
/// anywhere in the raw bytes (ignoring ASCII case), or in the text or a
/// payload the way the scrubber looks: with the escape sequences taken out,
/// across a hard wrap, cut off at a cell boundary, or percent-encoded.
pub fn remaining(bytes: &[u8], secrets: &Secrets) -> Vec<(Category, String)> {
    let raw = bytes.to_ascii_lowercase();
    let mut found = vec![false; secrets.literals.len()];
    for (i, (_, lit)) in secrets.literals.iter().enumerate() {
        let needle = lit.to_ascii_lowercase().into_bytes();
        found[i] = find(&raw, &needle, 0).is_some();
    }
    let pieces = piece_map(secrets);
    for view in views(bytes) {
        let vb: Vec<u8> = view.positions.iter().map(|&p| bytes[p]).collect();
        for hit in literal_hits(&vb, &view.positions, view.kind, secrets) {
            found[hit.literal] = true;
        }
        let lower = vb.to_ascii_lowercase();
        for (_, _, li) in marked_runs(&vb, &pieces, secrets) {
            found[li] = true;
        }
        for (_, li) in overstruck_hits(&vb, &pieces, secrets) {
            found[li] = true;
        }
        if matches!(view.kind, ViewKind::Cwd | ViewKind::Link) {
            for (_, _, li) in marked_runs(&percent_decode(&lower).0, &pieces, secrets) {
                found[li] = true;
            }
        }
    }
    secrets
        .literals
        .iter()
        .zip(found)
        .filter(|(_, f)| *f)
        .map(|(l, _)| l.clone())
        .collect()
}

/// A piece of a literal visible on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenHit {
    pub frame: usize,
    pub category: Category,
    pub piece: String,
}

/// The screen check: replay `rec` through kimbo-vt and, at the end of
/// every output frame and after every resize, look for every whole
/// sensitive literal and every piece of one (`piece_map`) in what a
/// person can see: the active area and the scrollback (soft-wrapped rows
/// joined with their neighbours), the OSC 8 link target of every cell of
/// every row scanned (percent-decoded), the window title and the working
/// directory (percent-decoded). Combining marks between characters are
/// ignored (see `skeleton`).
///
/// Rows are rescanned when they can have changed. Only rows of the active
/// area are ever edited, and a row's id names it for as long as it exists
/// (see `kimbo_vt::links`), so the check keeps the exact ids of the
/// active area at the end of the previous frame and the largest id seen.
/// After a frame it rescans the active area and, walking up from it, every
/// row whose id was in that set or is newer than that largest id (rows
/// that scrolled into the scrollback during the frame sit there, below
/// all older history), plus the row above them, so a soft wrap across
/// the edge is joined again. Everything is rescanned on the first frame,
/// after a resize, when the grid's size changed (DECCOLM changes it
/// without a resize frame), when the active area changed screens (its
/// ids are primary ids or alternate ids, whichever mode switched), and
/// when a row of the set cannot be found where the walk
/// expects it or is gone while older history is still kept. What a frame
/// draws and erases again before it ends is never seen. At most 100 hits
/// are returned.
pub fn screen_check(rec: &Recording, secrets: &Secrets) -> Vec<ScreenHit> {
    screen_check_counted(rec, secrets).0
}

/// [`screen_check`], and how many rows it scanned (each soft-wrapped row
/// joined with its neighbours counts once).
pub fn screen_check_counted(rec: &Recording, secrets: &Secrets) -> (Vec<ScreenHit>, usize) {
    use std::collections::HashSet;
    /// kimbo-vt numbers the rows of the alternate screen from here.
    const ALT_FIRST_ID: u64 = 1 << 63;
    const MAX_HITS: usize = 100;
    let pieces = piece_map(secrets);
    let mut hits: Vec<ScreenHit> = Vec::new();
    let mut scanned = 0;
    if !secrets.literals.iter().any(|(c, _)| c.sensitive()) {
        return (hits, scanned);
    }
    let mut term = kimbo_vt::Terminal::new(rec.cols, rec.rows, kimbo_vt::Config::default());
    // Without an OSC 8 in the recording no cell has a link. The output is
    // one stream: a sequence may be split across frames.
    let links = {
        let mut tail: Vec<u8> = Vec::new();
        rec.frames.iter().any(|f| {
            let Frame::Output(b) = f else {
                return false;
            };
            tail.extend_from_slice(b);
            let found = find(&tail, b"\x1b]8;", 0).is_some();
            tail.drain(..tail.len().saturating_sub(3));
            found
        })
    };
    // The ids of the active area at the end of the previous frame, whether
    // they were alternate screen ids, the grid's size, and the largest id
    // seen on the active screen. `None` before the first frame.
    let mut prev: Option<(HashSet<u64>, bool, (u16, u16))> = None;
    let mut max_seen: u64 = 0;
    let check = |frame: usize, text: &[u8], hits: &mut Vec<ScreenHit>| {
        for (s, e, li) in marked_runs(text, &pieces, secrets) {
            if hits.len() < MAX_HITS {
                hits.push(ScreenHit {
                    frame,
                    category: secrets.literals[li].0,
                    piece: String::from_utf8_lossy(&text[s..e]).into_owned(),
                });
            }
        }
    };
    for (frame, f) in rec.frames.iter().enumerate() {
        let mut full = false;
        match f {
            Frame::Output(b) => term.feed(b),
            Frame::Resize(c, r) => {
                term.resize(*c, *r);
                full = true;
            }
        }
        let size = term.size();
        let (cols, rows) = (size.0, size.1 as usize);
        let total = total_rows(&term);
        let active_top = total.saturating_sub(rows);
        let id_at = |y: usize| term.row_id_at(y).map(|id| id.0);
        let active: HashSet<u64> = (active_top..total).filter_map(id_at).collect();
        let alt = active.iter().any(|&id| id >= ALT_FIRST_ID);
        let first = match &prev {
            Some((ids, was_alt, was_size)) if !full && alt == *was_alt && size == *was_size => {
                // Walk up from the active area through the rows that were
                // active before or are new; above them is older history.
                let mut stop = active_top;
                while stop > 0 {
                    let id = id_at(stop - 1).expect("a row above the active area");
                    if !ids.contains(&id) && id <= max_seen {
                        break;
                    }
                    stop -= 1;
                }
                // Every row of the set is in the scanned part, or gone
                // because the history overflowed (then nothing older is
                // kept, stop is 0 and everything is scanned anyway).
                let lost =
                    ids.iter()
                        .any(|&id| match term.row_y(kimbo_vt::storage::row::RowId(id)) {
                            Some(y) => y < stop,
                            None => stop > 0,
                        });
                if lost {
                    0
                } else {
                    stop.saturating_sub(1)
                }
            }
            _ => 0,
        };
        if first == 0 {
            max_seen = 0;
        }
        for y in first..total {
            let Some(id) = term.row_id_at(y) else {
                continue;
            };
            max_seen = max_seen.max(id.0);
            scanned += 1;
            if let Some(line) = term.line_text(id, 1) {
                check(frame, line.text.as_bytes(), &mut hits);
            }
            if links {
                let mut last: Option<String> = None;
                for col in 0..cols {
                    let Some(link) = term.hyperlink_at(id, col) else {
                        continue;
                    };
                    if last.as_deref() != Some(link.uri.as_str()) {
                        let (dec, _) = percent_decode(link.uri.as_bytes());
                        check(frame, &dec, &mut hits);
                        last = Some(link.uri);
                    }
                }
            }
        }
        prev = Some((active, alt, size));
        check(frame, term.title().as_bytes(), &mut hits);
        if let Some(cwd) = term.cwd() {
            let (dec, _) = percent_decode(cwd.as_bytes());
            check(frame, &dec, &mut hits);
        }
        if hits.len() >= MAX_HITS {
            break;
        }
    }
    (hits, scanned)
}

/// The number of rows of the active screen (scrollback and active area).
fn total_rows(term: &kimbo_vt::Terminal) -> usize {
    let has = |y: usize| term.row_id_at(y).is_some();
    if !has(0) {
        return 0;
    }
    let mut hi = 1;
    while has(hi) {
        hi *= 2;
    }
    // has(lo) and !has(hi)
    let mut lo = hi / 2;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if has(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// The first occurrence of `needle` in `hay` at or after `from`.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| hay[i..].starts_with(needle))
}

/// All non-overlapping occurrences of `needle` in `hay`.
fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = find(hay, needle, from) {
        out.push(i);
        from = i + needle.len();
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewKind {
    /// Printed text, or a payload scrubbed like text.
    Text,
    /// An OSC 52 clipboard payload (after the selection).
    Clipboard,
    /// An OSC 7 working directory URI.
    Cwd,
    /// An OSC 8 hyperlink (parameters and URI).
    Link,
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
        b"8" => vec![View {
            kind: ViewKind::Link,
            positions: rest.to_vec(),
        }],
        _ => vec![View {
            kind: ViewKind::Text,
            positions: rest.to_vec(),
        }],
    }
}

/// One place a literal was found in a view: the view indices of its bytes
/// (whole characters, in order, not always contiguous).
struct Hit {
    literal: usize,
    indices: Vec<usize>,
}

/// Every place a literal of `secrets` appears in a view (`bytes` are the
/// view's original bytes, `positions` their stream positions):
/// 1. whole, ignoring ASCII case;
/// 2. whole across a hard wrap: CR and LF, cursor moves and other escape
///    sequences, and the gutter, padding and box borders next to them
///    (spaces, `|`, box drawing) taken out;
/// 3. cut off: a prefix of at least four characters that ends inside a word
///    of the literal and is followed by something that is not a letter or
///    digit (a padded column, a line end, a cursor move, the end);
/// 4. percent-encoded, in a URI payload.
fn literal_hits(bytes: &[u8], positions: &[usize], kind: ViewKind, secrets: &Secrets) -> Vec<Hit> {
    let lower = bytes.to_ascii_lowercase();
    let mut order: Vec<usize> = (0..secrets.literals.len()).collect();
    // Longest first, so the home path is one replacement, not a user name
    // inside a path.
    order.sort_by_key(|&i| std::cmp::Reverse(secrets.literals[i].1.len()));
    let dewrapped = dewrap(bytes, positions);
    let dewrapped_lower: Vec<u8> = dewrapped.iter().map(|&i| lower[i]).collect();
    let decoded = matches!(kind, ViewKind::Cwd | ViewKind::Link).then(|| percent_decode(&lower));
    let mut hits = Vec::new();
    for &li in &order {
        let lit = &secrets.literals[li].1;
        let needle = lit.to_ascii_lowercase().into_bytes();
        for i in find_all(&lower, &needle) {
            hits.push(Hit {
                literal: li,
                indices: (i..i + needle.len()).collect(),
            });
        }
        for i in find_all(&dewrapped_lower, &needle) {
            hits.push(Hit {
                literal: li,
                indices: dewrapped[i..i + needle.len()].to_vec(),
            });
        }
        for (s, e) in cut_off(&lower, &needle) {
            hits.push(Hit {
                literal: li,
                indices: (s..e).collect(),
            });
        }
        if let Some((dec, groups)) = &decoded {
            for i in find_all(dec, &needle) {
                let (s, e) = (groups[i].0, groups[i + needle.len() - 1].1);
                if lower[s..e].contains(&b'%') {
                    hits.push(Hit {
                        literal: li,
                        indices: (s..e).collect(),
                    });
                }
            }
        }
    }
    hits
}

/// Prefixes of `needle` in `hay` that look cut off (see [`literal_hits`]).
fn cut_off(hay: &[u8], needle: &[u8]) -> Vec<(usize, usize)> {
    let Ok(lit) = std::str::from_utf8(needle) else {
        return Vec::new();
    };
    let first4: usize = lit.chars().take(4).map(char::len_utf8).sum();
    if lit.chars().count() <= 4 {
        return Vec::new();
    }
    let word = |c: char| c.is_alphanumeric();
    let mut out = Vec::new();
    for i in find_all(hay, &needle[..first4]) {
        let mut m = first4;
        while m < needle.len() && i + m < hay.len() && hay[i + m] == needle[m] {
            m += 1;
        }
        while !lit.is_char_boundary(m) {
            m -= 1;
        }
        if m >= needle.len() {
            continue; // whole: found as such
        }
        let (Some(last), Some(next_lit)) = (lit[..m].chars().last(), lit[m..].chars().next())
        else {
            continue;
        };
        // Cut inside a word of the literal, not at its own word break.
        if !word(last) || !word(next_lit) {
            continue;
        }
        // Followed by a cell boundary, not by more of another word.
        let follows = hay.get(i + m).copied();
        if follows.is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        out.push((i, i + m));
    }
    out
}

fn is_newline(b: u8) -> bool {
    b == b'\r' || b == b'\n'
}

/// The byte length of a wrap decoration (space, tab, `|` or a box drawing
/// character) that ends just before `end`, if there is one.
fn decoration_before(bytes: &[u8], end: usize) -> Option<usize> {
    if end >= 1 && matches!(bytes[end - 1], b' ' | b'\t' | b'|' | b'>') {
        return Some(1);
    }
    (end >= 3 && is_box(&bytes[end - 3..end])).then_some(3)
}

fn decoration_after(bytes: &[u8], start: usize) -> Option<usize> {
    if start < bytes.len() && matches!(bytes[start], b' ' | b'\t' | b'|' | b'>') {
        return Some(1);
    }
    (start + 3 <= bytes.len() && is_box(&bytes[start..start + 3])).then_some(3)
}

/// U+2500 to U+257F, box drawing.
fn is_box(b: &[u8]) -> bool {
    b[0] == 0xe2 && (b[1] == 0x94 || b[1] == 0x95) && (0x80..=0xbf).contains(&b[2])
}

/// The view indices left once line breaks, escape-sequence gaps and the
/// wrap decorations around them are taken out.
fn dewrap(bytes: &[u8], positions: &[usize]) -> Vec<usize> {
    let n = bytes.len();
    let mut drop = vec![false; n];
    let mut breaks = Vec::new();
    let mut i = 0;
    while i < n {
        if is_newline(bytes[i]) {
            let mut j = i;
            while j < n && is_newline(bytes[j]) {
                drop[j] = true;
                j += 1;
            }
            breaks.push((i, j));
            i = j;
        } else {
            if i > 0 && positions[i] != positions[i - 1] + 1 && !is_newline(bytes[i - 1]) {
                breaks.push((i, i));
            }
            i += 1;
        }
    }
    for (left, right) in breaks {
        let mut k = left;
        for _ in 0..256 {
            let Some(len) = decoration_before(bytes, k) else {
                break;
            };
            k -= len;
            drop[k..k + len].iter_mut().for_each(|d| *d = true);
        }
        let mut k = right;
        for _ in 0..256 {
            let Some(len) = decoration_after(bytes, k) else {
                break;
            };
            drop[k..k + len].iter_mut().for_each(|d| *d = true);
            k += len;
        }
    }
    (0..n).filter(|&i| !drop[i]).collect()
}

/// `bytes` with `%XX` decoded (lowercased), and for each decoded byte the
/// view index range it came from.
fn percent_decode(bytes: &[u8]) -> (Vec<u8>, Vec<(usize, usize)>) {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut groups = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(((h * 16 + l) as u8).to_ascii_lowercase());
                groups.push((i, i + 3));
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        groups.push((i, i + 1));
        i += 1;
    }
    (out, groups)
}

/// The owner and repository parts (view byte ranges) of git hosting URLs
/// (`github.com:owner/repo`, `https://gitlab.com/owner/repo`, bitbucket.org)
/// and the account of `gh auth status` (`Logged in to github.com account
/// owner`, or `as owner`), as `(owner, repo)`. A trailing `.git` is not
/// part of the repository name.
type Range = (usize, usize);
fn git_host_parts(bytes: &[u8]) -> Vec<(Option<Range>, Option<Range>)> {
    let p = patterns();
    let mut out: Vec<(Option<Range>, Option<Range>)> = p
        .git_host
        .captures_iter(bytes)
        .map(|c| {
            let owner = c.get(1).map(|m| (m.start(), m.end()));
            let repo = c.get(2).map(|m| {
                let end = if bytes[m.start()..m.end()].ends_with(b".git") {
                    m.end() - 4
                } else {
                    m.end()
                };
                (m.start(), end)
            });
            (owner, repo)
        })
        .collect();
    out.extend(
        p.git_account
            .captures_iter(bytes)
            .filter_map(|c| c.get(1))
            .map(|m| (Some((m.start(), m.end())), None)),
    );
    out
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
    fn replace(&mut self, start: usize, end: usize, category: Category) {
        let indices: Vec<usize> = (start..end).collect();
        self.replace_indices(&indices, category);
    }

    /// Replace the view bytes at `indices` (whole characters, in order) and
    /// count it, unless every byte there was already replaced.
    fn replace_indices(&mut self, indices: &[usize], category: Category) {
        // The combining marks on the last character go with it, so every
        // replacement ends where a character with its marks ends.
        let mut extended;
        let mut indices = indices;
        if let Some(&last) = indices.last() {
            let end = marks_end(&self.bytes, last + 1);
            if end > last + 1 {
                extended = indices.to_vec();
                extended.extend(last + 1..end);
                indices = &extended;
            }
        }
        if indices.is_empty() || indices.iter().all(|&k| self.done[self.positions[k]]) {
            return;
        }
        let original_bytes: Vec<u8> = indices.iter().map(|&k| self.bytes[k]).collect();
        let original = String::from_utf8_lossy(&original_bytes).into_owned();
        let new = fill_bytes(&original_bytes, category);
        debug_assert_eq!(new.len(), indices.len());
        for (&k, &nb) in indices.iter().zip(&new) {
            let p = self.positions[k];
            if !self.done[p] {
                self.out[p] = nb;
                self.done[p] = true;
            }
        }
        self.report
            .record(category, original, self.positions[indices[0]]);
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

    /// Tokens, literals and their pieces, then the other shapes, over the
    /// whole view.
    fn general(&mut self, secrets: &Secrets, kind: ViewKind) {
        let p = patterns();
        // Tokens first, so a piece of a name inside a key does not keep the
        // key from being recognised.
        // Tokens with a known prefix: the prefix stays, the rest goes.
        for m in captures(&p.prefixed, &self.bytes, 2) {
            self.replace(m.0, m.1, Category::Token);
        }
        for m in captures(&p.long_run, &self.bytes, 0) {
            // A run that overlaps a replacement already made (the prefix of
            // a prefixed token, say) is left to that replacement.
            let touched = self.positions[m.0..m.1].iter().any(|&p| self.done[p]);
            if !touched && looks_like_token(&self.bytes[m.0..m.1]) {
                self.replace(m.0, m.1, Category::Token);
            }
        }
        for hit in literal_hits(&self.bytes, self.positions, kind, secrets) {
            let category = secrets.literals[hit.literal].0;
            self.replace_indices(&hit.indices, category);
        }
        // Sensitive literals and their pieces, anywhere in the view:
        // escape sequences are taken out, so a piece split by one is found,
        // and a piece cut off by one is a piece all the same. Combining
        // marks between the characters are ignored, and replaced with them.
        let pieces = piece_map(secrets);
        let lower = self.bytes.to_ascii_lowercase();
        for (s, e, li) in marked_runs(&self.bytes, &pieces, secrets) {
            self.replace(s, e, secrets.literals[li].0);
        }
        if matches!(kind, ViewKind::Cwd | ViewKind::Link) {
            let (dec, groups) = percent_decode(&lower);
            for (s, e, li) in marked_runs(&dec, &pieces, secrets) {
                let (from, to) = (groups[s].0, groups[e - 1].1);
                self.replace(from, to, secrets.literals[li].0);
            }
        }
        for (indices, li) in overstruck_hits(&self.bytes, &pieces, secrets) {
            self.replace_indices(&indices, secrets.literals[li].0);
        }
        for m in captures(&p.email, &self.bytes, 0) {
            // The ssh user of a git host is not anybody's address.
            let ssh = [
                &b"git@github.com"[..],
                b"git@gitlab.com",
                b"git@bitbucket.org",
            ];
            if !ssh.contains(&&self.bytes[m.0..m.1]) {
                self.replace(m.0, m.1, Category::Email);
            }
        }
        for (owner, repo) in git_host_parts(&self.bytes) {
            for (s, e) in [owner, repo].into_iter().flatten() {
                self.replace(s, e, Category::Account);
            }
        }
        for m in captures(&p.project, &self.bytes, 1) {
            self.replace(m.0, m.1, Category::Project);
        }
        for m in captures(&p.project_host, &self.bytes, 1) {
            self.replace(m.0, m.1, Category::Project);
        }
        for m in captures(&p.ipv4, &self.bytes, 0) {
            if is_ipv4(&self.bytes, m) {
                self.replace(m.0, m.1, Category::Address);
            }
        }
        for m in captures(&p.ipv6, &self.bytes, 0) {
            if is_ipv6(&self.bytes, m) {
                self.replace(m.0, m.1, Category::Address);
            }
        }
    }
}

/// A dotted quad with octets up to 255, not part of a longer dotted or
/// numbered run, and not 127.0.0.1 or 0.0.0.0.
fn is_ipv4(bytes: &[u8], (s, e): Range) -> bool {
    // A neighbouring digit, or a `.` that continues with a digit (a longer
    // dotted run such as a version), joins it to more; a full stop does not.
    let digit = |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(u8::is_ascii_digit);
    let dot = |i: Option<usize>| i.and_then(|i| bytes.get(i)) == Some(&b'.');
    let before = s.checked_sub(1);
    if digit(before) || (dot(before) && digit(s.checked_sub(2))) {
        return false;
    }
    if digit(Some(e)) || (dot(Some(e)) && digit(Some(e + 1))) {
        return false;
    }
    let text = &bytes[s..e];
    if text == b"127.0.0.1" || text == b"0.0.0.0" {
        return false;
    }
    text.split(|&b| b == b'.').all(|o| {
        std::str::from_utf8(o)
            .ok()
            .and_then(|o| o.parse::<u16>().ok())
            .is_some_and(|n| n <= 255)
    })
}

/// An IPv6 address or a MAC address: hex groups joined by `:`, with `::`
/// or at least five colons, at least two groups, standing alone (so
/// `std::io` and `10:42:01` are not). `::1` stays.
fn is_ipv6(bytes: &[u8], (s, e): Range) -> bool {
    let joined =
        |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b':' || *b == b'.');
    if joined(s.checked_sub(1).map(|i| &bytes[i])) || joined(bytes.get(e)) {
        return false;
    }
    let text = &bytes[s..e];
    let colons = text.iter().filter(|&&b| b == b':').count();
    let groups = text.split(|&b| b == b':').filter(|g| !g.is_empty()).count();
    let double = find(text, b"::", 0).is_some();
    groups >= 2 && (double || colons >= 5)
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
    git_host: Regex,
    git_account: Regex,
    project_host: Regex,
    ipv4: Regex,
    ipv6: Regex,
    long_run: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        prefixed: Regex::new(
            r"(?-u)(?:^|[^A-Za-z0-9])(ya29\.|AIza|AKIA|ASIA|eyJ|sk-|sk_live_|sk_test_|rk_live_|rk_test_|ghp_|gho_|ghu_|ghs_|ghr_|github_pat_|glpat-|xox[abposr]-)([A-Za-z0-9_.\-]{16,})",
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
        git_host: Regex::new(
            r"(?-u)(?:github\.com|gitlab\.com|bitbucket\.org)[:/]([A-Za-z0-9_.\-]+)(?:/([A-Za-z0-9_.\-]+))?",
        )
        .expect("git host pattern"),
        git_account: Regex::new(
            r"(?-u)(?:github\.com|gitlab\.com|bitbucket\.org) +(?:account|as) +([A-Za-z0-9][A-Za-z0-9_\-]*)",
        )
        .expect("git account pattern"),
        project_host: Regex::new(
            r"(?-u)(?:^|[^A-Za-z0-9\-.])([a-z][a-z0-9\-]{4,28}[a-z0-9])\.(?:web\.app|firebaseapp\.com|firebaseio\.com|appspot\.com|cloudfunctions\.net)",
        )
        .expect("project host pattern"),
        ipv4: Regex::new(r"(?-u)[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}").expect("ipv4 pattern"),
        ipv6: Regex::new(r"(?-u)[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7}").expect("ipv6 pattern"),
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

/// The replacement for `original` (whole characters): same byte length,
/// and every grapheme cluster as wide as before.
fn fill_bytes(original: &[u8], category: Category) -> Vec<u8> {
    let mut fill = Fill::new(category);
    let mut out = Vec::with_capacity(original.len());
    // Split into characters; bytes that are not UTF-8 become letters.
    let mut chars: Vec<Option<char>> = Vec::new();
    let mut k = 0;
    while k < original.len() {
        let len = utf8_len(original[k]).min(original.len() - k);
        match std::str::from_utf8(&original[k..k + len]) {
            Ok(s) => {
                chars.push(s.chars().next());
                k += len;
            }
            Err(_) => {
                chars.push(None);
                k += 1;
            }
        }
    }
    let mut i = 0;
    while i < chars.len() {
        let Some(c) = chars[i] else {
            out.push(fill.letter());
            i += 1;
            continue;
        };
        // The cluster starting here (up to the next non-UTF-8 byte).
        let run: Vec<char> = chars[i..].iter().map_while(|c| *c).collect();
        let (n, width) = kimbo_vt::unicode::grapheme_width(&run);
        let cluster = &run[..n.max(1)];
        // A cluster of several characters (a letter and its combining
        // marks, a joined emoji) becomes one filler of the same width, so
        // no mark is left to show what was there.
        if cluster.len() > 1 && width > 0 {
            let len: usize = cluster.iter().map(|c| c.len_utf8()).sum();
            fill.i += 1;
            out.extend(cluster_fill(len, width));
            i += cluster.len();
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(fill.next(c).encode_utf8(&mut buf).as_bytes());
            i += 1;
        }
    }
    out
}

/// Zero-width characters used to pad a cluster's replacement to its byte
/// length: combining marks of two and three bytes.
const PAD2: char = '\u{300}';
const PAD3: char = '\u{20d0}';

/// A replacement cluster of `len` bytes and `width` columns: one filler
/// character, then combining marks.
fn cluster_fill(len: usize, width: u8) -> Vec<u8> {
    let bases: &[(usize, char)] = if width == 2 {
        &[(4, '\u{20000}'), (3, '\u{ff58}')]
    } else {
        &[(4, '\u{1d431}'), (3, '\u{1e8b}'), (2, '\u{f8}'), (1, 'x')]
    };
    let (blen, base) = bases
        .iter()
        .copied()
        .find(|(b, _)| *b <= len && len - b != 1)
        .expect("a cluster of at least three bytes");
    let mut s = String::from(base);
    let mut rest = len - blen;
    while rest > 0 {
        let pad = if rest == 3 || rest == 5 { PAD3 } else { PAD2 };
        s.push(pad);
        rest -= pad.len_utf8();
    }
    s.into_bytes()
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
    /// do zero-width characters on their own (a mark at the start of a
    /// match, with no letter of the match under it); everything else becomes a letter or a filler
    /// character of the same byte length and width.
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
        for pad in [PAD2, PAD3] {
            assert_eq!(kimbo_vt::unicode::width(pad), 0);
            assert!(kimbo_vt::unicode::props(pad).width_zero_in_grapheme());
        }
    }

    #[test]
    fn cluster_fillers_have_the_length_and_width_asked_for() {
        for width in [1u8, 2] {
            for len in 3..=24 {
                let b = cluster_fill(len, width);
                assert_eq!(b.len(), len);
                let s: Vec<char> = std::str::from_utf8(&b).unwrap().chars().collect();
                assert_eq!(
                    kimbo_vt::unicode::grapheme_width(&s),
                    (s.len(), width),
                    "{s:?}"
                );
            }
        }
    }
}

mod detect;
