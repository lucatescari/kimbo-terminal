//! The reader: a text file drawn beside the terminals, Markdown as a page
//! and anything else line by line. It only reads,
//! never fetches anything from the network, and follows the file while
//! something writes it.
//!
//! It asks its owner to close it through [`ReaderEvent`]. A link to another
//! Markdown file opens here; every other link goes through
//! [`crate::links::open`], as one clicked in a terminal does.

mod finding;
mod row;
mod selecting;
mod size;
mod text;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    actions, canvas, div, list, px, App, AsyncApp, ClipboardItem, Context, Div, EventEmitter,
    FocusHandle, Focusable, KeyBinding, ListAlignment, ListOffset, ListState, MouseButton,
    RenderImage, SharedString, Stateful, Task, WeakEntity, Window,
};
use kimbo_core::document::{link_to, Destination, Document, Kind};
use kimbo_core::excerpt::{Change, Place};
use kimbo_core::names::tilde;
use kimbo_core::text::search::FindStep;

use crate::actions::{ZoomIn, ZoomOut, ZoomReset};
use crate::documents::{self, ReadError, Stamp, Version, LOOK_EVERY};
use crate::links::open::{activate, How, LinkAction, LinkTarget, OnDone, PathResolver};
use crate::look::metrics::{LINE, PANE_HEAD_HEIGHT, PANE_HEAD_PAD_X, RADIUS_KBD};
use crate::look::ui::tooltip;
use crate::look::{self, text as type_scale, Icon, Look, TokenKey};
use crate::notice::{self, Toast};
use crate::ui::find_bar::{CloseFind, FindNext, FindPrev};
use crate::ui::{button, icon_button, ButtonKind, Probe};
use finding::{Bar, Find};
use row::{row, RowContext};
use selecting::{Drawn, Selecting};
use size::TextSize;
use text::{Marks, OnLink};

pub const KEY_CONTEXT: &str = "Reader";

/// Kept laid out above and below what shows, and so the longest step: the
/// list takes a row it has not laid out for no height at all, and a longer
/// step would run over all of those to the end.
const OVERDRAW: f32 = 1200.0;
const LINE_STEP: f32 = 44.0;
/// Shown above the line a file is opened at.
const LINES_ABOVE: usize = 4;
/// How much of a page stays in view when scrolling by one.
const PAGE_OVERLAP: f32 = 44.0;
const HEAD_BUTTON: f32 = 22.0;

