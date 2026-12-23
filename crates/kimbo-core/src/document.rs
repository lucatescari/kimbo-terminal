//! A file as a flat list of rows to draw, one below the other, and how
//! Markdown becomes one ([`crate::plain_text`] does it for other text).
//!
//! The file may come from anyone: raw HTML is kept as text, control and
//! bidirectional characters are dropped, and every size a file could blow
//! up (nesting, columns, the length of one row) has a limit. A row knows
//! its place (how deep in lists and quotes) instead of holding other rows,
//! so no nesting makes anything recursive, and a long document can be
//! drawn a screenful at a time.

use std::path::Path;
use std::sync::Arc;

use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, MetadataBlockKind, Options, Parser, Tag, TagEnd,
};

use crate::names::is_bidi_control;

/// The deepest list or quote drawn deeper than its parent.
pub const MAX_DEPTH: usize = 8;
/// Table columns past this are left out.
pub const MAX_COLUMNS: usize = 24;
/// A longer run of text goes on in the next row, at a space.
pub const MAX_TEXT: usize = 8_000;
/// A longer code block goes on in the next row, looking like one.
pub const CODE_LINES: usize = 100;
/// Rows past this are left out ([`Document::truncated`]).
pub const MAX_ROWS: usize = 50_000;

/// A run of text with its marks.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Where it leads, as the file says ([`link_to`]).
    pub link: Option<String>,
}

/// What stands before the first row of a list item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// One column of a table: its alignment and its share of the width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    pub align: Align,
    pub weight: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Level 1 to 6.
    Heading(u8, Vec<Span>),
    Text(Vec<Span>),
    /// Lines of a code block; `whole` is all of it, for copying.
    Code {
        language: Option<String>,
        text: String,
        whole: Arc<str>,
        first: bool,
        last: bool,
    },
    TableRow {
        columns: Arc<[Column]>,
        cells: Vec<Vec<Span>>,
        head: bool,
        last: bool,
    },
    Image {
        src: String,
        alt: String,
    },
    Rule,
    /// A line of a file that is not Markdown. A very long one goes on in
    /// the next row, which is not its `first`.
    Line {
        text: String,
        first: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    /// How many lists it is in.
    pub indent: usize,
    /// How many quotes it is in.
    pub quotes: usize,
    pub marker: Option<Marker>,
    /// It follows the row above without a paragraph's space.
    pub tight: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub rows: Vec<Row>,
    /// The file had more than [`MAX_ROWS`] rows.
    pub truncated: bool,
    /// The number of each row's line, for a file shown line by line; empty
    /// for Markdown. Not in the row: a new line would make every row below
    /// it another one.
    pub lines: Vec<u32>,
}

impl Document {
    /// The row line `number` begins at, the last line for one past the end.
    pub fn row_of_line(&self, number: u32) -> Option<usize> {
        let row = self.lines.partition_point(|line| *line < number);
        let last = *self.lines.last()?;
        Some(if row < self.lines.len() {
            row
        } else {
            self.lines.partition_point(|line| *line < last)
        })
    }

    /// The row of the heading `#anchor` points at, by GitHub's rule for
    /// the names of headings.
    pub fn heading(&self, anchor: &str) -> Option<usize> {
        let mut seen = std::collections::HashMap::<String, usize>::new();
        self.rows.iter().position(|row| {
            let Kind::Heading(_, spans) = &row.kind else {
                return false;
            };
            let slug = slug(spans);
            let count = seen.entry(slug.clone()).or_default();
            let name = match *count {
                0 => slug,
                n => format!("{slug}-{n}"),
            };
            *count += 1;
            name == anchor.to_lowercase()
        })
    }
}

fn slug(spans: &[Span]) -> String {
    spans
        .iter()
        .flat_map(|span| span.text.chars())
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

/// Whether a file of this name is Markdown.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["md", "markdown", "mdown", "mkd"].contains(&&*e.to_ascii_lowercase()))
}

/// Where a link of a document leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// A heading of the same document.
    Heading(String),
    /// Anything with a scheme; whoever opens it checks which one.
    Url(String),
    /// A file, from the document's folder unless absolute, and the heading
    /// in it.
    File(String, Option<String>),
}

