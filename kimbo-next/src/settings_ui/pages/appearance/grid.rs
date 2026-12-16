//! The Theme section: the toolbar (search and the All / Dark / Light
//! filter) and the grid of installed themes, each a card that applies its
//! theme on a click, Space or Enter. An own theme's card shows an X on
//! hover and while the card has the keys; the first click (or Delete /
//! Backspace on the focused card) arms it (`Delete?`) for
//! [`UNINSTALL_ARM`], a second one within that time uninstalls the theme.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, Role, SharedString, Subscription, WeakEntity, Window,
};
use kimbo_config::look::Base;

use crate::look::metrics::{LINE, RADIUS_CARD, RADIUS_PILL};
use crate::look::ui::icon;
use crate::look::widgets::{
    context, swallow_mouse, tab_moves, Press, Probe, Select, SelectEvent, BUTTON_CONTEXT,
};
use crate::look::{self, text, Icon, Look, TokenKey};
use crate::palette::field::{FieldTextSize, QueryField, QueryFieldEvent};
use crate::settings::{self, model::ThemePickerMode};
use crate::settings_ui::{RemoveTheme, SettingsView, THEME_CARD_CONTEXT};
use crate::themes::filter::{matches, ThemeFacts};
use crate::themes::library::{installed_of, InstalledTheme, ThemeLibrary};
use crate::themes::preview::PreviewColors;
use crate::toast::{self, Toast};
use crate::KimboWindow;

/// The grid's label, and its radio group's name.
pub(super) const THEME: &str = "Theme";
pub(super) const SEARCH_LABEL: &str = "Search themes";
const SEARCH_PLACEHOLDER: &str = "Search themes by name, author or colour";
pub(super) const FILTER_LABEL: &str = "Filter themes";
const FILTER_OPTIONS: [(ThemePickerMode, &str); 3] = [
    (ThemePickerMode::All, "All themes"),
    (ThemePickerMode::Dark, "Dark themes"),
    (ThemePickerMode::Light, "Light themes"),
];
pub(super) const EMPTY_SELECTOR: &str = "theme-empty";
pub(super) const NO_MATCH: &str = "No themes match your search.";
const ARMED_TEXT: &str = "Delete?";
const UNINSTALL_FAILED: &str = "Couldn't remove theme";
const REMOVE_HINT: &str = "Press Delete to remove this theme.";
const CONFIRM_HINT: &str = "Press Delete again to remove this theme.";
/// How long the armed X waits for the second click (today's
/// `UNINSTALL_ARM_MS`).
pub const UNINSTALL_ARM: Duration = Duration::from_secs(3);

// The board's toolbar.
const TOOLBAR_GAP: f32 = 8.0;
const TOOLBAR_PAD_BOTTOM: f32 = 16.0;
const SEARCH_HEIGHT: f32 = 36.0;
const SEARCH_PAD_X: f32 = 14.0;
const SEARCH_GAP: f32 = 10.0;
const SEARCH_ICON: f32 = 16.0;

// The board's theme card.
pub(super) const GRID_COLUMNS: u16 = 3;
pub(super) const GRID_GAP: f32 = 12.0;
const PREVIEW_HEIGHT: f32 = 112.0;
const PREVIEW_PAD_Y: f32 = 12.0;
const PREVIEW_PAD_X: f32 = 14.0;
const PREVIEW_TEXT: f32 = 11.0;
const PREVIEW_LINE_HEIGHT: f32 = 18.0;
const DOT: f32 = 7.0;
/// My call: the board does not give the dots' spacing.
const DOT_GAP: f32 = 6.0;
const DOTS_MARGIN_BOTTOM: f32 = 10.0;
const DOT_ALPHA: f32 = 0.25;
const BLOCK_W: f32 = 6.0;
const BLOCK_H: f32 = 12.0;
/// The preview's top corners. gpui clips a card's children to its box,
/// not to its rounded corners, so the preview rounds its own top corners
/// or its colour shows outside the card's curve. The card has no border
/// of its own (the ring is drawn over it), so the preview starts at the
/// card's outer edge and takes the card's full radius: a smaller one would
/// leave a sliver outside the ring's outer curve.
pub(super) const PREVIEW_RADIUS: f32 = RADIUS_CARD;
pub(super) const META_PAD_TOP: f32 = 10.0;
pub(super) const META_PAD_X: f32 = 14.0;
pub(super) const META_PAD_BOTTOM: f32 = 12.0;
pub(super) const META_GAP: f32 = 2.0;
pub(super) const NAME_SIZE: f32 = 14.0;
const NAME_GAP: f32 = 8.0;
const BY_SIZE: f32 = 12.0;
const PILL_HEIGHT: f32 = 18.0;
const PILL_PAD_X: f32 = 7.0;
const PILL_TEXT: f32 = 11.0;
const RING_SELECTED: f32 = 1.5;