actions!(
    reader,
    [
        /// Close the reader (escape).
        Close,
        LineUp,
        LineDown,
        PageUp,
        PageDown,
        ToStart,
        ToEnd,
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    vec![
        KeyBinding::new("escape", Close, context),
        KeyBinding::new("up", LineUp, context),
        KeyBinding::new("down", LineDown, context),
        KeyBinding::new("pageup", PageUp, context),
        KeyBinding::new("shift-space", PageUp, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("space", PageDown, context),
        KeyBinding::new("home", ToStart, context),
        KeyBinding::new("end", ToEnd, context),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderEvent {
    Close,
    /// The file changed, and with it what the search finds.
    Found,
}

/// Where in a file to begin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    Heading(String),
    /// Of a file shown line by line.
    Line(u32),
}

pub struct ReaderView {
    path: PathBuf,
    /// The last version that could be read; it stays when the file goes.
    document: Option<Arc<Document>>,
    /// The version last looked at, once there was one.
    seen: Option<Option<Stamp>>,
    error: Option<ReadError>,
    /// Where to go once the document is read.
    wanted: Option<Wanted>,
    /// The row of the line it was opened at, which is marked.
    marked: Option<usize>,
    pictures: HashMap<String, Arc<RenderImage>>,
    list: ListState,
    /// The page; the find bar's field has its own.
    focus: FocusHandle,
    /// All of it.
    whole: FocusHandle,
    drawn: Drawn,
    selecting: Selecting,
    find: Option<Find>,
    bar: Option<Bar>,
    /// The match the page still has to scroll to.
    revealing: Option<Place>,
    follow: Option<Task<()>>,
    loading_pictures: Option<Task<()>>,
}

impl EventEmitter<ReaderEvent> for ReaderView {}

impl Focusable for ReaderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ReaderView {
    pub fn new(path: PathBuf, wanted: Option<Wanted>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.drop_pictures(cx)).detach();
        cx.observe_global::<TextSize>(|this, cx| {
            this.list.remeasure();
            cx.notify();
        })
        .detach();
        let mut this = Self {
            path,
            document: None,
            seen: None,
            error: None,
            wanted,
            marked: None,
            pictures: HashMap::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            focus: cx.focus_handle(),
            whole: cx.focus_handle(),
            drawn: Drawn::default(),
            selecting: Selecting::default(),
            find: None,
            bar: None,
            revealing: None,
            follow: None,
            loading_pictures: None,
        };
        this.set_visible(true, cx);
        this
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the page or its find bar has the keys.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.whole.contains_focused(window, cx)
    }

    pub fn document(&self) -> Option<&Document> {
        self.document.as_deref()
    }

    /// Where it is scrolled to: the first row in view and how much of it
    /// is above.
    pub fn scroll_top(&self) -> ListOffset {
        self.list.logical_scroll_top()
    }

    /// The row of the line it was opened at.
    pub fn marked_row(&self) -> Option<usize> {
        self.marked
    }

    /// How many of its pictures are loaded.
    pub fn pictures_shown(&self) -> usize {
        self.pictures.len()
    }

    /// Shows `path` instead, from the top or from where it is `wanted`.
    pub fn open(&mut self, path: PathBuf, wanted: Option<Wanted>, cx: &mut Context<Self>) {
        if path != self.path {
            self.drop_pictures(cx);
            self.document = None;
            self.seen = None;
            self.error = None;
            self.loading_pictures = None;
            self.list.reset(0);
            self.selecting.clear();
            self.path = path;
        }
        self.marked = None;
        self.wanted = wanted;
        self.go_to_wanted();
        self.set_visible(true, cx);
        cx.notify();
    }

    /// While hidden (its tab is not in front) the file is left alone; when
    /// it shows again it is looked at at once.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.follow = visible.then(|| cx.spawn(Self::follow));
    }

    async fn follow(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        while let Ok((path, seen)) = this.update(cx, |this, _| (this.path.clone(), this.seen)) {
            let version = cx
                .background_executor()
                .spawn(async move {
                    match seen {
                        None => Some(documents::read(&path)),
                        Some(stamp) => documents::read_again(&path, stamp),
                    }
                })
                .await;
            if let Some(version) = version {
                if this.update(cx, |this, cx| this.take(version, cx)).is_err() {
                    return;
                }
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        }
    }

    fn take(&mut self, version: Version, cx: &mut Context<Self>) {
        self.seen = Some(version.stamp);
        match version.document {
            Ok(document) => {
                self.error = None;
                self.replace(Arc::new(document), cx);
                self.go_to_wanted();
                self.load_pictures(cx);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    /// Only the rows that changed are laid out anew, so what is on screen
    /// stays where it is while the file grows.
    fn replace(&mut self, new: Arc<Document>, cx: &mut Context<Self>) {
        let old = self.document.replace(new.clone());
        let old = old.as_ref().map_or(&[][..], |d| &d.rows);
        let Some(change) = Change::between(old, &new.rows) else {
            return;
        };
        let top = self.list.logical_scroll_top();
        self.list.splice(change.old.clone(), change.new.len());
        if change.old.contains(&top.item_ix) {
            // The list goes to the first change otherwise.
            let row = change.follow(top.item_ix, old, &new.rows);
            let same = old.get(top.item_ix) == new.rows.get(row);
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: if same { top.offset_in_item } else { px(0.0) },
            });
        }
        self.marked = self.marked.and_then(|row| {
            let place = Place {
                row,
                ..Place::default()
            };
            change.moved(place).map(|place| place.row)
        });
        self.selecting.follow(|place| change.moved(place));
        self.search_again(|place| change.moved(place), cx);
    }

    fn go_to_wanted(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        let ix = match self.wanted.take() {
            Some(Wanted::Heading(heading)) => document.heading(&heading),
            Some(Wanted::Line(line)) => {
                self.marked = document.row_of_line(line);
                self.marked.map(|row| row.saturating_sub(LINES_ABOVE))
            }
            None => None,
        };
        if let Some(ix) = ix {
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.0),
            });
        }
    }

    fn load_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let missing = document.rows.iter().any(
            |row| matches!(&row.kind, Kind::Image { src, .. } if !self.pictures.contains_key(src)),
        );
        if !missing {
            return;
        }
        let path = self.path.clone();
        let home = cx.try_global::<PathResolver>().and_then(|r| r.home.clone());
        let renderer = cx.svg_renderer();
        let load = cx.background_executor().spawn(async move {
            documents::pictures(&document, &path, home.as_deref(), &renderer)
        });
        self.loading_pictures = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let pictures = load.await;
            this.update(cx, |this, cx| {
                this.drop_pictures(cx);
                this.pictures = pictures.into_iter().collect();
                this.list.remeasure();
                cx.notify();
            })
            .ok();
        }));
    }

    /// Lets go of the pictures, also where the windows drew them.
    fn drop_pictures(&mut self, cx: &mut App) {
        for (_, picture) in self.pictures.drain() {
            cx.drop_image(picture, None);
        }
    }

    fn follow_link(&mut self, link: &str, cx: &mut Context<Self>) {
        // The release ended a selection, not a click.
        if self.selecting.range().is_some() {
            return;
        }
        let (target, heading) = match link_to(link) {
            Some(Destination::Heading(heading)) => {
                self.wanted = Some(Wanted::Heading(heading));
                self.go_to_wanted();
                return cx.notify();
            }
            Some(Destination::Url(url)) => (LinkTarget::Url(url), None),
            Some(Destination::File(file, heading)) => match documents::beside(&self.path, &file) {
                Some(path) => (LinkTarget::Path(path), heading),
                None => return,
            },
            None => return,
        };
        let this = cx.weak_entity();
        let done: OnDone = Box::new(move |action, cx| {
            if let LinkAction::Document(path) = action {
                let path = path.clone();
                this.update(cx, |this, cx| {
                    this.open(path, heading.map(Wanted::Heading), cx)
                })
                .ok();
            } else if let Some(toast) = notice::link_toast(action) {
                notice::show(cx, toast);
            }
        });
        activate(target, How::Reader, done, cx);
    }

    /// Scrolls down by `by` px, up when negative, a page or so at most.
    pub fn scroll(&mut self, by: f32, cx: &mut Context<Self>) {
        self.list.scroll_by(px(by.clamp(-OVERDRAW, OVERDRAW)));
        cx.notify();
    }

    fn page(&self) -> f32 {
        let height = f32::from(self.list.viewport_bounds().size.height);
        (height - PAGE_OVERLAP).max(LINE_STEP)
    }

    fn head(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let home = cx.try_global::<PathResolver>().and_then(|r| r.home.clone());
        let folder = tilde(self.path.parent().unwrap_or(Path::new("")), home.as_deref());
        let note = match (self.error, &self.document) {
            (Some(ReadError::NotAFile), Some(_)) => Some("deleted"),
            (Some(ReadError::TooLarge), Some(_)) => Some("too large to update"),
            (Some(ReadError::NotText), Some(_)) => Some("no longer text"),
            _ => None,
        };
        let copied = self.path.clone();
        let opened = self.path.clone();
        let close = cx.weak_entity();
        type_scale::mono_meta(div())
            .flex_none()
            .h(px(PANE_HEAD_HEIGHT))
            .pl(px(PANE_HEAD_PAD_X))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_b(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .child(
                div()
                    .flex_none()
                    .text_color(look.color(TokenKey::Fg))
                    .child(name.into_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.color(TokenKey::Fg3))
                    .child(folder),
            )
            .children(note.map(|note| {
                div()
                    .flex_none()
                    .text_color(look.color(TokenKey::Yellow))
                    .child(note)
            }))
            .child(
                button(
                    "reader-open",
                    "Open in default app",
                    ButtonKind::Ghost,
                    HEAD_BUTTON,
                )
                .pad_x(8.0)
                .on_click(move |_, cx| {
                    let done: OnDone = Box::new(|action, cx| {
                        if let Some(toast) = notice::link_toast(action) {
                            notice::show(cx, toast);
                        }
                    });
                    activate(LinkTarget::Path(opened.clone()), How::DefaultApp, done, cx);
                }),
            )
            .child(
                div()
                    .id("reader-copy-path-tip")
                    .tooltip(|_, cx| tooltip("Copy path".into(), cx))
                    .child(
                        icon_button("reader-copy-path", Icon::Copy, HEAD_BUTTON, "Copy path")
                            .radius(RADIUS_KBD)
                            .on_click(move |_, cx| {
                                let path = copied.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(path));
                                notice::show(cx, Toast::success("Path copied"));
                            }),
                    ),
            )
            .child(
                div()
                    .id("reader-close-tip")
                    .tooltip(|_, cx| tooltip("Close (Esc)".into(), cx))
                    .child(
                        icon_button("reader-close", Icon::Close, HEAD_BUTTON, "Close reader")
                            .radius(RADIUS_KBD)
                            .on_click(move |_, cx| {
                                close.update(cx, |_, cx| cx.emit(ReaderEvent::Close)).ok();
                            }),
                    ),
            )
    }

    /// The document, or why there is none.
    fn page_or_reason(&self, look: &Look, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(document) = self.document.clone() else {
            let reason = match self.error {
                Some(ReadError::NotAFile) => "This file is gone or can't be read.",
                Some(ReadError::TooLarge) => "This file is too large to show here.",
                Some(ReadError::NotText) => "This is not a text file.",
                None => "",
            };
            return type_scale::body(div())
                .p(px(24.0))
                .text_color(look.color(TokenKey::Fg3))
                .child(reason)
                .into_any_element();
        };
        let this = cx.weak_entity();
        let on_link: OnLink = Rc::new(move |link, _, cx| {
            this.update(cx, |this, cx| this.follow_link(link, cx)).ok();
        });
        let pictures = self.pictures.clone();
        self.drawn.clear();
        let drawn = self.drawn.clone();
        let find = self.find.as_ref();
        let marks = Marks {
            selection: self.selecting.range(),
            found: find.map(|f| f.found.clone()).unwrap_or_default(),
            current: find.and_then(|f| f.current),
        };
        let size = TextSize::current(cx);
        let last = document.rows.len().saturating_sub(1);
        let truncated = document.truncated;
        let marked = self.marked;
        let last_line = document.lines.last().copied();
        let note = look.color(TokenKey::Fg3);
        list(self.list.clone(), move |ix, _, cx| {
            let Some(shown) = document.rows.get(ix) else {
                return div().into_any_element();
            };
            let picture = match &shown.kind {
                Kind::Image { src, .. } => pictures.get(src).cloned(),
                _ => None,
            };
            let look = look::current(cx);
            let drawn = row(
                shown,
                &RowContext {
                    ix,
                    quote_goes_on: ix > 0 && document.rows[ix - 1].quotes > 0,
                    look,
                    on_link: &on_link,
                    marks: &marks,
                    drawn: &drawn,
                    size,
                    picture,
                    line: document.lines.get(ix).copied(),
                    last_line,
                    marked: marked == Some(ix),
                },
            );
            // Room under the end, also for the badge in the corner.
            div()
                .w_full()
                .when(ix == last, |el| el.pb(px(64.0)))
                .child(drawn)
                .when(ix == last && truncated, |el| {
                    el.child(
                        type_scale::desc(div())
                            .p(px(24.0))
                            .text_color(note)
                            .child("The rest of this file is not shown."),
                    )
                })
                .into_any_element()
        })
        .size_full()
        .into_any_element()
    }
}

