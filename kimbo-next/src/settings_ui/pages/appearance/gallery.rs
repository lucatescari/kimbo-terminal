//! The community gallery under the installed grid: the index themes not
//! installed yet, filtered by the grid's search and filter, each with an
//! `Install` pill; the status line; and the action row with `Create
//! theme…` and `Import from file`.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, AsyncApp, ClickEvent, Context, FocusHandle, FontWeight,
    PathPromptOptions, Role, SharedString, Subscription, Window, WindowHandle,
};
use kimbo_config::community::CommunityThemeEntry;
use kimbo_config::look::Base;

use super::grid::{
    by_line_of, preview, GRID_COLUMNS, GRID_GAP, META_GAP, META_PAD_BOTTOM, META_PAD_TOP,
    META_PAD_X, NAME_SIZE, NO_MATCH, STATUS_PAD_Y,
};
use crate::look::metrics::{LINE, RADIUS_CARD, RADIUS_PILL};
use crate::look::widgets::{
    button, context, section_label, swallow_mouse, tab_moves, ButtonKind, Press, Probe,
    BUTTON_CONTEXT,
};
use crate::look::{self, text, Look, TokenKey};
use crate::settings::{self, model::ThemePickerMode};
use crate::settings_ui::SettingsView;
use crate::themes::catalog::{self, Catalog, CatalogState, InstallError};
use crate::themes::filter::{matches, ThemeFacts};
use crate::themes::library::ThemeLibrary;
use crate::themes::preview::PreviewColors;
use crate::toast::{self, Toast};
use crate::KimboWindow;

pub(super) const GALLERY: &str = "Community gallery";
pub(super) const STATUS_SELECTOR: &str = "gallery-status";
const LOADING: &str = "Loading community themes…";
const OFFLINE: &str = "Community themes unavailable (offline?)";
const INSTALL: &str = "Install";
const INSTALLING: &str = "Installing…";
const INSTALLED: &str = "Theme installed";
const INSTALL_FAILED: &str = "Couldn't install theme";
const CREATE: &str = "Create theme…";
const IMPORT: &str = "Import from file";
const IMPORT_PROMPT: &str = "Import Kimbo theme";
const IMPORTED: &str = "Theme imported";
const IMPORT_FAILED: &str = "Couldn't import theme";
/// Today's link: the doc describes today's theme format.
pub const CREATE_URL: &str =
    "https://github.com/lucatescari/kimbo-terminal/blob/main/docs/themes.md";

/// Today's line when every index theme is installed.
fn all_installed(n: usize) -> String {
    format!(
        "All {n} community themes are installed. Uninstall any theme above (hover → ×) to see it in the gallery again."
    )
}

// The board's section label and gallery card.
const LABEL_MARGIN_TOP: f32 = 28.0;
const LABEL_MARGIN_BOTTOM: f32 = 8.0;
const PILL_INSET: f32 = 10.0;
const PILL_HEIGHT: f32 = 26.0;
const PILL_PAD_X: f32 = 12.0;
const PILL_TEXT: f32 = 12.0;
// The action row (my call).
const ACTIONS_GAP: f32 = 8.0;
const ACTIONS_PAD_TOP: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 32.0;