// The uninstall X (my call, same tokens).
const X_SIZE: f32 = 20.0;
const X_INSET: f32 = 8.0;
const X_ICON: f32 = 12.0;
const X_TEXT: f32 = 12.0;
const X_ARMED_PAD_X: f32 = 8.0;

// The empty line.
pub(super) const STATUS_PAD_Y: f32 = 12.0;

/// What the pointer and the clicks left behind, shared with the cards'
/// handlers.
#[derive(Default)]
struct State {
    hovered: Option<String>,
    /// The card that has the keys.
    focused: Option<String>,
    /// The card whose X waits for its second click.
    armed: Option<String>,
    /// Bumped on every arm and disarm, so an old timer does nothing.
    generation: u64,
    /// Names of the cards drawn last, by slug, in order (Tab order).
    shown: Vec<(String, String)>,
    /// The tab stops of the cards drawn last, in the order of `shown`.
    shown_focus: Vec<FocusHandle>,
    /// The search field's tab stop (where the keys go when an uninstall
    /// leaves no card).
    search_focus: Option<FocusHandle>,
    /// Slugs whose X was drawn last.
    x_shown: Vec<String>,
    empty_shown: bool,
}

pub(super) struct Grid {
    search: Entity<QueryField>,
    filter: Entity<Select>,
    /// One tab stop per card, by slug (kept while the page lives).
    card_focus: HashMap<String, FocusHandle>,
    state: Rc<RefCell<State>>,
    _subscriptions: Vec<Subscription>,
}

fn filter_options() -> Vec<(SharedString, SharedString)> {
    FILTER_OPTIONS
        .iter()
        .map(|(m, l)| (SharedString::from(m.as_str()), SharedString::from(*l)))
        .collect()
}

pub(super) fn mode(cx: &App) -> ThemePickerMode {
    settings::current(cx).prefs.theme_picker_mode
}

/// A GitHub login: ASCII letters, digits and `-`, 1 to 39 characters
/// (my call, keeps junk out of the URL). A leading `@` is not part of it.
pub fn github_login(author: &str) -> Option<&str> {
    let login = author.strip_prefix('@').unwrap_or(author);
    let ok = (1..=39).contains(&login.len())
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then_some(login)
}

/// What VoiceOver reads for a card: `<name>, <Dark|Light> theme, by
/// <author>` (without the last part when there is no author).
pub fn card_label(theme: &InstalledTheme) -> String {
    let base = match theme.base {
        Base::Light => "Light",
        _ => "Dark",
    };
    match &theme.author {
        Some(author) => format!(
            "{}, {base} theme, by {}",
            theme.name,
            author.trim_start_matches('@')
        ),
        None => format!("{}, {base} theme", theme.name),
    }
}

/// What VoiceOver adds for a card that can be uninstalled (none for a
/// built-in or a theme in today's folder).
pub fn card_hint(theme: &InstalledTheme, armed: bool) -> Option<&'static str> {
    match (theme.removable, armed) {
        (false, _) => None,
        (true, false) => Some(REMOVE_HINT),
        (true, true) => Some(CONFIRM_HINT),
    }
}

/// The installed themes, plus the active one when the library does not
/// list it (so the theme in use always has a card).
fn all_cards(look: &Look, cx: &App) -> Vec<InstalledTheme> {
    let mut out = ThemeLibrary::installed(cx).to_vec();
    if !out.iter().any(|t| t.slug == look.theme.slug) {
        out.push(installed_of(look.theme.clone()));
    }
    out
}

