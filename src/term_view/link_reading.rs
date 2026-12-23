//! "Read in Kimbo" in the terminal's context menu: the file named under
//! the pointer, whatever its type, beside the terminal.

use gpui::Context;
use kimbo_core::reading::Target;

use super::link_hover::HoveredLink;
use super::{TerminalEvent, TerminalView};
use crate::links::open::{activate, How, LinkAction};
use crate::notice;

impl TerminalView {
    /// Keeps the link under the pointer for the context menu that opens
    /// there: the pointer leaves it for the menu.
    pub(super) fn keep_link_for_menu(&mut self) {
        let link = self.hovered_link().filter(|link| link.target.is_file());
        self.menu_link = link.cloned();
    }

    /// The file the open context menu can show.
    pub fn menu_link(&self) -> Option<&HoveredLink> {
        self.menu_link.as_ref()
    }

    pub(super) fn read_link(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.menu_link.take() else {
            return;
        };
        let this = cx.weak_entity();
        activate(
            link.target,
            How::Read,
            Box::new(move |action, cx| {
                if let LinkAction::Document(path) = action {
                    let target = Target {
                        path: path.clone(),
                        line: link.line,
                    };
                    this.update(cx, |_, cx| cx.emit(TerminalEvent::Document(target)))
                        .ok();
                } else if let Some(toast) = notice::link_toast(action) {
                    notice::show(cx, toast);
                }
            }),
            cx,
        );
    }
}