pub(super) struct Gallery {
    /// One tab stop per Install pill, by slug.
    install_focus: HashMap<String, FocusHandle>,
    create_focus: FocusHandle,
    import_focus: FocusHandle,
    /// Install pills drawn last: slug, name.
    shown: Vec<(String, String)>,
    /// The status line drawn last.
    status: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn base_of(entry: &CommunityThemeEntry) -> Base {
    if entry.theme_type.eq_ignore_ascii_case("light") {
        Base::Light
    } else {
        Base::Dark
    }
}

/// What VoiceOver reads for a gallery card, as for an installed one.
fn card_label(entry: &CommunityThemeEntry) -> String {
    let base = match base_of(entry) {
        Base::Light => "Light",
        _ => "Dark",
    };
    let author = entry.author.trim_start_matches('@');
    if author.is_empty() {
        format!("{}, {base} theme", entry.name)
    } else {
        format!("{}, {base} theme, by {author}", entry.name)
    }
}

/// The toast in the window the action came from, else the active one.
fn show_in(handle: Option<WindowHandle<KimboWindow>>, toast: Toast, cx: &mut App) {
    let shown = handle.and_then(|h| {
        h.update(cx, |root, _, cx| root.show_toast(toast.clone(), cx))
            .ok()
    });
    if shown.is_none() {
        toast::show(cx, toast);
    }
}

/// Installs `slug` (Task 3's catalog: download, validate, write, apply)
/// and reports the outcome in the window that asked. Does nothing while
/// the slug is being installed.
fn start_install(slug: &str, name: &str, window: &mut Window, cx: &mut App) {
    if catalog::installing(cx, slug) {
        return;
    }
    let handle = window.window_handle().downcast::<KimboWindow>();
    let name = name.to_string();
    let task = catalog::install(cx, slug);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = task.await;
        cx.update(|cx| {
            let toast = match result {
                Ok(()) => Toast::success(INSTALLED).detail(name),
                Err(InstallError::InProgress) => return,
                Err(e) => Toast::error(INSTALL_FAILED).detail(e.to_string()),
            };
            show_in(handle, toast, cx);
        });
    })
    .detach();
}

/// Import from file: the open panel (never blocking the UI thread), then
/// the import's checks; the imported theme is applied.
fn import_from_file(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle().downcast::<KimboWindow>();
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(IMPORT_PROMPT.into()),
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let path = match picked.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(e)) => {
                cx.update(|cx| {
                    show_in(
                        handle,
                        Toast::error(IMPORT_FAILED).detail(e.to_string()),
                        cx,
                    )
                });
                return;
            }
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        cx.update(|cx| {
            let toast = match ThemeLibrary::import(cx, &path) {
                Ok(slug) => {
                    let name = ThemeLibrary::installed(cx)
                        .iter()
                        .find(|t| t.slug == slug)
                        .map_or_else(|| slug.clone(), |t| t.name.clone());
                    settings::update(cx, |s| s.config.theme.name = slug);
                    Toast::success(IMPORTED).detail(name)
                }
                Err(e) => Toast::error(IMPORT_FAILED).detail(e.to_string()),
            };
            show_in(handle, toast, cx);
        });
    })
    .detach();
}