/// The cards the query and the filter leave.
fn visible_cards(look: &Look, query: &str, mode: ThemePickerMode, cx: &App) -> Vec<InstalledTheme> {
    all_cards(look, cx)
        .into_iter()
        .filter(|t| {
            let facts = ThemeFacts {
                name: &t.name,
                author: t.author.as_deref(),
                base: t.base,
                accent: t.preview.accent,
                cursor: t.preview.cursor,
            };
            matches(&facts, query, mode)
        })
        .collect()
}

impl Grid {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        let search = cx.new(|cx| {
            let mut f =
                QueryField::new(SEARCH_PLACEHOLDER.into(), cx).with_text_size(FieldTextSize::Desc);
            f.set_tab_stop(true);
            f
        });
        let current = mode(cx);
        let filter = cx.new(|cx| {
            Select::new(FILTER_LABEL, filter_options(), current.as_str().into(), cx).compact()
        });
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &QueryFieldEvent, cx| cx.notify()),
            cx.subscribe(&filter, |_, _, event: &SelectEvent, cx| {
                let SelectEvent::Changed(value) = event;
                if let Some(mode) = ThemePickerMode::parse(value) {
                    settings::update(cx, |s| s.prefs.theme_picker_mode = mode);
                }
            }),
        ];
        Grid {
            search,
            filter,
            card_focus: HashMap::new(),
            state: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    /// What the search field holds (the gallery is filtered by it too).
    pub(super) fn query(&self, cx: &App) -> String {
        self.search.read(cx).text().to_string()
    }

    pub(super) fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let mode = mode(cx);
        self.filter
            .update(cx, |s, cx| s.set_value(mode.as_str().into(), cx));
    }

    /// Notes which card has the keys, so its X shows.
    pub(super) fn before_draw(&mut self, window: &Window) {
        let focused = self
            .card_focus
            .iter()
            .find(|(_, f)| f.is_focused(window))
            .map(|(slug, _)| slug.clone());
        self.state.borrow_mut().focused = focused;
    }

    fn focus_for(&mut self, slug: &str, cx: &mut Context<SettingsView>) -> FocusHandle {
        self.card_focus
            .entry(slug.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The toolbar and the grid.
    pub(super) fn body(&mut self, cx: &mut Context<SettingsView>) -> AnyElement {
        let look = look::current(cx).clone();
        let query = self.search.read(cx).text().to_string();
        let themes = visible_cards(&look, &query, mode(cx), cx);
        let view = cx.entity().downgrade();
        let (hovered, focused, armed) = {
            let s = self.state.borrow();
            (s.hovered.clone(), s.focused.clone(), s.armed.clone())
        };
        let mut x_shown = Vec::new();
        let mut shown_focus = Vec::new();
        let mut cards: Vec<AnyElement> = Vec::new();
        for t in &themes {
            let focus = self.focus_for(&t.slug, cx);
            shown_focus.push(focus.clone());
            let is_armed = armed.as_deref() == Some(t.slug.as_str());
            let here = |s: &Option<String>| s.as_deref() == Some(t.slug.as_str());
            let show_x = t.removable && (is_armed || here(&hovered) || here(&focused));
            if show_x {
                x_shown.push(t.slug.clone());
            }
            cards.push(card(
                t,
                CardState {
                    selected: t.slug == look.theme.slug,
                    show_x,
                    armed: is_armed,
                },
                &focus,
                &look,
                &self.state,
                &view,
            ));
        }
        let empty = themes.is_empty();
        {
            let mut s = self.state.borrow_mut();
            s.shown = themes
                .iter()
                .map(|t| (t.slug.clone(), t.name.clone()))
                .collect();
            s.shown_focus = shown_focus;
            s.search_focus = Some(self.search.read(cx).focus_handle(cx));
            s.x_shown = x_shown;
            s.empty_shown = empty;
        }
        let grid = div()
            .id("appearance-themes")
            .debug_selector(|| "appearance-themes".into())
            .role(Role::RadioGroup)
            .aria_label(THEME)
            .grid()
            .grid_cols(GRID_COLUMNS)
            .gap(px(GRID_GAP))
            .children(cards)
            .when(empty, |el| {
                el.child(
                    text::desc(div())
                        .debug_selector(|| EMPTY_SELECTOR.into())
                        .col_span_full()
                        .py(px(STATUS_PAD_Y))
                        .text_color(look.color(TokenKey::Fg3))
                        .child(NO_MATCH),
                )
            });
        div()
            .flex()
            .flex_col()
            .child(self.toolbar(&query, &look, cx))
            .child(grid)
            .into_any_element()
    }

    fn toolbar(&self, query: &str, look: &Look, cx: &App) -> impl IntoElement {
        let field = self.search.clone();
        let focus = self.search.read(cx).focus_handle(cx);
        let search = swallow_mouse(
            div()
                .id("theme-search")
                .debug_selector(|| "theme-search".into())
                .role(Role::TextInput)
                .aria_label(SEARCH_LABEL)
                .aria_value(SharedString::from(query.to_string()))
                .aria_placeholder(SEARCH_PLACEHOLDER)
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .h(px(SEARCH_HEIGHT))
                .px(px(SEARCH_PAD_X))
                .gap(px(SEARCH_GAP))
                .rounded(px(RADIUS_PILL))
                .bg(look.color(TokenKey::Raised))
                .border(px(LINE))
                .border_color(look.color(TokenKey::Line))
                // A press on the padding or the icon puts the caret in.
                .on_any_mouse_down(move |_, window, cx| window.focus(&focus, cx))
                .child(icon(
                    Icon::Search,
                    px(SEARCH_ICON),
                    look.color(TokenKey::Fg3),
                ))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(field),
                ),
        );
        div()
            .flex()
            .items_center()
            .gap(px(TOOLBAR_GAP))
            .pb(px(TOOLBAR_PAD_BOTTOM))
            .child(search)
            .child(
                div()
                    .debug_selector(|| "theme-filter".into())
                    .flex_none()
                    .child(self.filter.clone()),
            )
    }

    /// The toolbar's and the cards' tab stops, labelled, in Tab order.
    pub(super) fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out = vec![
            (
                SharedString::from(SEARCH_LABEL),
                self.search.read(cx).focus_handle(cx),
            ),
            (
                SharedString::from(FILTER_LABEL),
                self.filter.focus_handle(cx),
            ),
        ];
        for (slug, name) in &self.state.borrow().shown {
            if let Some(f) = self.card_focus.get(slug) {
                out.push((SharedString::from(name.clone()), f.clone()));
            }
        }
        out
    }

    /// The search text, the filter's label, the empty line's text, and
    /// each drawn X (`X`, or `Delete?` while armed).
    pub(super) fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            SEARCH_LABEL => Some(self.search.read(cx).text().to_string()),
            FILTER_LABEL => Some(self.filter.read(cx).label().to_string()),
            EMPTY_SELECTOR => self.state.borrow().empty_shown.then(|| NO_MATCH.into()),
            _ => {
                let slug = label.strip_prefix("theme-uninstall-")?;
                let s = self.state.borrow();
                if !s.x_shown.iter().any(|x| x == slug) {
                    return None;
                }
                Some(if s.armed.as_deref() == Some(slug) {
                    ARMED_TEXT.into()
                } else {
                    "X".into()
                })
            }
        }
    }
}

