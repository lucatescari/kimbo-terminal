//! Which dialogs may be up together, which one is on top, and what makes
//! way when another opens.

/// A dialog over the window, the topmost first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    /// A question: goes over any of the others.
    Confirm,
    Palette,
    /// Like the welcome, sits inside an open Settings.
    WhatsNew,
    Welcome,
    Settings,
}

/// What wants to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    Palette,
    Settings,
    Welcome,
    WhatsNew,
    /// The question before a close or a quit, which must not be lost
    /// because Settings is open.
    CloseQuestion,
    /// Any other question.
    Question,
}

/// What happens with an [`Opening`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It opens once these are closed, in this order. They close first:
    /// their focus leaving would else close them under the new dialog, or
    /// close it in turn.
    Open(&'static [Overlay]),
    /// It opens when the welcome closes.
    Wait,
    /// Nothing opens.
    Drop,
}

/// The dialogs that are up.
#[derive(Clone, Copy, Debug, Default)]
pub struct Up {
    pub confirm: bool,
    pub palette: bool,
    pub whats_new: bool,
    pub welcome: bool,
    pub settings: bool,
}

impl Up {
    /// The dialog the user sees on top. It holds the keys.
    pub fn front(self) -> Option<Overlay> {
        [
            (self.confirm, Overlay::Confirm),
            (self.palette, Overlay::Palette),
            (self.whats_new, Overlay::WhatsNew),
            (self.welcome, Overlay::Welcome),
            (self.settings, Overlay::Settings),
        ]
        .into_iter()
        .find_map(|(up, overlay)| up.then_some(overlay))
    }

    /// The welcome shows by itself, as at launch: not under Settings, the
    /// palette or a question.
    pub fn lone_welcome(self) -> bool {
        self.welcome && !self.settings && !self.palette && !self.confirm
    }

    pub fn open(self, opening: Opening) -> Answer {
        use Overlay::{Palette, Settings, Welcome, WhatsNew};
        match opening {
            Opening::Palette => Answer::Open(&[Settings, Welcome, WhatsNew]),
            Opening::Settings => Answer::Open(&[Palette, Welcome, WhatsNew]),
            Opening::CloseQuestion if self.confirm => Answer::Drop,
            Opening::CloseQuestion => Answer::Open(&[Settings, Welcome, WhatsNew, Palette]),
            Opening::Question if self.front().is_some() => Answer::Drop,
            Opening::Welcome if self.welcome => Answer::Drop,
            Opening::WhatsNew if self.whats_new => Answer::Drop,
            Opening::WhatsNew if self.welcome => Answer::Wait,
            Opening::Question | Opening::Welcome | Opening::WhatsNew => Answer::Open(&[]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Up = Up {
        confirm: false,
        palette: false,
        whats_new: false,
        welcome: false,
        settings: false,
    };

    #[test]
    fn a_question_is_on_top_and_settings_at_the_bottom() {
        let mut up = Up {
            confirm: true,
            palette: true,
            whats_new: true,
            welcome: true,
            settings: true,
        };
        assert_eq!(up.front(), Some(Overlay::Confirm));
        up.confirm = false;
        assert_eq!(up.front(), Some(Overlay::Palette));
        up.palette = false;
        assert_eq!(up.front(), Some(Overlay::WhatsNew));
        up.whats_new = false;
        assert_eq!(up.front(), Some(Overlay::Welcome));
        up.welcome = false;
        assert_eq!(up.front(), Some(Overlay::Settings));
        assert_eq!(NONE.front(), None);
    }

    #[test]
    fn the_palette_and_settings_never_show_together() {
        let closes = |opening| match NONE.open(opening) {
            Answer::Open(closes) => closes,
            other => panic!("{opening:?}: {other:?}"),
        };
        assert!(closes(Opening::Palette).contains(&Overlay::Settings));
        assert!(closes(Opening::Settings).contains(&Overlay::Palette));
    }

    #[test]
    fn only_another_question_stops_the_close_question() {
        let under = Up {
            confirm: false,
            palette: true,
            whats_new: true,
            welcome: true,
            settings: true,
        };
        assert_eq!(
            under.open(Opening::CloseQuestion),
            Answer::Open(&[
                Overlay::Settings,
                Overlay::Welcome,
                Overlay::WhatsNew,
                Overlay::Palette,
            ])
        );
        let asked = Up {
            confirm: true,
            ..NONE
        };
        assert_eq!(asked.open(Opening::CloseQuestion), Answer::Drop);
    }

    #[test]
    fn any_dialog_stops_another_question() {
        assert_eq!(NONE.open(Opening::Question), Answer::Open(&[]));
        let settings = Up {
            settings: true,
            ..NONE
        };
        assert_eq!(settings.open(Opening::Question), Answer::Drop);
    }

    #[test]
    fn whats_new_waits_for_the_welcome() {
        let welcome = Up {
            welcome: true,
            ..NONE
        };
        assert_eq!(welcome.open(Opening::WhatsNew), Answer::Wait);
        assert_eq!(welcome.open(Opening::Welcome), Answer::Drop);
        let both = Up {
            whats_new: true,
            ..welcome
        };
        assert_eq!(both.open(Opening::WhatsNew), Answer::Drop);
        let settings = Up {
            settings: true,
            ..NONE
        };
        assert_eq!(
            settings.open(Opening::WhatsNew),
            Answer::Open(&[]),
            "inside Settings"
        );
    }

    #[test]
    fn the_launch_welcome_is_alone() {
        let welcome = Up {
            welcome: true,
            ..NONE
        };
        assert!(welcome.lone_welcome());
        assert!(!NONE.lone_welcome());
        assert!(!Up {
            settings: true,
            ..welcome
        }
        .lone_welcome());
    }
}