/// What `link`, as written in a document, points at. `None` for nothing
/// and for `//host/path`, which means a web address only in a web page.
pub fn link_to(link: &str) -> Option<Destination> {
    let link = link.trim();
    if link.is_empty() || link.starts_with("//") {
        return None;
    }
    if let Some(heading) = link.strip_prefix('#') {
        return Some(Destination::Heading(percent_decoded(heading)));
    }
    let scheme = link.split_once(':').map(|(scheme, _)| scheme);
    let is_scheme = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    };
    if scheme.is_some_and(is_scheme) {
        return Some(Destination::Url(link.to_owned()));
    }
    let (path, heading) = match link.split_once('#') {
        Some((path, heading)) => (path, Some(percent_decoded(heading))),
        None => (link, None),
    };
    Some(Destination::File(percent_decoded(path), heading))
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `text` without the characters that could hide or reorder what it says.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_bidi_control(*c)))
        .collect()
}

pub fn parse(markdown: &str) -> Document {
    let markdown = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut build = Build::default();
    for event in Parser::new_ext(markdown, options) {
        build.event(event);
        if build.document.rows.len() > MAX_ROWS {
            build.document.rows.truncate(MAX_ROWS);
            build.document.truncated = true;
            return build.document;
        }
    }
    build.end_text();
    build.document
}

#[derive(Default)]
struct Build {
    document: Document,
    spans: Vec<Span>,
    heading: Option<u8>,
    /// Each open list: the number of its next item, if it counts.
    lists: Vec<Option<u64>>,
    quotes: usize,
    /// For the next row: the item it begins.
    marker: Option<Marker>,
    bold: usize,
    italic: usize,
    strike: usize,
    link: Option<String>,
    /// The image being read: its source and description.
    image: Option<(String, String)>,
    /// The code block being read: its language and text.
    code: Option<(Option<String>, String)>,
    table: Option<Table>,
}

struct Table {
    aligns: Vec<Align>,
    rows: Vec<Vec<Vec<Span>>>,
    cells: Vec<Vec<Span>>,
}

impl Build {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match &mut self.code {
                Some((_, code)) => code.push_str(&text),
                None => self.span(&text, false),
            },
            Event::Code(text) => self.span(&text, true),
            Event::Html(text) | Event::InlineHtml(text) => self.span(&text, false),
            Event::SoftBreak => self.span(" ", false),
            Event::HardBreak => self.span("\n", false),
            Event::Rule => {
                self.end_text();
                self.push(Kind::Rule);
            }
            Event::TaskListMarker(done) => self.marker = Some(Marker::Task(done)),
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.end_text();
                self.heading = Some(level_number(level));
            }
            Tag::BlockQuote(_) => {
                self.end_text();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                self.end_text();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split([' ', ',', '{'])
                        .next()
                        .map(clean)
                        .filter(|l| !l.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((language, String::new()));
            }
            Tag::MetadataBlock(MetadataBlockKind::YamlStyle) => {
                self.code = Some((Some("yaml".into()), String::new()));
            }
            Tag::List(first) => {
                self.end_text();
                self.lists.push(first);
            }
            Tag::Item => {
                self.end_text();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(next)) => {
                        let number = *next;
                        *next = next.saturating_add(1);
                        Marker::Number(number)
                    }
                    _ => Marker::Bullet,
                });
            }
            Tag::Table(aligns) => {
                self.end_text();
                self.table = Some(Table {
                    aligns: aligns.iter().take(MAX_COLUMNS).map(align).collect(),
                    rows: Vec::new(),
                    cells: Vec::new(),
                });
            }
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.italic += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.link = Some(clean(&dest_url)),
            Tag::Image { dest_url, .. } => self.image = Some((clean(&dest_url), String::new())),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::HtmlBlock | TagEnd::Item => {
                self.end_text();
                if matches!(tag, TagEnd::Item) && self.marker.is_some() {
                    self.push(Kind::Text(Vec::new()));
                }
            }
            TagEnd::BlockQuote(_) => {
                self.end_text();
                self.quotes = self.quotes.saturating_sub(1);
            }
            TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => self.end_code(),
            TagEnd::List(_) => {
                self.end_text();
                self.lists.pop();
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.spans);
                if let Some(table) = &mut self.table {
                    table.cells.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    let mut cells = std::mem::take(&mut table.cells);
                    cells.resize(table.aligns.len(), Vec::new());
                    table.rows.push(cells);
                }
            }
            TagEnd::Table => self.end_table(),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::Image => self.end_image(),
            _ => {}
        }
    }

    fn span(&mut self, text: &str, code: bool) {
        let text = clean(text);
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(&text);
            return;
        }
        let span = Span {
            text,
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code,
            link: self.link.clone(),
        };
        match self.spans.last_mut() {
            Some(last) if same_marks(last, &span) => last.text.push_str(&span.text),
            _ => self.spans.push(span),
        }
    }

    /// Ends the running text, if any, as a heading or a paragraph.
    fn end_text(&mut self) {
        if self.table.is_some() {
            return;
        }
        let heading = self.heading.take();
        let spans = trimmed(std::mem::take(&mut self.spans));
        if spans.is_empty() {
            return;
        }
        match heading {
            Some(level) => self.push(Kind::Heading(level, spans)),
            None => {
                for (i, part) in parts(spans).into_iter().enumerate() {
                    self.push(Kind::Text(part));
                    if i > 0 {
                        self.tighten();
                    }
                }
            }
        }
    }

    /// A picture in a paragraph gets a row of its own; in a table or a
    /// heading only its description fits.
    fn end_image(&mut self) {
        let Some((src, alt)) = self.image.take() else {
            return;
        };
        if self.table.is_some() || self.heading.is_some() {
            self.span(&alt, false);
            return;
        }
        self.end_text();
        self.push(Kind::Image { src, alt });
    }

    fn end_code(&mut self) {
        let Some((language, text)) = self.code.take() else {
            return;
        };
        let text = clean(&text);
        let whole: Arc<str> = text.trim_end_matches('\n').into();
        let lines: Vec<&str> = whole.split('\n').collect();
        let chunks = lines.chunks(CODE_LINES);
        let count = chunks.len();
        for (i, chunk) in chunks.enumerate() {
            self.push(Kind::Code {
                language: language.clone(),
                text: chunk.join("\n"),
                whole: whole.clone(),
                first: i == 0,
                last: i + 1 == count,
            });
            if i > 0 {
                self.tighten();
            }
        }
    }

    fn end_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        let columns: Arc<[Column]> = table
            .aligns
            .iter()
            .enumerate()
            .map(|(i, align)| Column {
                align: *align,
                weight: weight(table.rows.iter().map(|row| &row[i])),
            })
            .collect();
        let count = table.rows.len();
        for (i, cells) in table.rows.into_iter().enumerate() {
            self.push(Kind::TableRow {
                columns: columns.clone(),
                cells,
                head: i == 0,
                last: i + 1 == count,
            });
            if i > 0 {
                self.tighten();
            }
        }
    }

    fn push(&mut self, kind: Kind) {
        let marker = self.marker.take();
        self.document.rows.push(Row {
            kind,
            indent: self.lists.len().min(MAX_DEPTH),
            quotes: self.quotes.min(MAX_DEPTH),
            marker,
            tight: marker.is_some() && self.document.rows.last().is_some_and(|r| r.indent > 0),
        });
    }

    /// The last row goes on from the one above it.
    fn tighten(&mut self) {
        if let Some(row) = self.document.rows.last_mut() {
            row.tight = true;
        }
    }
}

