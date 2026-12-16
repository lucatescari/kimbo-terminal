//! The What's new dialog: a scrim and a card, like the welcome popup,
//! listing the entries it was given (newest first) and a Got it button.
//! Images load on the background executor through an [`ImageLoader`]; a
//! quiet placeholder holds their place, and one that fails drops out.
//!
//! It never changes the window itself: it asks its window to close it
//! through [`WhatsNewEvent`]. Keys: it takes the focus (on Got it); Enter
//! and Escape close it, as does the focus leaving it while the window is
//! key. A press and release on the scrim closes it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    actions, div, img, px, AnyElement, App, Context, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, ImageSource, InteractiveText, KeyBinding, MouseButton, ObjectFit,
    RenderImage, Role, ScrollEvent, ScrollHandle, SharedString, StyledText, Subscription, Task,
    UnderlineStyle, Window,
};

use crate::look::metrics::{LINE, RADIUS_DIALOG, RADIUS_ROW_TIGHT};
use crate::look::ui::floating_layer;
use crate::look::widgets::{button, ButtonKind, Probe};
use crate::look::{self, text, Look, TokenKey};
use crate::whats_new::notes::{Block, Entry, Span};

/// The key context of the dialog's bindings.
pub const KEY_CONTEXT: &str = "WhatsNew";

actions!(
    whats_new,
    [
        /// Close the dialog (enter, escape).
        Close,
    ]
);

/// The dialog's bindings, under [`KEY_CONTEXT`].
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", Close, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Close, Some(KEY_CONTEXT)),
    ]
}

/// Given an entry's image `src`, the decoded image, or `None` when it
/// cannot be had. Blocks; called on the background executor.
pub type ImageLoader = Arc<dyn Fn(&str) -> Option<Arc<RenderImage>> + Send + Sync>;

pub const TITLE: &str = "What's new";
pub const OK: &str = "Got it";
pub const WIDTH: f32 = 560.0;
/// The card's most height, as a share of the window's.
const MAX_HEIGHT_SHARE: f32 = 0.8;
const PAD: f32 = 28.0;
const GAP: f32 = 16.0;
/// The card keeps this far from the window's edges.
const MARGIN: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 36.0;
const OK_PAD_X: f32 = 20.0;
/// An image's most height, and its placeholder's height.
pub const IMAGE_MAX_HEIGHT: f32 = 320.0;
/// At most this many images load per showing; the rest drop out.
pub const MAX_IMAGES: usize = 10;
const ENTRY_GAP: f32 = 28.0;
const BLOCK_GAP: f32 = 10.0;
const BULLET_GAP: f32 = 4.0;

/// What the dialog asks its window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhatsNewEvent {
    /// The user closed it (Got it, Enter, Escape, the scrim).
    Dismiss,
    /// Something else took the keys: it closes, but was not read.
    FocusLost,
}

/// An image block's state.
#[derive(Clone)]
enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct WhatsNewView {
    focus: FocusHandle,
    ok: FocusHandle,
    entries: Vec<Entry>,
    /// By (entry, block).
    pictures: HashMap<(usize, usize), Picture>,
    scroll: ScrollHandle,
    scrim_press: bool,
    modal: crate::ui::ModalMotion,
    _loads: Vec<Task<()>>,
    _focus_out: Subscription,
}

impl EventEmitter<WhatsNewEvent> for WhatsNewView {}

impl Focusable for WhatsNewView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WhatsNewView {
    /// Takes the keys, on Got it, and starts loading the images.
    pub fn new(
        entries: Vec<Entry>,
        images: ImageLoader,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let ok = cx.focus_handle().tab_stop(true);
        let focus_out = cx.on_focus_out(&focus, window, |_, _, window, cx| {
            if window.is_window_active() {
                cx.emit(WhatsNewEvent::FocusLost)
            }
        });
        window.focus(&ok, cx);
        let mut pictures = HashMap::new();
        let mut loads = Vec::new();
        for (n, entry) in entries.iter().enumerate() {
            for (k, block) in entry.blocks.iter().enumerate() {
                let Block::Image { src, .. } = block else {
                    continue;
                };
                if loads.len() == MAX_IMAGES {
                    pictures.insert((n, k), Picture::Failed);
                    continue;
                }
                pictures.insert((n, k), Picture::Loading);
                let (images, src) = (images.clone(), src.clone());
                loads.push(cx.spawn(async move |this, cx| {
                    let got = cx
                        .background_executor()
                        .spawn(async move { images(&src) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let picture = got.map_or(Picture::Failed, Picture::Ready);
                        this.pictures.insert((n, k), picture);
                        cx.notify();
                    });
                }));
            }
        }
        WhatsNewView {
            focus,
            ok,
            entries,
            pictures,
            scroll: ScrollHandle::new(),
            scrim_press: false,
            modal: crate::ui::ModalMotion::new(),
            _loads: loads,
            _focus_out: focus_out,
        }
    }

