//! Finding text in the reader (⌘F), with the kit's find bar.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Focusable, ListOffset, Subscription, Window};
use kimbo_core::excerpt::{find_in, Found, Place};
use kimbo_core::text::search::{step, FindQuery, FindStatus, FindStep, MATCH_LIMIT};

use super::{ReaderEvent, ReaderView, OVERDRAW};
use crate::look::metrics::{FIND_BAR_BOTTOM, FIND_BAR_RIGHT, FIND_BAR_WIDTH};
use crate::ui::find_bar::{FindBar, FindBarEvent, Searchable};

pub(super) struct Find {
    query: FindQuery,
    pub found: std::rc::Rc<[Found]>,
    pub current: Option<usize>,
    more: bool,
    bad_pattern: bool,
}

impl Find {
    fn current(&self) -> Option<Place> {
        self.found.get(self.current?).map(start)
    }
}

fn start(found: &Found) -> Place {
    Place {
        row: found.row,
        part: found.part,
        at: found.range.start,
    }
}

/// The find bar, kept while closed so its query survives.
pub(super) struct Bar {
    view: Entity<FindBar>,
    pub open: bool,
    _events: Subscription,
}

impl Searchable for ReaderView {
    type Event = ReaderEvent;

    fn find(&mut self, query: &FindQuery, by: FindStep, cx: &mut Context<Self>) -> FindStatus {
        let same = self.find.as_ref().is_some_and(|find| find.query == *query);
        if by == FindStep::Restart || !same {
            let from = self.find.as_ref().and_then(Find::current);
            let top = Place {
                row: self.list.logical_scroll_top().item_ix,
                ..Place::default()
            };
            self.search(query.clone(), from.unwrap_or(top));
        } else if let Some(find) = &mut self.find {
            find.current = step(find.current, find.found.len(), by == FindStep::Next);
        }
        if let Some(place) = self.find.as_ref().and_then(Find::current) {
            self.reveal(place);
        }
        cx.notify();
        self.find_status()
    }

    fn clear_find(&mut self, cx: &mut Context<Self>) {
        self.find = None;
        self.revealing = None;
        cx.notify();
    }

    fn find_status_after(&self, event: &ReaderEvent) -> Option<FindStatus> {
        (*event == ReaderEvent::Found).then(|| self.find_status())
    }
}

impl ReaderView {
    pub fn find_status(&self) -> FindStatus {
        match &self.find {
            Some(find) => FindStatus {
                current: find.current,
                total: find.found.len(),
                capped: find.more,
                bad_pattern: find.bad_pattern,
                empty: false,
            },
            None => FindStatus {
                empty: true,
                ..FindStatus::default()
            },
        }
    }

    /// Looks for `query`; the current match is the first from `from` on,
    /// else the first of all.
    fn search(&mut self, query: FindQuery, from: Place) {
        let result = match &self.document {
            Some(document) => find_in(document, &query, MATCH_LIMIT),
            None => Ok((Vec::new(), false)),
        };
        let bad_pattern = result.is_err();
        let (found, more) = result.unwrap_or_default();
        let next = found.iter().position(|f| start(f) >= from);
        self.find = Some(Find {
            query,
            current: next.or((!found.is_empty()).then_some(0)),
            found: found.into(),
            more,
            bad_pattern,
        });
    }

    /// Searches again after the file changed, without moving the page.
    pub(super) fn search_again(
        &mut self,
        moved: impl Fn(Place) -> Option<Place>,
        cx: &mut Context<Self>,
    ) {
        let Some(find) = &self.find else {
            return;
        };
        let from = find.current().and_then(moved).unwrap_or_default();
        self.search(find.query.clone(), from);
        cx.emit(ReaderEvent::Found);
    }

    /// Scrolls to `place`, unless its line is in view. A row is as high as
    /// the window shows it, so the last step is taken once it is drawn.
    fn reveal(&mut self, place: Place) {
        if self.drawn.line(place).is_none() {
            self.list.scroll_to(ListOffset {
                item_ix: place.row,
                offset_in_item: px(0.0),
            });
        }
        self.revealing = Some(place);
    }

    /// Takes that last step, after a frame.
    pub(super) fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.revealing.and_then(|place| self.drawn.line(place)) else {
            return;
        };
        let page = self.list.viewport_bounds();
        // The bar covers the bottom.
        let bottom = page.bottom() - px(FIND_BAR_BOTTOM) * 2.0 - line.size.height * 2.0;
        if line.top() >= page.top() && line.bottom() <= bottom {
            self.revealing = None;
            return;
        }
        let by = f32::from(line.top() - page.top() - page.size.height / 3.0);
        if by.abs() <= OVERDRAW {
            self.revealing = None;
        }
        self.scroll(by, cx);
    }

    /// The open find bar.
    pub fn find_bar(&self) -> Option<&Entity<FindBar>> {
        self.bar.as_ref().filter(|bar| bar.open).map(|b| &b.view)
    }

    /// ⌘F: opens the bar, gives its field the keys, or closes it when the
    /// field has them.
    pub(super) fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_keys = self
            .find_bar()
            .is_some_and(|bar| bar.focus_handle(cx).is_focused(window));
        if has_keys {
            return self.close_find(window, cx);
        }
        let bar = self.bar.get_or_insert_with(|| {
            let view = cx.new(|cx| FindBar::new("Find in file", window, cx));
            let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| {
                let FindBarEvent::Close = event;
                this.close_find(window, cx);
            });
            Bar {
                view,
                open: false,
                _events: events,
            }
        });
        let newly = !std::mem::replace(&mut bar.open, true);
        let field = bar.view.read(cx).field().clone();
        field.update(cx, |field, cx| field.select_all_text(cx));
        window.focus(&field.focus_handle(cx), cx);
        if newly {
            // The bar searches at once, which needs this view.
            let (view, this) = (bar.view.clone(), cx.entity());
            cx.defer(move |cx| view.update(cx, |bar, cx| bar.set_target(&this, cx)));
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.bar {
            bar.open = false;
            let view = bar.view.clone();
            cx.defer(move |cx| view.update(cx, |bar, cx| bar.clear_target(cx)));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The bar over the bottom right of the page.
    pub(super) fn bar(&self) -> Option<AnyElement> {
        let bar = self.find_bar()?.clone();
        let place = div()
            .absolute()
            .left(px(FIND_BAR_RIGHT))
            .right(px(FIND_BAR_RIGHT))
            .bottom(px(FIND_BAR_BOTTOM))
            .flex()
            .justify_end()
            .child(div().flex().min_w_0().w(px(FIND_BAR_WIDTH)).child(bar));
        Some(place.into_any_element())
    }
}
