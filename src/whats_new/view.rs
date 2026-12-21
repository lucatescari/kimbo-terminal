//! The What's new dialog: every entry it was given, newest first, with its
//! pictures. The bubble's Read all notes opens it, and so does About.
//!
//! A header (Kimbo when the badge is on, the title, how many updates were
//! missed, a close button), the entries in a scrolling column (each its
//! version as a tag, its date and its blocks, a line between them), and a
//! footer (a link to the full changelog, Got it). Pictures load on the
//! background executor through an [`ImageLoader`]; a quiet placeholder
//! holds their place, and one that fails drops out.
//!
//! It never changes the window itself: it asks its window to close it
//! through [`WhatsNewEvent`]. Keys: it takes the focus (on Got it); Enter
//! and Escape close it, as does the focus leaving it while the window is
//! key. A press and release on the scrim closes it.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    actions, div, img, px, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, ImageSource, KeyBinding, MouseButton, ObjectFit, RenderImage, Role, ScrollEvent,
    ScrollHandle, SharedString, Stateful, Subscription, Task, Window,
};

use crate::look::metrics::{LINE, RADIUS_DIALOG, RADIUS_PILL, RADIUS_ROW};
use crate::look::ui::{floating_layer, key_cap};
use crate::look::{self, text, Icon, Look, TokenKey};
use crate::mascot::sprite::Picture as Mascot;
use crate::ui::{button, icon_button, ButtonKind, ModalMotion, Probe};
use crate::whats_new::notes::{Block, Entry};
use crate::whats_new::parts::{entry_head, points};
use crate::whats_new::rich::rich;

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
pub const CLOSE: &str = "Close";
pub const CHANGELOG: &str = "Full changelog";
pub const CHANGELOG_URL: &str =
    "https://github.com/lucatescari/kimbo-terminal/blob/main/CHANGELOG.md";
pub const WIDTH: f32 = 540.0;
/// An image's most height, and its placeholder's height.
pub const IMAGE_MAX_HEIGHT: f32 = 320.0;
/// At most this many images load per showing; the rest drop out.
pub const MAX_IMAGES: usize = 10;
/// The card's most height, as a share of the window's.
const MAX_HEIGHT_SHARE: f32 = 0.8;
/// Around the card's content, and inside the header and footer.
const PAD_X: f32 = 24.0;
const MARGIN: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 32.0;
const CLOSE_SIZE: f32 = 32.0;
const MASCOT_W: f32 = 36.0;
const MASCOT_H: f32 = 32.0;
const ENTRY_PAD_TOP: f32 = 18.0;
const ENTRY_PAD_BOTTOM: f32 = 22.0;
const BLOCK_GAP: f32 = 14.0;

/// "2 updates since you last looked".
pub fn missed_label(n: usize) -> Option<String> {
    (n > 1).then(|| format!("{n} updates since you last looked"))
}

/// What the dialog asks its window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhatsNewEvent {
    /// The user closed it (Got it, the close button, Enter, Escape, the
    /// scrim).
    Dismiss,
    /// Something else took the keys: it closes, but was not read.
    FocusLost,
}

