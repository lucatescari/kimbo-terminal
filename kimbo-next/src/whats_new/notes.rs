//! The notes file: one entry per `## <version>` heading, an optional
//! ` · <date>` after it, and a small Markdown subset inside. Text before
//! the first entry is the owner's and is ignored. A paragraph of its own
//! that starts with `Kimbo:` is not shown as text: it is what Kimbo says
//! about the version in the What's new bubble ([`Entry::kimbo`]).

/// One version's notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub version: String,
    pub date: Option<String>,
    /// Kimbo's line for the bubble (`Kimbo: I got a new look!`), without
    /// the `Kimbo:`; the first one of the entry counts.
    pub kimbo: Option<String>,
    pub blocks: Vec<Block>,
}

/// The prefix of an entry's Kimbo line.
pub const KIMBO_PREFIX: &str = "Kimbo:";

/// What the bubble shows of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The entry's first paragraph.
    pub lead: Option<Vec<Span>>,
    /// Its first list, at most `max` items.
    pub points: Vec<Vec<Span>>,
    /// The list had more items than were kept, or the entry has more than
    /// a lead and one list (pictures, headings, more text).
    pub more: bool,
}

impl Entry {
    /// The bubble's short version of this entry: its first paragraph and
    /// the first `max` items of its first list.
    pub fn summary(&self, max: usize) -> Summary {
        let mut lead = None;
        let mut points = Vec::new();
        let mut more = false;
        for block in &self.blocks {
            match block {
                Block::Paragraph(spans) if lead.is_none() && points.is_empty() => {
                    lead = Some(spans.clone());
                }
                Block::Bullets(items) if points.is_empty() => {
                    more |= items.len() > max;
                    points = items.iter().take(max).cloned().collect();
                }
                _ => more = true,
            }
        }
        Summary { lead, points, more }
    }
}

/// A block of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Span>),
    /// A `###` (or deeper) heading inside an entry.
    Heading(Vec<Span>),
    /// A `-` list: each item's spans.
    Bullets(Vec<Vec<Span>>),
    /// An image on its own line; `src` is relative to `whats-new/`.
    Image {
        src: String,
        alt: String,
    },
}

/// A run of text with its marks.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub code: bool,
    pub link: Option<String>,
}

/// The entries of `md`, in file order. A `##` heading that is not a
/// version starts a section that is skipped; a repeated version keeps its
/// first entry. Anything outside the subset is kept as plain text.
pub fn parse(md: &str) -> Vec<Entry> {
    let md = md
        .strip_prefix('\u{feff}')
        .unwrap_or(md)
        .replace("\r\n", "\n");
    let mut p = Parse::default();
    for event in Parser::new(&md) {
        p.event(event);
    }
    p.finish_entry();
    p.entries
}

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

/// The parse's state between events.
#[derive(Default)]
struct Parse {
    entries: Vec<Entry>,
    /// The entry being filled; `None` before the first entry and in a
    /// skipped section.
    entry: Option<Entry>,
    /// The spans of the block being read.
    spans: Vec<Span>,
    bold: usize,
    link: Option<String>,
    /// Inside a `##` heading: its text.
    entry_heading: Option<String>,
    /// Inside a `###` (or other non-entry) heading.
    heading: bool,
    /// The items of the list being read, and whether one is open.
    items: Option<Vec<Vec<Span>>>,
    in_item: bool,
    /// The image being read: its source and alt text.
    image: Option<(String, String)>,
    /// The images of the paragraph being read.
    para_images: Vec<(String, String)>,
}

