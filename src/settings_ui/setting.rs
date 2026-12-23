//! How a page declares what it offers: each setting once, in a group, and
//! the rows and sections drawn from that.

use gpui::{AnyElement, IntoElement, SharedString};

/// A setting as its row names it.
pub(super) struct Setting {
    pub title: &'static str,
    /// The line under the title; empty for none.
    pub about: &'static str,
    /// Words people search it by that it does not show.
    pub words: &'static [&'static str],
}

impl Setting {
    pub(super) const fn new(title: &'static str, about: &'static str) -> Self {
        Setting {
            title,
            about,
            words: &[],
        }
    }

    pub(super) const fn words(mut self, words: &'static [&'static str]) -> Self {
        self.words = words;
        self
    }

    /// Whether `label` names this setting's control.
    pub(super) fn is(&self, label: &str) -> bool {
        self.title == label
    }
}

/// The settings under one label, in the order they are drawn.
#[derive(Clone, Copy)]
pub(super) struct Group {
    pub label: &'static str,
    pub settings: &'static [&'static Setting],
    /// What it offers besides rows, in content of its own.
    pub holds: &'static [Setting],
}

impl Group {
    pub(super) const fn new(label: &'static str, settings: &'static [&'static Setting]) -> Self {
        Group {
            label,
            settings,
            holds: &[],
        }
    }

    pub(super) const fn holding(mut self, holds: &'static [Setting]) -> Self {
        self.holds = holds;
        self
    }
}

/// One row: a setting and its control at the right.
pub(super) struct Row {
    setting: &'static Setting,
    description: Option<SharedString>,
    code: Option<SharedString>,
    control: AnyElement,
}

impl Row {
    pub(super) fn new(setting: &'static Setting, control: impl IntoElement) -> Self {
        Row {
            setting,
            description: (!setting.about.is_empty()).then(|| setting.about.into()),
            code: None,
            control: control.into_any_element(),
        }
    }

    /// Shows `description` in place of the declared one, for one that
    /// changes.
    pub(super) fn describe(mut self, description: Option<SharedString>) -> Self {
        self.description = description;
        self
    }

    /// Shows `code` after the description in Geist Mono 12 (a path).
    pub(super) fn code(mut self, code: impl Into<SharedString>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub(super) fn parts(self) -> RowParts {
        RowParts {
            title: self.setting.title,
            description: self.description,
            code: self.code,
            control: self.control,
        }
    }
}

/// What a row is drawn from.
pub(super) struct RowParts {
    pub title: &'static str,
    pub description: Option<SharedString>,
    pub code: Option<SharedString>,
    pub control: AnyElement,
}

/// A run of rows under an optional label, with optional content of its own
/// (the theme cards) between the label and the rows.
pub struct Section {
    group: Option<Group>,
    body: Option<AnyElement>,
    items: Vec<(&'static str, AnyElement)>,
    rows: Vec<Row>,
    footer: Option<AnyElement>,
}

impl Section {
    pub(super) fn new(group: Group) -> Self {
        Section {
            group: Some(group),
            ..Section::unlabelled()
        }
    }

    pub(super) fn unlabelled() -> Self {
        Section {
            group: None,
            body: None,
            items: Vec::new(),
            rows: Vec::new(),
            footer: None,
        }
    }

    pub(super) fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// Rows the page draws itself, each with the name it is found by.
    pub(super) fn items(mut self, items: Vec<(&'static str, AnyElement)>) -> Self {
        self.items = items;
        self
    }

    /// One row for each setting of the group, in its order.
    pub(super) fn rows(mut self, rows: Vec<Row>) -> Self {
        self.rows = rows;
        self
    }

    /// Content after the rows (the shell integration's code block).
    pub(super) fn footer(mut self, footer: Option<AnyElement>) -> Self {
        self.footer = footer;
        self
    }

    pub(super) fn parts(self) -> SectionParts {
        let declared = self.group.map_or(&[][..], |group| group.settings);
        debug_assert!(
            self.rows
                .iter()
                .map(|row| row.setting.title)
                .eq(declared.iter().map(|setting| setting.title)),
            "a section draws exactly the settings of its group"
        );
        SectionParts {
            label: self.group.map(|group| group.label),
            body: self.body,
            items: self.items,
            rows: self.rows.into_iter().map(Row::parts).collect(),
            footer: self.footer,
        }
    }
}

/// What a section is drawn from.
pub(super) struct SectionParts {
    pub label: Option<&'static str>,
    pub body: Option<AnyElement>,
    pub items: Vec<(&'static str, AnyElement)>,
    pub rows: Vec<RowParts>,
    pub footer: Option<AnyElement>,
}