fn color(c: gpui::Rgba) -> Hsla {
    c.into()
}

/// The card's preview: the theme's own colours (never the window
/// opacity), a prompt, a command and its output. The installed card has a
/// line under it, the gallery card none.
pub(super) fn preview(p: &PreviewColors, look: &Look, bottom_line: bool) -> impl IntoElement {
    let fg = color(p.fg);
    let dot = || {
        div().size(px(DOT)).rounded(px(RADIUS_PILL)).bg(Hsla {
            a: fg.a * DOT_ALPHA,
            ..fg
        })
    };
    let span = |s: &'static str, c: Hsla| div().text_color(c).child(s);
    div()
        .flex()
        .flex_col()
        .h(px(PREVIEW_HEIGHT))
        .py(px(PREVIEW_PAD_Y))
        .px(px(PREVIEW_PAD_X))
        // Square at the bottom, where it meets the name area.
        .rounded_t(px(PREVIEW_RADIUS))
        .bg(color(p.bg))
        .when(bottom_line, |el| {
            el.border_b(px(LINE))
                .border_color(look.color(TokenKey::Line))
        })
        .font_family(kimbo_config::look::GEIST_MONO)
        .text_size(px(PREVIEW_TEXT))
        .line_height(px(PREVIEW_LINE_HEIGHT))
        .text_color(fg)
        .whitespace_nowrap()
        .overflow_hidden()
        .child(
            div()
                .flex()
                .gap(px(DOT_GAP))
                .mb(px(DOTS_MARGIN_BOTTOM))
                .child(dot())
                .child(dot())
                .child(dot()),
        )
        .child(
            div()
                .flex()
                .child(span("~/kimbo", color(p.path)))
                .child(span(" ❯ npm run dev", fg)),
        )
        .child(
            div()
                .flex()
                .child(span("✓", color(p.ok)))
                .child(span(" ready in ", fg))
                .child(span("184 ms", color(p.num))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .child(span("❯ ", fg))
                .child(div().w(px(BLOCK_W)).h(px(BLOCK_H)).bg(color(p.cursor))),
        )
}

/// The `Active` pill (the palette's Themes rows show it too).
pub(crate) fn active_pill(slug: &str, look: &Look) -> impl IntoElement {
    let selector = format!("theme-active:{slug}");
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .h(px(PILL_HEIGHT))
        .px(px(PILL_PAD_X))
        .rounded(px(RADIUS_PILL))
        .bg(look.color(TokenKey::Accent))
        .text_color(look.color(TokenKey::OnAccent))
        .text_size(px(PILL_TEXT))
        .line_height(px(PILL_HEIGHT))
        .child("Active")
}

/// Makes `slug` the configured theme (applied live in every window).
fn pick(slug: &str, cx: &mut App) {
    let slug = slug.to_string();
    settings::update(cx, |s| s.config.theme.name = slug);
}

fn redraw(view: &WeakEntity<SettingsView>, cx: &mut App) {
    let _ = view.update(cx, |_, cx| cx.notify());
}

/// A click on the X of `slug`: arms it, or uninstalls when armed.
fn press_x(
    slug: &str,
    state: &Rc<RefCell<State>>,
    view: &WeakEntity<SettingsView>,
    window: &mut Window,
    cx: &mut App,
) {
    let armed = state.borrow().armed.as_deref() == Some(slug);
    if armed {
        let next_focus = {
            let mut s = state.borrow_mut();
            s.armed = None;
            s.generation += 1;
            focus_after_removing(&s, slug, window)
        };
        let result = ThemeLibrary::uninstall(cx, slug);
        if result.is_ok() {
            if let Some(next) = next_focus {
                window.focus(&next, cx);
            }
        }
        if let Err(e) = result {
            let toast = Toast::error(UNINSTALL_FAILED).detail(e.to_string());
            // The window the click came from (it is busy with the
            // click, so `toast::show` could not reach it).
            match window.root::<KimboWindow>() {
                Some(Some(root)) => {
                    root.update(cx, |root, cx| root.show_toast(toast, cx));
                }
                _ => {
                    toast::show(cx, toast);
                }
            }
        }
        redraw(view, cx);
        return;
    }
    let generation = {
        let mut s = state.borrow_mut();
        s.armed = Some(slug.to_string());
        s.generation += 1;
        s.generation
    };
    redraw(view, cx);
    let state = state.clone();
    let view = view.clone();
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        cx.background_executor().timer(UNINSTALL_ARM).await;
        {
            let mut s = state.borrow_mut();
            if s.generation != generation {
                return;
            }
            s.armed = None;
            s.generation += 1;
        }
        cx.update(|cx| redraw(&view, cx));
    })
    .detach();
}