fn level_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn align(align: &Alignment) -> Align {
    match align {
        Alignment::None | Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

/// The space around a cell's text, in characters.
const CELL_WEIGHT: u16 = 5;
const MIN_WEIGHT: usize = 4;
const MAX_WEIGHT: usize = 36;

/// A column's share of the width: its longest cell, within limits that
/// keep a short column readable beside one full of prose.
fn weight<'a>(cells: impl Iterator<Item = &'a Vec<Span>>) -> u16 {
    let longest = cells
        .map(|cell| cell.iter().map(|s| s.text.chars().count()).sum::<usize>())
        .max()
        .unwrap_or(0);
    longest.clamp(MIN_WEIGHT, MAX_WEIGHT) as u16 + CELL_WEIGHT
}

fn same_marks(a: &Span, b: &Span) -> bool {
    (a.bold, a.italic, a.strike, a.code, &a.link) == (b.bold, b.italic, b.strike, b.code, &b.link)
}

/// `spans` without space at either end; nothing when that is all there is.
fn trimmed(mut spans: Vec<Span>) -> Vec<Span> {
    while spans.last().is_some_and(|s| s.text.trim().is_empty()) {
        spans.pop();
    }
    let blank = spans
        .iter()
        .take_while(|s| s.text.trim().is_empty())
        .count();
    spans.drain(..blank);
    if let Some(last) = spans.last_mut() {
        last.text.truncate(last.text.trim_end().len());
    }
    if let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    spans
}

/// `spans` in parts of at most [`MAX_TEXT`] bytes, cut after a space where
/// there is one.
fn parts(spans: Vec<Span>) -> Vec<Vec<Span>> {
    let mut parts = vec![Vec::new()];
    let mut room = MAX_TEXT;
    for mut span in spans {
        while span.text.len() > room {
            let mut end = room;
            while !span.text.is_char_boundary(end) {
                end -= 1;
            }
            let cut = span.text[..end].rfind(' ').map_or(end, |space| space + 1);
            let rest = span.text.split_off(cut);
            let head = std::mem::replace(&mut span.text, rest);
            if let Some(part) = parts.last_mut().filter(|_| !head.is_empty()) {
                part.push(Span {
                    text: head,
                    ..span.clone()
                });
            }
            parts.push(Vec::new());
            room = MAX_TEXT;
        }
        room -= span.text.len();
        if let Some(part) = parts.last_mut() {
            part.push(span);
        }
    }
    parts.retain(|part| !part.is_empty());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Vec<Span> {
        vec![Span {
            text: text.into(),
            ..Span::default()
        }]
    }

    fn row(kind: Kind) -> Row {
        Row {
            kind,
            indent: 0,
            quotes: 0,
            marker: None,
            tight: false,
        }
    }

    fn texts(document: &Document) -> Vec<String> {
        let join = |spans: &[Span]| spans.iter().map(|s| s.text.as_str()).collect::<String>();
        document
            .rows
            .iter()
            .map(|row| match &row.kind {
                Kind::Heading(_, spans) | Kind::Text(spans) => join(spans),
                Kind::Code { text, .. } => text.clone(),
                Kind::TableRow { cells, .. } => {
                    cells.iter().map(|c| join(c)).collect::<Vec<_>>().join("|")
                }
                Kind::Image { src, alt } => format!("{alt}<{src}>"),
                Kind::Rule => "---".into(),
                Kind::Line { text, .. } => text.clone(),
            })
            .collect()
    }

    #[test]
    fn headings_paragraphs_and_rules() {
        let document = parse("# Plan\nfirst\nline  \nbroken\n\n---\n### Part\n");
        assert_eq!(
            document.rows,
            [
                row(Kind::Heading(1, plain("Plan"))),
                row(Kind::Text(plain("first line\nbroken"))),
                row(Kind::Rule),
                row(Kind::Heading(3, plain("Part"))),
            ]
        );
    }

    #[test]
    fn marks_and_links() {
        let document = parse("a **b *c*** ~~d~~ `e` [f](g.md)");
        let Kind::Text(spans) = &document.rows[0].kind else {
            panic!("a paragraph");
        };
        let marked = |text: &str| spans.iter().find(|s| s.text == text).expect(text).clone();
        assert!(marked("b ").bold && !marked("b ").italic);
        assert!(marked("c").bold && marked("c").italic);
        assert!(marked("d").strike && marked("e").code);
        assert_eq!(marked("f").link.as_deref(), Some("g.md"));
    }

    #[test]
    fn lists_keep_their_place() {
        let document = parse("3. three\n4. four\n   - [x] done\n   - [ ] open\n\n     more\n");
        let places: Vec<_> = document
            .rows
            .iter()
            .map(|r| (r.indent, r.marker, r.tight))
            .collect();
        assert_eq!(texts(&document), ["three", "four", "done", "open", "more"]);
        assert_eq!(
            places,
            [
                (1, Some(Marker::Number(3)), false),
                (1, Some(Marker::Number(4)), true),
                (2, Some(Marker::Task(true)), true),
                (2, Some(Marker::Task(false)), true),
                (2, None, false),
            ]
        );
    }

    #[test]
    fn an_empty_item_still_shows_its_marker() {
        let document = parse("-\n- b\n");
        assert_eq!(texts(&document), ["", "b"]);
        assert_eq!(document.rows[0].marker, Some(Marker::Bullet));
    }

    #[test]
    fn code_keeps_its_lines_and_language() {
        let document = parse("> ```rust,ignore\n> fn a() {\n>     b\n> }\n> ```\n");
        let Kind::Code {
            language,
            text,
            first,
            last,
            ..
        } = &document.rows[0].kind
        else {
            panic!("a code block");
        };
        assert_eq!(language.as_deref(), Some("rust"));
        assert_eq!(text, "fn a() {\n    b\n}");
        assert!(*first && *last);
        assert_eq!(document.rows[0].quotes, 1);
    }

    #[test]
    fn long_code_is_drawn_in_parts_and_copied_whole() {
        let code = "x\n".repeat(250);
        let document = parse(&format!("```\n{code}```\n"));
        let parts: Vec<_> = document
            .rows
            .iter()
            .map(|row| match &row.kind {
                Kind::Code {
                    text,
                    whole,
                    first,
                    last,
                    ..
                } => (text.lines().count(), whole.lines().count(), *first, *last),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            parts,
            [
                (100, 250, true, false),
                (100, 250, false, false),
                (50, 250, false, true)
            ]
        );
    }

    #[test]
    fn tables_have_one_row_each() {
        let document = parse("| a | long heading |\n|---|--:|\n| 1 | `2` |\n| 3 |\n");
        assert_eq!(texts(&document), ["a|long heading", "1|2", "3|"]);
        let Kind::TableRow {
            columns,
            head,
            last,
            ..
        } = &document.rows[0].kind
        else {
            panic!("a table");
        };
        assert!(*head && !*last);
        assert_eq!(
            columns.as_ref(),
            [
                Column {
                    align: Align::Left,
                    weight: 9
                },
                Column {
                    align: Align::Right,
                    weight: 17
                }
            ]
        );
    }

    #[test]
    fn front_matter_is_code() {
        let document = parse("---\nname: x\n---\n# T\n");
        assert_eq!(texts(&document), ["name: x", "T"]);
        assert!(matches!(&document.rows[0].kind, Kind::Code { language, .. }
            if language.as_deref() == Some("yaml")));
    }

    #[test]
    fn a_picture_gets_its_own_row() {
        let document = parse("before ![a cat](cat.png) after");
        assert_eq!(texts(&document), ["before", "a cat<cat.png>", "after"]);
    }

    #[test]
    fn html_stays_text_and_hidden_characters_go() {
        let document =
            parse("<script>alert(1)</script>\n\na <b>c</b>\u{202e}\u{7}\n\n[x](a\u{202e}b)");
        assert_eq!(
            texts(&document),
            ["<script>alert(1)</script>", "a <b>c</b>", "x"]
        );
        let Kind::Text(spans) = &document.rows[2].kind else {
            panic!("a link");
        };
        assert_eq!(spans[0].link.as_deref(), Some("ab"));
    }

    #[test]
    fn nothing_grows_without_limit() {
        let deep = parse(&format!("{} x", ">".repeat(5_000)));
        assert!(deep.rows.iter().all(|r| r.quotes <= MAX_DEPTH));
        let nested: String = (0..60)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect();
        assert!(parse(&nested).rows.iter().all(|r| r.indent <= MAX_DEPTH));

        let long = parse(&"wörd ".repeat(10_000));
        assert!(long.rows.len() > 6);
        assert!(texts(&long).iter().all(|t| t.len() <= MAX_TEXT));
        assert_eq!(texts(&long).concat().matches("wörd").count(), 10_000);
        assert!(texts(&parse(&"ö".repeat(20_000)))
            .iter()
            .all(|t| t.len() <= MAX_TEXT));

        let many = parse(&"---\n\n".repeat(MAX_ROWS + 10));
        assert!(many.truncated);
        assert_eq!(many.rows.len(), MAX_ROWS);

        let wide = format!("|{}\n|{}\n", "a|".repeat(500), "-|".repeat(500));
        let Kind::TableRow { cells, columns, .. } = &parse(&wide).rows[0].kind else {
            panic!("a table");
        };
        assert_eq!((cells.len(), columns.len()), (MAX_COLUMNS, MAX_COLUMNS));
    }

    #[test]
    fn links_lead_somewhere_or_nowhere() {
        let file = |path: &str, heading: Option<&str>| {
            Destination::File(path.into(), heading.map(Into::into))
        };
        assert_eq!(link_to("#a%20b"), Some(Destination::Heading("a b".into())));
        assert_eq!(
            link_to("docs/my%20plan.md"),
            Some(file("docs/my plan.md", None))
        );
        assert_eq!(link_to("../a.md#top"), Some(file("../a.md", Some("top"))));
        assert_eq!(link_to("/etc/hosts"), Some(file("/etc/hosts", None)));
        assert_eq!(
            link_to("javascript:alert(1)"),
            Some(Destination::Url("javascript:alert(1)".into()))
        );
        assert_eq!(link_to("50%.md"), Some(file("50%.md", None)));
        assert_eq!(link_to("//evil.example/x"), None);
        assert_eq!(link_to("  "), None);
    }

    #[test]
    fn anchors_find_their_heading() {
        let document = parse("# A `b`, C!\ntext\n## Same\n## Same\n");
        assert_eq!(document.heading("a-b-c"), Some(0));
        assert_eq!(document.heading("same"), Some(2));
        assert_eq!(document.heading("Same-1"), Some(3));
        assert_eq!(document.heading("none"), None);
    }

    #[test]
    fn markdown_goes_by_the_name() {
        assert!(is_markdown(Path::new("/a/README.MD")));
        assert!(is_markdown(Path::new("x.markdown")));
        assert!(!is_markdown(Path::new("/a/md")) && !is_markdown(Path::new("a.md.sh")));
    }
}
