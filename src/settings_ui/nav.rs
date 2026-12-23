//! The dialog's left side: the search, the list of pages (or what the
//! search found) and the Close button.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, FontWeight, Role, SharedString};

use super::{SettingsEvent, SettingsPage, SettingsView};
use crate::look::metrics::{LINE, RADIUS_DIALOG, RADIUS_PILL, SETTINGS_NAV_WIDTH};
use crate::look::ui::key_cap;
use crate::look::{self, text, TokenKey};
use crate::settings;
use crate::ui::{nav_item, Probe};

const NAV_PAD_TOP: f32 = 20.0;
const NAV_PAD_X: f32 = 12.0;
const NAV_PAD_BOTTOM: f32 = 16.0;
const NAV_GAP: f32 = 2.0;
const NAV_HEAD_PAD_X: f32 = 10.0;
const NAV_HEAD_PAD_BOTTOM: f32 = 12.0;
const SEARCH_MARGIN_BOTTOM: f32 = 12.0;
const CLOSE_HEIGHT: f32 = 36.0;
const CLOSE_GAP: f32 = 8.0;

impl SettingsView {
    /// The items scroll above the pinned Close button when the dialog is
    /// short.
    fn page_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let density = settings::current(cx).prefs.density;
        let items: Vec<AnyElement> = SettingsPage::ALL
            .iter()
            .map(|&page| {
                let selector = page.nav_selector();
                nav_item(
                    SharedString::from(selector.clone()),
                    page.icon(),
                    page.label(),
                    page == self.page,
                    density,
                )
                // `nav_item`'s `Role::Tab`, not `Link`: AccessKit's macOS
                // adapter drops `selected` on links, and VoiceOver must
                // hear which page is current.
                .debug_selector({
                    let selector = selector.clone();
                    move || selector.clone()
                })
                .probe(selector.clone())
                .on_click(cx.listener(move |this, _, window, cx| this.set_page(page, window, cx)))
                .into_any_element()
            })
            .collect();
        div()
            .id("settings-nav-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(NAV_GAP))
            .overflow_y_scroll()
            .track_scroll(&self.nav_scroll)
            .children(items)
            .into_any_element()
    }

    pub(super) fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let close = div()
            .id("settings-close")
            .debug_selector(|| "settings-close".into())
            .probe("settings-close")
            .role(Role::Button)
            .aria_label("Close")
            .track_focus(&self.close_focus)
            .tab_index(0)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(CLOSE_GAP))
            .h(px(CLOSE_HEIGHT))
            .rounded(px(RADIUS_PILL))
            .hover(|s| s.bg(look.color(TokenKey::Hover)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS_PILL))
                    .border(px(LINE))
                    .border_color(look.color(TokenKey::LineStrong)),
            )
            .child(
                text::desc(div())
                    .text_color(look.color(TokenKey::Fg2))
                    .child("Close"),
            )
            .child(key_cap("esc"))
            .cursor(crate::ui::cursor::control(false))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Dismiss)));
        div()
            .id("settings-nav")
            .debug_selector(|| "settings-nav".into())
            .probe("settings-nav")
            .role(Role::Navigation)
            .aria_label("Settings sections")
            // After the page's controls in the Tab order; itself no stop.
            .tab_index(1)
            .tab_stop(false)
            .tab_group()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SETTINGS_NAV_WIDTH))
            .h_full()
            .min_h_0()
            .pt(px(NAV_PAD_TOP))
            .px(px(NAV_PAD_X))
            .pb(px(NAV_PAD_BOTTOM))
            // gpui clips the dialog's children to a square, not to its
            // rounded corners: the nav's fill takes the dialog's inner
            // curve on its left, or its corners show square.
            .rounded_l(px(RADIUS_DIALOG - LINE))
            .bg(look.color(TokenKey::Chrome))
            .border_r(px(LINE))
            .border_color(look.color(TokenKey::Line))
            .child(
                text::desc(div())
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .px(px(NAV_HEAD_PAD_X))
                    .pb(px(NAV_HEAD_PAD_BOTTOM))
                    .text_color(look.color(TokenKey::Fg2))
                    .child("Settings"),
            )
            .child(
                div()
                    .flex_none()
                    .pb(px(SEARCH_MARGIN_BOTTOM))
                    .child(self.search_bar(cx)),
            )
            .child(match self.result_list(cx) {
                Some(results) => results,
                None => self.page_list(cx),
            })
            .child(div().flex_none().h(px(NAV_GAP)))
            .child(close)
    }
}