    /// Takes the keys again, on Got it.
    pub fn take_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.ok, cx);
    }

    /// The versions it lists, in order (a test seam).
    pub fn shown(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.version.clone()).collect()
    }

    fn entry(&self, n: usize, entry: &Entry, content_w: f32, look: &Look) -> AnyElement {
        let head = match &entry.date {
            Some(date) => format!("{} · {date}", entry.version),
            None => entry.version.clone(),
        };
        let blocks = entry
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(k, block)| self.block(n, k, block, content_w, look));
        div()
            .debug_selector(move || format!("whats-new-entry-{n}"))
            .flex()
            .flex_col()
            .gap(px(BLOCK_GAP))
            .when(n > 0, |el| el.mt(px(ENTRY_GAP)))
            .child(
                text::desc(div())
                    .text_color(look.color(TokenKey::Fg2))
                    .child(head),
            )
            .children(blocks)
            .into_any_element()
    }

    fn block(
        &self,
        n: usize,
        k: usize,
        block: &Block,
        content_w: f32,
        look: &Look,
    ) -> Option<AnyElement> {
        let id = format!("whats-new-text-{n}-{k}");
        Some(match block {
            Block::Paragraph(spans) => text::body(div())
                .text_color(look.color(TokenKey::Fg))
                .child(rich(id, spans, look))
                .into_any_element(),
            Block::Heading(spans) => text::body(div())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(look.color(TokenKey::Fg))
                .child(rich(id, spans, look))
                .into_any_element(),
            Block::Bullets(items) => div()
                .flex()
                .flex_col()
                .gap(px(BULLET_GAP))
                .children(items.iter().enumerate().map(|(i, spans)| {
                    text::body(div())
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .text_color(look.color(TokenKey::Fg))
                        .child(
                            div()
                                .flex_none()
                                .text_color(look.color(TokenKey::Fg3))
                                .child("•"),
                        )
                        .child(div().flex_1().min_w_0().child(rich(
                            format!("{id}-{i}"),
                            spans,
                            look,
                        )))
                }))
                .into_any_element(),
            Block::Image { alt, .. } => {
                let picture = self
                    .pictures
                    .get(&(n, k))
                    .cloned()
                    .unwrap_or(Picture::Failed);
                let name = format!("whats-new-image-{n}-{k}");
                match picture {
                    Picture::Failed => return None,
                    Picture::Loading => div()
                        .w_full()
                        .h(px(IMAGE_MAX_HEIGHT))
                        .rounded(px(RADIUS_ROW_TIGHT))
                        .bg(look.color(TokenKey::Raised))
                        .into_any_element(),
                    Picture::Ready(image) => {
                        let (w, h) = image_size(&image, content_w);
                        let probe = name.clone();
                        div()
                            .flex()
                            .justify_center()
                            .child(
                                div().relative().probe(probe).child(
                                    img(ImageSource::Render(image))
                                        .debug_selector(move || name)
                                        .id(SharedString::from(format!("whats-new-img-{n}-{k}")))
                                        .role(Role::Image)
                                        .aria_label(SharedString::from(alt.clone()))
                                        .w(px(w))
                                        .h(px(h))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(px(RADIUS_ROW_TIGHT)),
                                ),
                            )
                            .into_any_element()
                    }
                }
            }
        })
    }
}

/// The size an image is drawn at in a column `content_w` wide: the whole
/// width at its own aspect, at most [`IMAGE_MAX_HEIGHT`] high.
pub fn image_size(image: &RenderImage, content_w: f32) -> (f32, f32) {
    let size = image.size(0);
    let (iw, ih) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
    let h = (content_w * ih / iw).min(IMAGE_MAX_HEIGHT);
    (h * iw / ih, h)
}

/// `spans` as one wrapping text: bold, code and links styled, links open
/// in the browser.
fn rich(id: String, spans: &[Span], look: &Look) -> AnyElement {
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let range = start..text.len();
        let mut style = HighlightStyle::default();
        if span.bold {
            style.font_weight = Some(FontWeight::SEMIBOLD);
        }
        if span.code {
            style.background_color = Some(look.color(TokenKey::Raised));
        }
        if let Some(url) = &span.link {
            style.color = Some(look.color(TokenKey::Accent));
            style.underline = Some(UnderlineStyle {
                thickness: px(LINE),
                ..UnderlineStyle::default()
            });
            links.push((range.clone(), url.clone()));
        }
        if style != HighlightStyle::default() {
            highlights.push((range, style));
        }
    }
    let styled = StyledText::new(text).with_highlights(highlights);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
    InteractiveText::new(SharedString::from(id), styled)
        .on_click(ranges, move |ix, _, cx| {
            if let Some(url) = urls.get(ix) {
                cx.open_url(url);
            }
        })
        .into_any_element()
}

impl Render for WhatsNewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.modal.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let card_w = WIDTH.min(f32::from(viewport.width) - 2.0 * MARGIN);
        // Inside the padding and the card's 1 px edge.
        let content_w = card_w - 2.0 * (PAD + LINE);
        let max_h = f32::from(viewport.height) * MAX_HEIGHT_SHARE;
        let entries: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(n, e)| self.entry(n, e, content_w, &look))
            .collect();

        let this = cx.entity().downgrade();
        let ok = button(
            "whats-new-ok-button",
            OK,
            ButtonKind::Primary,
            BUTTON_HEIGHT,
        )
        .pad_x(OK_PAD_X)
        .ring_on_focus()
        .track_focus(&self.ok)
        .on_click(move |_, cx| {
            let _ = this.update(cx, |_, cx| cx.emit(WhatsNewEvent::Dismiss));
        });

        let card = floating_layer(
            &look,
            div()
                .id("whats-new")
                .debug_selector(|| "whats-new".into())
                .probe_bordered("whats-new", LINE)
                .role(Role::Dialog)
                .aria_label(TITLE)
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(WhatsNewEvent::Dismiss)))
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(GAP))
                .w(px(card_w))
                .max_h(px(max_h))
                .p(px(PAD))
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(
            text::title(div())
                .flex_none()
                .text_color(look.color(TokenKey::Fg))
                .child(TITLE),
        )
        .child(
            div()
                .id("whats-new-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(entries),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .flex_row()
                .justify_end()
                .child(div().debug_selector(|| "whats-new-ok".into()).child(ok)),
        );
        let card = crate::ui::dialog_card(card, presence);

        div()
            .id("whats-new-overlay")
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(crate::ui::scrim(&look, presence))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.scrim_press = true;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.scrim_press) {
                        cx.emit(WhatsNewEvent::Dismiss);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .child(card)
    }
}