/// The image blocks' states, by (entry, block).
type Pictures = HashMap<(usize, usize), Picture>;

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
    /// The entries are the ones missed since the user last looked (not
    /// About's newest few): the header counts them.
    missed: bool,
    pictures: Pictures,
    scroll: ScrollHandle,
    scrim_press: bool,
    modal: ModalMotion,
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
    /// Takes the keys, on Got it, and starts loading the images. `missed`:
    /// the entries are the unread ones, not About's newest.
    pub fn new(
        entries: Vec<Entry>,
        images: ImageLoader,
        missed: bool,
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
        let (pictures, loads) = Self::load_pictures(&entries, images, cx);
        WhatsNewView {
            focus,
            ok,
            entries,
            missed,
            pictures,
            scroll: ScrollHandle::new(),
            scrim_press: false,
            modal: ModalMotion::new(),
            _loads: loads,
            _focus_out: focus_out,
        }
    }

    /// Starts loading the first [`MAX_IMAGES`] images; the rest fail.
    fn load_pictures(
        entries: &[Entry],
        images: ImageLoader,
        cx: &mut Context<Self>,
    ) -> (Pictures, Vec<Task<()>>) {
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
                    this.update(cx, |this, cx| {
                        let picture = got.map_or(Picture::Failed, Picture::Ready);
                        this.pictures.insert((n, k), picture);
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        (pictures, loads)
    }

    /// Takes the keys again, on Got it.
    pub fn take_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.ok, cx);
    }

    /// The versions it lists, in order (a test seam).
    pub fn shown(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.version.clone()).collect()
    }

    /// Kimbo (with the badge on), the title, the missed count, close.
    fn header(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let close = icon_button("whats-new-close", Icon::Close, CLOSE_SIZE, CLOSE)
            .radius(RADIUS_PILL)
            .on_click(move |_, cx| {
                this.update(cx, |_, cx| cx.emit(WhatsNewEvent::Dismiss))
                    .ok();
            });
        let missed = self
            .missed
            .then(|| missed_label(self.entries.len()))
            .flatten();
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .pt(px(16.0))
            .pb(px(14.0))
            .pl(px(PAD_X))
            .pr(px(16.0))
            .border_b(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .when(look.mascot.enabled, |el| {
                let skin = &crate::settings::current(cx).prefs.kimbo_skin;
                el.child(
                    img(crate::mascot::skin::skin(skin).path(Mascot::Happy))
                        .flex_none()
                        .w(px(MASCOT_W))
                        .h(px(MASCOT_H))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(
                text::body_medium(div())
                    .flex_1()
                    .text_size(px(16.0))
                    .line_height(px(22.0))
                    .text_color(look.color(TokenKey::Fg))
                    .child(TITLE),
            )
            .children(missed.map(|label| {
                text::mono_meta(div())
                    .text_color(look.color(TokenKey::Fg3))
                    .child(label)
            }))
            .child(close)
    }

    /// One entry: its head, its blocks, a line under all but the last.
    fn entry(&self, n: usize, entry: &Entry, content_w: f32, look: &Look) -> AnyElement {
        let last = n + 1 == self.entries.len();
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
            .pt(px(ENTRY_PAD_TOP))
            .pb(px(ENTRY_PAD_BOTTOM))
            .when(!last, |el| {
                el.border_b(px(LINE))
                    .border_color(look.color(TokenKey::Line))
            })
            .child(entry_head(look, entry, n == 0))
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
            Block::Bullets(items) => points(look, &id, items).into_any_element(),
            Block::Image { alt, .. } => self.picture(n, k, alt, content_w, look)?,
        })
    }

    /// An image block: a placeholder while it loads, the picture the
    /// column's width when it has, nothing when it failed.
    fn picture(
        &self,
        n: usize,
        k: usize,
        alt: &str,
        content_w: f32,
        look: &Look,
    ) -> Option<AnyElement> {
        let name = format!("whats-new-image-{n}-{k}");
        let picture = match self.pictures.get(&(n, k)).cloned()? {
            Picture::Failed => return None,
            Picture::Loading => div()
                .w_full()
                .h(px(IMAGE_MAX_HEIGHT))
                .rounded(px(RADIUS_ROW))
                .bg(look.color(TokenKey::Raised))
                .into_any_element(),
            Picture::Ready(image) => {
                let (w, h) = image_size(&image, content_w);
                let selector = name.clone();
                img(ImageSource::Render(image))
                    .debug_selector(move || selector)
                    .id(SharedString::from(format!("whats-new-img-{n}-{k}")))
                    .role(Role::Image)
                    .aria_label(SharedString::from(alt.to_string()))
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(RADIUS_ROW))
                    .into_any_element()
            }
        };
        Some(
            div()
                .flex()
                .justify_center()
                .child(framed(look, picture).probe(name))
                .into_any_element(),
        )
    }

    /// The changelog link, the Enter key cap and Got it.
    fn footer(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let ok = button(
            "whats-new-ok-button",
            OK,
            ButtonKind::Primary,
            BUTTON_HEIGHT,
        )
        .ring_on_focus()
        .track_focus(&self.ok)
        .on_click(move |_, cx| {
            this.update(cx, |_, cx| cx.emit(WhatsNewEvent::Dismiss))
                .ok();
        });
        let changelog = button(
            "whats-new-changelog",
            CHANGELOG,
            ButtonKind::Ghost,
            BUTTON_HEIGHT,
        )
        .pad_x(8.0)
        .on_click(|_, cx| cx.open_url(CHANGELOG_URL));
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .pt(px(12.0))
            .pb(px(14.0))
            // The ghost button's padding lines its text up with the
            // content.
            .pl(px(PAD_X - 8.0))
            .pr(px(16.0))
            .border_t(px(LINE))
            .border_color(look.color(TokenKey::Line))
            // A row, so the button keeps its own width at the start.
            .child(div().flex_1().flex().flex_row().child(changelog))
            .child(key_cap("⏎").color(TokenKey::Fg3))
            .child(div().debug_selector(|| "whats-new-ok".into()).child(ok))
    }

    /// The scrim over the window: a press and release on it closes the
    /// dialog; nothing reaches what is under it.
    fn scrim(&self, look: &Look, presence: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("whats-new-overlay")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(crate::ui::scrim(look, presence))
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
    }
}

/// `picture` with a 1 px `line` ring drawn over its edge, so the ring
/// takes no room from it.
fn framed(look: &Look, picture: AnyElement) -> Div {
    div().relative().child(picture).child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(px(RADIUS_ROW))
            .border(px(LINE))
            .border_color(look.color(TokenKey::Line)),
    )
}

/// The size an image is drawn at in a column `content_w` wide: the whole
/// width at its own aspect, at most [`IMAGE_MAX_HEIGHT`] high.
pub fn image_size(image: &RenderImage, content_w: f32) -> (f32, f32) {
    let size = image.size(0);
    let (iw, ih) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
    let h = (content_w * ih / iw).min(IMAGE_MAX_HEIGHT);
    (h * iw / ih, h)
}

impl Render for WhatsNewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = self.modal.presence(window, cx);
        let look = look::current(cx).clone();
        let viewport = window.viewport_size();
        let card_w = WIDTH.min(f32::from(viewport.width) - 2.0 * MARGIN);
        // Inside the padding and the card's 1 px edge.
        let content_w = card_w - 2.0 * (PAD_X + LINE);
        let max_h = f32::from(viewport.height) * MAX_HEIGHT_SHARE;
        let entries: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(n, e)| self.entry(n, e, content_w, &look))
            .collect();
        let body = div()
            .id("whats-new-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(PAD_X))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(entries);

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
                .w(px(card_w))
                .max_h(px(max_h))
                .overflow_hidden()
                .rounded(px(RADIUS_DIALOG))
                .bg(look.color(TokenKey::Surface)),
        )
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(self.header(&look, cx))
        .child(body)
        .child(self.footer(&look, cx));

        self.scrim(&look, presence, cx)
            .w(viewport.width)
            .h(viewport.height)
            .child(crate::ui::dialog_card(card, presence))
    }
}