impl Parse {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                if level == HeadingLevel::H2 && !self.in_item {
                    self.finish_entry();
                    self.entry_heading = Some(String::new());
                } else {
                    self.heading = true;
                    self.spans.clear();
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(head) = self.entry_heading.take() {
                    self.start_entry(&head);
                } else {
                    self.heading = false;
                    let spans = std::mem::take(&mut self.spans);
                    self.push_block(Block::Heading(spans));
                }
            }
            Event::Start(Tag::Paragraph) | Event::Start(Tag::CodeBlock(_)) => {
                if self.in_item {
                    self.text(" ");
                } else {
                    self.spans.clear();
                    self.para_images.clear();
                }
            }
            Event::End(TagEnd::Paragraph) | Event::End(TagEnd::CodeBlock) => {
                if !self.in_item {
                    self.end_paragraph();
                }
            }
            Event::Start(Tag::List(_)) => {
                if self.items.is_none() {
                    self.items = Some(Vec::new());
                }
            }
            Event::End(TagEnd::List(_)) => {
                // A nested list ends inside its item: the outer one goes on.
                if !self.in_item {
                    if let Some(items) = self.items.take() {
                        self.push_block(Block::Bullets(items));
                    }
                }
            }
            Event::Start(Tag::Item) => {
                if self.in_item {
                    // A nested item: its text goes in a new item.
                    self.end_item();
                }
                self.in_item = true;
                self.spans.clear();
            }
            Event::End(TagEnd::Item) => {
                if self.in_item {
                    self.end_item();
                }
            }
            Event::Start(Tag::Strong) => self.bold += 1,
            Event::End(TagEnd::Strong) => self.bold = self.bold.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => self.link = Some(dest_url.to_string()),
            Event::End(TagEnd::Link) => self.link = None,
            Event::Start(Tag::Image { dest_url, .. }) => {
                self.image = Some((dest_url.to_string(), String::new()));
            }
            Event::End(TagEnd::Image) => {
                if let Some(image) = self.image.take() {
                    self.para_images.push(image);
                }
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => self.text(&t),
            Event::Code(t) => self.span(&t, true),
            Event::SoftBreak | Event::HardBreak => self.text(" "),
            _ => {}
        }
    }

    fn text(&mut self, t: &str) {
        self.span(t, false);
    }

    fn span(&mut self, t: &str, code: bool) {
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(t);
            return;
        }
        if let Some(head) = &mut self.entry_heading {
            head.push_str(t);
            return;
        }
        let span = Span {
            text: t.to_string(),
            bold: self.bold > 0,
            code,
            link: self.link.clone(),
        };
        match self.spans.last_mut() {
            Some(last)
                if last.bold == span.bold && last.code == span.code && last.link == span.link =>
            {
                last.text.push_str(&span.text);
            }
            _ => self.spans.push(span),
        }
    }

    fn end_paragraph(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        let images = std::mem::take(&mut self.para_images);
        let blank = spans.iter().all(|s| s.text.trim().is_empty());
        if blank && !images.is_empty() {
            for (src, alt) in images {
                self.push_block(Block::Image { src, alt });
            }
            return;
        }
        if let Some(last) = spans.last_mut() {
            let trimmed = last.text.trim_end().len();
            last.text.truncate(trimmed);
        }
        spans.retain(|s| !s.text.is_empty());
        if spans.is_empty() {
            return;
        }
        if let Some(line) = kimbo_line(&spans) {
            if let Some(entry) = &mut self.entry {
                if entry.kimbo.is_none() {
                    entry.kimbo = Some(line);
                }
            }
            return;
        }
        self.push_block(Block::Paragraph(spans));
    }

    fn end_item(&mut self) {
        self.in_item = false;
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(first) = spans.first_mut() {
            first.text = first.text.trim_start().to_string();
        }
        if let Some(last) = spans.last_mut() {
            let trimmed = last.text.trim_end().len();
            last.text.truncate(trimmed);
        }
        spans.retain(|s| !s.text.is_empty());
        if let (Some(items), false) = (&mut self.items, spans.is_empty()) {
            items.push(spans);
        }
    }

    fn push_block(&mut self, block: Block) {
        if let Some(entry) = &mut self.entry {
            entry.blocks.push(block);
        }
    }

    fn start_entry(&mut self, head: &str) {
        let (version, date) = match head.split_once('·') {
            Some((v, d)) => (v.trim(), Some(d.trim()).filter(|d| !d.is_empty())),
            None => (head.trim(), None),
        };
        let known = self.entries.iter().any(|e| e.version == version);
        self.entry = (crate::updater::manifest::is_version(version) && !known).then(|| Entry {
            version: version.to_string(),
            date: date.map(str::to_string),
            kimbo: None,
            blocks: Vec::new(),
        });
    }

    fn finish_entry(&mut self) {
        if let Some(entry) = self.entry.take() {
            self.entries.push(entry);
        }
    }
}

