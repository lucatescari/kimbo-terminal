//! Everything the search in Settings can find. It is read from what the
//! pages declare ([`pages::groups`]) and the lists they show
//! ([`pages::listed`]), so no page has to be built for it.

use gpui::{App, SharedString};
use kimbo_core::matching::{rank, relevance, Findable};

use super::pages;
use super::setting::Setting;
use super::SettingsPage;

/// Where on a page something is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The page itself.
    Top,
    /// The section with this label.
    Section(&'static str),
    /// The row with this title.
    Row(&'static str),
}

/// One thing to find.
#[derive(Clone)]
pub(super) struct Entry {
    pub page: SettingsPage,
    pub place: Place,
    pub title: SharedString,
    section: Option<&'static str>,
    about: &'static str,
    words: &'static [&'static str],
}

impl Entry {
    fn page(page: SettingsPage) -> Self {
        Entry {
            page,
            place: Place::Top,
            title: page.label().into(),
            section: None,
            about: page.description().unwrap_or_default(),
            words: page.words(),
        }
    }

    /// A setting with a row of its own.
    pub(super) fn setting(
        page: SettingsPage,
        section: Option<&'static str>,
        setting: &Setting,
    ) -> Self {
        Entry {
            page,
            place: Place::Row(setting.title),
            title: setting.title.into(),
            section,
            about: setting.about,
            words: setting.words,
        }
    }

    /// Something inside the content of `section`, which is where it leads.
    pub(super) fn within(
        page: SettingsPage,
        section: &'static str,
        title: impl Into<SharedString>,
        words: &'static [&'static str],
    ) -> Self {
        Entry {
            page,
            place: Place::Section(section),
            title: title.into(),
            section: Some(section),
            about: "",
            words,
        }
    }

    /// Where it is, for people: the page and the section.
    pub(super) fn path(&self) -> String {
        match self.section {
            Some(section) if self.title.as_ref() != section => {
                format!("{} › {section}", self.page.label())
            }
            _ if self.place == Place::Top => "Page".into(),
            _ => self.page.label().into(),
        }
    }
}

/// All of it, in the order of the dialog.
fn entries(cx: &App) -> Vec<Entry> {
    let mut out = Vec::new();
    for page in SettingsPage::ALL {
        out.push(Entry::page(page));
        for group in pages::groups(page) {
            let rows = group.settings.iter();
            out.extend(rows.map(|setting| Entry::setting(page, Some(group.label), setting)));
            out.extend(group.holds.iter().map(|held| Entry {
                about: held.about,
                ..Entry::within(page, group.label, held.title, held.words)
            }));
        }
        out.extend(pages::listed(page, cx));
    }
    out
}

/// What `query` finds, best first.
pub(super) fn search(query: &str, cx: &App) -> Vec<Entry> {
    let entries = entries(cx);
    let scores: Vec<u32> = entries
        .iter()
        .map(|entry| {
            let thing = Findable {
                title: &entry.title,
                words: entry.words,
                path: &[entry.page.label(), entry.section.unwrap_or_default()],
                about: entry.about,
            };
            relevance(query, &thing)
        })
        .collect();
    rank(&scores)
        .into_iter()
        .map(|ix| entries[ix].clone())
        .collect()
}