impl ReaderView {
    /// What the keys do while the page has them; in the find bar's field
    /// they type.
    fn page_keys(&self, page: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        page.key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                if this.find_bar().is_some() {
                    this.close_find(window, cx);
                } else {
                    cx.emit(ReaderEvent::Close);
                }
            }))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(-LINE_STEP, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(LINE_STEP, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll(-this.page(), cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll(this.page(), cx)))
            .on_action(cx.listener(|this, _: &ToStart, _, cx| {
                this.list.scroll_to(ListOffset::default());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToEnd, _, cx| {
                this.list.scroll_to_end();
                cx.notify();
            }))
            .on_action(cx.listener(Self::select_all))
            // Only with a selection, so the menu item follows it.
            .when(self.selecting.range().is_some(), |page| {
                page.on_action(cx.listener(Self::copy))
            })
    }

    /// What they do in all of the reader, which would go to the terminal
    /// otherwise.
    fn keys(&self, el: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let size = |change: fn(TextSize) -> TextSize| {
            move |cx: &mut App| {
                let size = change(TextSize::current(cx));
                cx.set_global(size);
            }
        };
        let (larger, smaller) = (size(TextSize::larger), size(TextSize::smaller));
        let designed = size(|_| TextSize::default());
        let el = el
            .on_action(cx.listener(|_, _: &crate::actions::ClosePane, _, cx| {
                if !crate::platform::key_is_held() {
                    cx.emit(ReaderEvent::Close);
                }
            }))
            .on_action(move |_: &ZoomIn, _, cx| larger(cx))
            .on_action(move |_: &ZoomOut, _, cx| smaller(cx))
            .on_action(move |_: &ZoomReset, _, cx| designed(cx))
            .on_action(cx.listener(|this, _: &crate::actions::Find, window, cx| {
                this.toggle_find(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)));
        // Not in this view's own update: the bar searches it.
        let step = |by: FindStep| {
            let bar = self.find_bar().cloned();
            move |cx: &mut App| {
                if let Some(bar) = &bar {
                    bar.update(cx, |bar, cx| bar.run(by, cx));
                }
            }
        };
        let (next, previous) = (step(FindStep::Next), step(FindStep::Prev));
        el.on_action(move |_: &FindNext, _, cx| next(cx))
            .on_action(move |_: &FindPrev, _, cx| previous(cx))
    }
}

impl Render for ReaderView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let focus = self.focus.clone();
        let label = SharedString::from(format!("Reader, {}", self.path.display()));
        let this = cx.weak_entity();
        let settle = canvas(
            move |_, _, cx| {
                let this = this.clone();
                cx.defer(move |cx| {
                    this.update(cx, |this, cx| this.settle(cx)).ok();
                });
            },
            |_, _, _, _| {},
        );
        let page = div()
            .id("reader-page")
            .flex_1()
            .min_h_0()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    window.focus(&focus, cx);
                    this.press(event, cx);
                }),
            )
            .child(self.page_or_reason(&look, cx))
            .child(settle.absolute().size_0())
            .child(self.pointer(cx));
        let page = self.page_keys(page, cx);
        let whole = div()
            .id("reader")
            .debug_selector(|| "reader".into())
            .role(gpui::Role::Document)
            .aria_label(label)
            // A release goes on to the terminals: it may end a selection that
            // was dragged over here.
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .track_focus(&self.whole);
        self.keys(whole, cx)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(look.color(TokenKey::Bg))
            .probe("reader")
            .child(self.head(&look, cx))
            .child(page)
            .children(self.bar())
    }
}