/// The text after `Kimbo:` when `spans` is a Kimbo line: plain text that
/// starts with the prefix and says something after it.
fn kimbo_line(spans: &[Span]) -> Option<String> {
    let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
    let rest = plain.trim_start().strip_prefix(KIMBO_PREFIX)?.trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "## 2.0.0-unstable.6 · 2026-12-18\nTab dots now breathe smoothly.\n\n![The new key caps](images/key-caps.png)\n\n- **Key caps** are easier to read.\n\n## 2.0.0-unstable.5\nOlder.\n";

    fn text(t: &str) -> Span {
        Span {
            text: t.into(),
            ..Span::default()
        }
    }

    fn para(t: &str) -> Block {
        Block::Paragraph(vec![text(t)])
    }

    #[test]
    fn entries_split_on_level_two_headings() {
        let e = parse(SAMPLE);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].version, "2.0.0-unstable.6");
        assert_eq!(e[0].date.as_deref(), Some("2026-12-18"));
        assert_eq!(
            e[0].blocks,
            [
                para("Tab dots now breathe smoothly."),
                Block::Image {
                    src: "images/key-caps.png".into(),
                    alt: "The new key caps".into()
                },
                Block::Bullets(vec![vec![
                    Span {
                        text: "Key caps".into(),
                        bold: true,
                        ..Span::default()
                    },
                    text(" are easier to read."),
                ]]),
            ]
        );
        assert_eq!(e[1].version, "2.0.0-unstable.5");
        assert_eq!(e[1].date, None);
        assert_eq!(e[1].blocks, [para("Older.")]);
    }

    #[test]
    fn text_before_the_first_entry_is_ignored() {
        let e = parse("# Owner notes\nhello\n## 1.2.3\nx");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].version, "1.2.3");
        assert_eq!(e[0].blocks, [para("x")]);
    }

    #[test]
    fn a_heading_that_is_not_a_version_is_skipped() {
        let e = parse("## Notes\nx\n## 1.2.3\ny\n## 1.2.3\nz");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].version, "1.2.3");
        assert_eq!(e[0].blocks, [para("y")]);
    }

    /// The notes the repository ships parse: the unstable file has its
    /// entries, and the owner's text above them is not one.
    #[test]
    fn the_shipped_notes_parse() {
        let unstable = parse(include_str!("../../../whats-new/unstable.md"));
        assert!(!unstable.is_empty());
        assert!(unstable.iter().all(|e| e.version.starts_with("2.")));
        let stable = parse(include_str!("../../../whats-new/stable.md"));
        assert!(stable.iter().all(|e| e.version.starts_with("2.")));
    }

    /// Image lines with no blank line between them are one Markdown
    /// paragraph: each still becomes an image.
    #[test]
    fn consecutive_image_lines_each_show() {
        let e = parse("## 1.0.0\n![a](images/a.png)\n![b](images/b.png)\n");
        assert_eq!(
            e[0].blocks,
            [
                Block::Image {
                    src: "images/a.png".into(),
                    alt: "a".into()
                },
                Block::Image {
                    src: "images/b.png".into(),
                    alt: "b".into()
                },
            ]
        );
    }

    #[test]
    fn crlf_and_bom_parse() {
        let crlf = format!("\u{feff}{}", SAMPLE.replace('\n', "\r\n"));
        assert_eq!(parse(&crlf), parse(SAMPLE));
        assert_eq!(parse(&crlf).len(), 2);
    }

    #[test]
    fn subset_marks_and_unknown_blocks() {
        let md = "## 1.0.0\n### Sub\n\nSee `x` [here](https://a.b).\n\n```\nlet a = 1;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nHi <b>there</b>\n";
        let e = parse(md);
        let b = &e[0].blocks;
        assert_eq!(b[0], Block::Heading(vec![text("Sub")]));
        assert_eq!(
            b[1],
            Block::Paragraph(vec![
                text("See "),
                Span {
                    text: "x".into(),
                    code: true,
                    ..Span::default()
                },
                text(" "),
                Span {
                    text: "here".into(),
                    link: Some("https://a.b".into()),
                    ..Span::default()
                },
                text("."),
            ])
        );
        assert_eq!(b[2], para("let a = 1;"));
        let Block::Paragraph(table) = &b[3] else {
            panic!("table: {:?}", b[3])
        };
        let flat: String = table.iter().map(|s| s.text.as_str()).collect();
        assert!(flat.contains('a') && flat.contains('2'), "{flat:?}");
        assert_eq!(b[4], para("Hi <b>there</b>"));
    }

    #[test]
    fn a_kimbo_line_is_kept_apart_and_not_shown() {
        let e = parse("## 2.0.0-unstable.7\nKimbo: I got a new look!\n\nKimbo has a new look.\n\nKimbo: a second one\n");
        assert_eq!(e[0].kimbo.as_deref(), Some("I got a new look!"));
        assert_eq!(
            e[0].blocks,
            vec![para("Kimbo has a new look.")],
            "neither Kimbo line is a block"
        );
        let none = parse("## 1.0.0\nKimbo has a new look.\n\nKimbo:\n");
        assert_eq!(none[0].kimbo, None, "an empty Kimbo line says nothing");
    }

    #[test]
    fn summary_is_the_lead_and_the_first_points() {
        let e = parse("## 1.0.0\nLead.\n\n- one\n- two\n- three\n\n![pic](images/p.png)\n");
        let s = e[0].summary(2);
        assert_eq!(s.lead, Some(vec![text("Lead.")]));
        assert_eq!(s.points, vec![vec![text("one")], vec![text("two")]]);
        assert!(s.more, "a third point and a picture are left out");
        let short = parse("## 1.0.0\nLead.\n\n- one\n")[0].summary(4);
        assert!(!short.more);
    }
}