/// Where the keys go once the card `slug` is gone, when that card has
/// them: the next card, else the previous one, else the search field.
fn focus_after_removing(s: &State, slug: &str, window: &Window) -> Option<FocusHandle> {
    let ix = s.shown.iter().position(|(shown, _)| shown == slug)?;
    if !s.shown_focus.get(ix)?.is_focused(window) {
        return None;
    }
    s.shown_focus
        .get(ix + 1)
        .or_else(|| ix.checked_sub(1).and_then(|p| s.shown_focus.get(p)))
        .or(s.search_focus.as_ref())
        .cloned()
}

/// The X at the preview's top right, or the armed `Delete?` pill.
fn uninstall_x(
    theme: &InstalledTheme,
    armed: bool,
    look: &Look,
    state: &Rc<RefCell<State>>,
    view: &WeakEntity<SettingsView>,
) -> AnyElement {
    let slug = theme.slug.clone();
    let selector = format!("theme-uninstall-{slug}");
    let label = if armed {
        format!("Confirm removing {}", theme.name)
    } else {
        format!("Remove {}", theme.name)
    };
    let (state, view) = (state.clone(), view.clone());
    let x = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(SharedString::from(label))
        .flex()
        .items_center()
        .justify_center()
        .h(px(X_SIZE))
        .rounded(px(RADIUS_PILL))
        .bg(look.color(TokenKey::Surface))
        .border(px(LINE))
        .cursor_pointer()
        .when(!armed, |el| {
            el.w(px(X_SIZE))
                .border_color(look.color(TokenKey::LineStrong))
                .child(icon(Icon::Remove, px(X_ICON), look.color(TokenKey::Fg2)))
        })
        .when(armed, |el| {
            el.px(px(X_ARMED_PAD_X))
                .border_color(look.color(TokenKey::Red))
                .text_size(px(X_TEXT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look.color(TokenKey::Red))
                .whitespace_nowrap()
                .child(ARMED_TEXT)
        })
        .on_click(move |_: &ClickEvent, window, cx| press_x(&slug, &state, &view, window, cx));
    // The press stays on the X: the card under it must not take it as
    // its own click.
    div()
        .absolute()
        .top(px(X_INSET))
        .right(px(X_INSET))
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(x)
        .into_any_element()
}

/// The by line: `@author` (a link to the GitHub profile when the author
/// is a GitHub login) and `· vversion`, or the part there is.
fn by_line(theme: &InstalledTheme, look: &Look) -> Option<AnyElement> {
    by_line_of(
        "theme-author",
        &theme.slug,
        theme.author.as_deref(),
        theme.version.as_deref(),
        look,
    )
}

/// The by line of any card; the link's selector is `<prefix>-<slug>`.
pub(super) fn by_line_of(
    prefix: &str,
    slug: &str,
    author: Option<&str>,
    version: Option<&str>,
    look: &Look,
) -> Option<AnyElement> {
    if author.is_none() && version.is_none() {
        return None;
    }
    let fg3 = look.color(TokenKey::Fg3);
    let mut line = text::desc(div())
        .flex()
        .min_w_0()
        .text_size(px(BY_SIZE))
        .text_color(fg3)
        .whitespace_nowrap()
        .overflow_hidden();
    if let Some(author) = author {
        let shown = format!("@{}", author.trim_start_matches('@'));
        match github_login(author) {
            Some(login) => {
                let url = format!("https://github.com/{login}");
                let selector = format!("{prefix}-{slug}");
                let link = div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .role(Role::Link)
                    .aria_label(SharedString::from(shown.clone()))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(shown)
                    .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&url));
                line = line.child(
                    div()
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .child(link),
                );
            }
            None => line = line.child(shown),
        }
    }
    if let Some(version) = version {
        let sep = if author.is_some() { " · " } else { "" };
        line = line.child(format!("{sep}v{version}"));
    }
    Some(line.into_any_element())
}