impl Gallery {
    /// Fetches the index unless a fresh one is there, and redraws the page
    /// whenever the catalog changes.
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        catalog::refresh(cx, false);
        let subscriptions = vec![cx.observe_global::<Catalog>(|_, cx| cx.notify())];
        Gallery {
            install_focus: HashMap::new(),
            create_focus: cx.focus_handle(),
            import_focus: cx.focus_handle(),
            shown: Vec::new(),
            status: None,
            _subscriptions: subscriptions,
        }
    }

    fn focus_for(&mut self, slug: &str, cx: &mut Context<SettingsView>) -> FocusHandle {
        self.install_focus
            .entry(slug.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The section label, the cards or the status line, and the actions.
    pub(super) fn body(
        &mut self,
        query: &str,
        mode: ThemePickerMode,
        cx: &mut Context<SettingsView>,
    ) -> AnyElement {
        let look = look::current(cx).clone();
        let left = catalog::not_installed(cx);
        let visible: Vec<CommunityThemeEntry> = left
            .iter()
            .filter(|e| {
                let p = PreviewColors::from_swatches(&e.swatches);
                let author = (!e.author.is_empty()).then_some(e.author.as_str());
                let facts = ThemeFacts {
                    name: &e.name,
                    author,
                    base: base_of(e),
                    accent: p.accent,
                    cursor: p.cursor,
                };
                matches(&facts, query, mode)
            })
            .cloned()
            .collect();
        let status = match catalog::state(cx) {
            CatalogState::Idle | CatalogState::Loading => Some(LOADING.to_string()),
            CatalogState::Offline => Some(OFFLINE.to_string()),
            CatalogState::Ready(index) if left.is_empty() => {
                Some(all_installed(index.themes.len()))
            }
            CatalogState::Ready(_) if visible.is_empty() => Some(NO_MATCH.to_string()),
            CatalogState::Ready(_) => None,
        };
        let mut cards = Vec::new();
        for e in &visible {
            let focus = self.focus_for(&e.slug, cx);
            let busy = catalog::installing(cx, &e.slug);
            cards.push(card(e, busy, &focus, &look));
        }
        self.shown = visible
            .iter()
            .map(|e| (e.slug.clone(), e.name.clone()))
            .collect();
        self.status = status.clone();
        let grid = div()
            .id("gallery-themes")
            .debug_selector(|| "gallery-themes".into())
            .role(Role::Group)
            .aria_label(GALLERY)
            .grid()
            .grid_cols(GRID_COLUMNS)
            .gap(px(GRID_GAP))
            .children(cards)
            .when_some(status, |el, line| {
                el.child(
                    text::desc(div())
                        .debug_selector(|| STATUS_SELECTOR.into())
                        .col_span_full()
                        .py(px(STATUS_PAD_Y))
                        .text_color(look.color(TokenKey::Fg3))
                        .child(line),
                )
            });
        let create = button("theme-create", CREATE, ButtonKind::Secondary, BUTTON_HEIGHT)
            .track_focus(&self.create_focus)
            .on_click(|_, cx| cx.open_url(CREATE_URL));
        let import = button("theme-import", IMPORT, ButtonKind::Secondary, BUTTON_HEIGHT)
            .track_focus(&self.import_focus)
            .on_click(import_from_file);
        let actions = div()
            .flex()
            .gap(px(ACTIONS_GAP))
            .pt(px(ACTIONS_PAD_TOP))
            .child(div().debug_selector(|| "theme-create".into()).child(create))
            .child(div().debug_selector(|| "theme-import".into()).child(import));
        div()
            .flex()
            .flex_col()
            .child(
                section_label(GALLERY)
                    .mt(px(LABEL_MARGIN_TOP))
                    .mb(px(LABEL_MARGIN_BOTTOM)),
            )
            .child(grid)
            .child(actions)
            .into_any_element()
    }

    /// The Install pills, then Create theme… and Import from file, in Tab
    /// order.
    pub(super) fn controls(&self) -> Vec<(SharedString, FocusHandle)> {
        let mut out: Vec<(SharedString, FocusHandle)> = self
            .shown
            .iter()
            .filter_map(|(slug, name)| {
                let f = self.install_focus.get(slug)?;
                Some((SharedString::from(format!("Install {name}")), f.clone()))
            })
            .collect();
        out.push((CREATE.into(), self.create_focus.clone()));
        out.push((IMPORT.into(), self.import_focus.clone()));
        out
    }

    /// The status line, and each drawn pill's text (`Install` or
    /// `Installing…`).
    pub(super) fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        if label == STATUS_SELECTOR {
            return self.status.clone();
        }
        let slug = label.strip_prefix("gallery-install-")?;
        self.shown.iter().find(|(s, _)| s == slug)?;
        Some(if catalog::installing(cx, slug) {
            INSTALLING.into()
        } else {
            INSTALL.into()
        })
    }
}

/// The `Install` pill at the card's top right; `Installing…` while it
/// runs, when it ignores clicks and keys.
fn install_pill(
    entry: &CommunityThemeEntry,
    busy: bool,
    focus: &FocusHandle,
    look: &Look,
) -> AnyElement {
    let selector = format!("gallery-install-{}", entry.slug);
    let label = if busy {
        format!("Installing {}", entry.name)
    } else {
        format!("Install {}", entry.name)
    };
    let (on_press, on_click) = (
        (entry.slug.clone(), entry.name.clone()),
        (entry.slug.clone(), entry.name.clone()),
    );
    let pill = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(SharedString::from(label))
        .track_focus(focus)
        .tab_index(0)
        .key_context(context(BUTTON_CONTEXT))
        .flex()
        .items_center()
        .h(px(PILL_HEIGHT))
        .px(px(PILL_PAD_X))
        .rounded(px(RADIUS_PILL))
        .bg(look.color(TokenKey::Surface))
        .border(px(LINE))
        .border_color(look.color(TokenKey::LineStrong))
        .text_color(look.color(TokenKey::Fg))
        .text_size(px(PILL_TEXT))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(if busy { INSTALLING } else { INSTALL })
        .on_action(move |_: &Press, window, cx| start_install(&on_press.0, &on_press.1, window, cx))
        .on_click(move |event: &ClickEvent, window, cx| {
            if !event.is_keyboard() {
                start_install(&on_click.0, &on_click.1, window, cx)
            }
        });
    swallow_mouse(div().absolute().top(px(PILL_INSET)).right(px(PILL_INSET)))
        .child(tab_moves(pill))
        .into_any_element()
}

fn card(entry: &CommunityThemeEntry, busy: bool, focus: &FocusHandle, look: &Look) -> AnyElement {
    let selector = format!("gallery-card-{}", entry.slug);
    let colours = PreviewColors::from_swatches(&entry.swatches);
    let author = (!entry.author.is_empty()).then_some(entry.author.as_str());
    let version = (!entry.version.is_empty()).then_some(entry.version.as_str());
    let el = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector({
            let selector = selector.clone();
            move || selector
        })
        .probe(selector)
        .role(Role::Group)
        .aria_label(SharedString::from(card_label(entry)))
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(RADIUS_CARD))
        .overflow_hidden()
        .bg(look.color(TokenKey::Surface))
        .child(preview(&colours, look, false))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(META_GAP))
                .pt(px(META_PAD_TOP))
                .px(px(META_PAD_X))
                .pb(px(META_PAD_BOTTOM))
                .child(
                    text::body(div())
                        .text_size(px(NAME_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look.color(TokenKey::Fg))
                        .child(entry.name.clone()),
                )
                .when_some(
                    by_line_of("gallery-author", &entry.slug, author, version, look),
                    |el, by| el.child(by),
                ),
        )
        // The ring over the card, so the preview does not cover it.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS_CARD))
                .border(px(LINE))
                .border_color(look.color(TokenKey::LineStrong)),
        )
        .child(install_pill(entry, busy, focus, look));
    // A grid item that clips collapses to no height; the wrapper does not.
    swallow_mouse(div().min_w_0()).child(el).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::community::ManifestSwatches;

    fn entry(theme_type: &str, author: &str) -> CommunityThemeEntry {
        CommunityThemeEntry {
            slug: "x".into(),
            name: "Paper".into(),
            theme_type: theme_type.into(),
            author: author.into(),
            version: "1.0.0".into(),
            swatches: ManifestSwatches {
                background: "#ffffff".into(),
                foreground: "#000000".into(),
                accent: "#ff0000".into(),
                cursor: "#000000".into(),
            },
            download_url: String::new(),
        }
    }

    #[test]
    fn gallery_card_labels() {
        assert_eq!(
            card_label(&entry("light", "@ann")),
            "Paper, Light theme, by ann"
        );
        assert_eq!(card_label(&entry("dark", "")), "Paper, Dark theme");
    }

    #[test]
    fn all_installed_line_is_todays() {
        assert_eq!(
            all_installed(21),
            "All 21 community themes are installed. Uninstall any theme above (hover → ×) to see it in the gallery again."
        );
    }
}