struct CardState {
    selected: bool,
    show_x: bool,
    armed: bool,
}

fn card(
    theme: &InstalledTheme,
    st: CardState,
    focus: &FocusHandle,
    look: &Look,
    state: &Rc<RefCell<State>>,
    view: &WeakEntity<SettingsView>,
) -> AnyElement {
    let slug = theme.slug.clone();
    let selector = format!("theme-card-{slug}");
    let (on_press, on_click, on_remove) = (slug.clone(), slug.clone(), slug.clone());
    let ring = if st.selected {
        (RING_SELECTED, look.color(TokenKey::Fg))
    } else {
        (LINE, look.color(TokenKey::LineStrong))
    };
    let mut name = div().flex().items_center().gap(px(NAME_GAP)).child(
        text::body(div())
            .text_size(px(NAME_SIZE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(look.color(TokenKey::Fg))
            .child(theme.name.clone()),
    );
    if st.selected {
        name = name.child(active_pill(&slug, look));
    }
    let hover_state = state.clone();
    let hover_view = view.clone();
    let (remove_state, remove_view) = (state.clone(), view.clone());
    let key_context = if theme.removable {
        context(&format!("{BUTTON_CONTEXT} {THEME_CARD_CONTEXT}"))
    } else {
        context(BUTTON_CONTEXT)
    };
    let hover_slug = slug.clone();
    let el = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector({
            let selector = selector.clone();
            move || selector
        })
        .probe(selector)
        .role(Role::RadioButton)
        .aria_label(SharedString::from(card_label(theme)))
        .aria_selected(st.selected)
        .when_some(card_hint(theme, st.armed), |el, hint| {
            el.aria_description(hint).aria_keyshortcuts("Delete")
        })
        .track_focus(focus)
        .tab_index(0)
        .key_context(key_context)
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(RADIUS_CARD))
        .overflow_hidden()
        .bg(look.color(TokenKey::Surface))
        .cursor_pointer()
        .child(preview(&theme.preview, look, true))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(META_GAP))
                .pt(px(META_PAD_TOP))
                .px(px(META_PAD_X))
                .pb(px(META_PAD_BOTTOM))
                .child(name)
                .when_some(by_line(theme, look), |el, by| el.child(by)),
        )
        // The ring over the card, so the preview does not cover it.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS_CARD))
                .border(px(ring.0))
                .border_color(ring.1),
        )
        .when(st.show_x, |el| {
            el.child(uninstall_x(theme, st.armed, look, state, view))
        })
        .on_hover(move |hovered, _, cx| {
            {
                let mut s = hover_state.borrow_mut();
                if *hovered {
                    s.hovered = Some(hover_slug.clone());
                } else if s.hovered.as_deref() == Some(hover_slug.as_str()) {
                    s.hovered = None;
                } else {
                    return;
                }
            }
            redraw(&hover_view, cx);
        })
        .on_action(move |_: &Press, _, cx| pick(&on_press, cx))
        .when(theme.removable, |el| {
            el.on_action(move |_: &RemoveTheme, window, cx| {
                press_x(&on_remove, &remove_state, &remove_view, window, cx)
            })
        })
        .on_click(move |event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                pick(&on_click, cx)
            }
        });
    swallow_mouse(div().min_w_0())
        .child(tab_moves(el))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::builtin::builtin;

    #[test]
    fn github_logins_only() {
        assert_eq!(github_login("RubenNunez"), Some("RubenNunez"));
        assert_eq!(github_login("@a-b-9"), Some("a-b-9"));
        assert_eq!(github_login(&"x".repeat(39)).map(str::len), Some(39));
        for bad in [
            "",
            "@",
            "a b",
            "a/b",
            "../x",
            "ä",
            "a_b",
            "x?y=1",
            &"x".repeat(40),
        ] {
            assert_eq!(github_login(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn card_labels_name_base_and_author() {
        let mut t = installed_of(builtin("kimbo-light").unwrap());
        t.name = "Paper".into();
        t.author = Some("@ann".into());
        assert_eq!(card_label(&t), "Paper, Light theme, by ann");
        t.author = None;
        t.base = Base::Dark;
        assert_eq!(card_label(&t), "Paper, Dark theme");
    }

    #[test]
    fn only_removable_cards_get_the_delete_hint() {
        let mut t = installed_of(builtin("kimbo-light").unwrap());
        assert_eq!(card_hint(&t, false), None);
        t.removable = true;
        assert_eq!(
            card_hint(&t, false),
            Some("Press Delete to remove this theme.")
        );
        assert_eq!(
            card_hint(&t, true),
            Some("Press Delete again to remove this theme.")
        );
    }
}
