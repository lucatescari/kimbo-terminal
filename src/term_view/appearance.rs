//! The colours a terminal is drawn in: the look's, and a dimmed pane's.

use gpui::{Context, Rgba};

use super::row_cache::rgb_to_rgba;
use super::TerminalView;
use crate::engine::{EngineColors, EngineResolvedColors};
use crate::look::metrics::UNFOCUSED_PANE_OPACITY;
use crate::look::{Look, TokenKey};

/// The `on-match-current` token as an engine colour (the current match's
/// text is shaped through the row cache with it as the foreground).
pub(super) fn on_match_current(look: &Look) -> crate::engine::Rgb {
    let c = look.tokens().on_find_match_current;
    crate::engine::Rgb::new(c.r, c.g, c.b)
}

impl TerminalView {
    /// Draws the view as an unfocused pane (`dimmed`) or at full colour.
    /// While dimmed, glyphs, non-default cell backgrounds, the cursor and
    /// marked text have their alpha multiplied by
    /// [`UNFOCUSED_PANE_OPACITY`]; the default ground stays `bg` at the
    /// window opacity, so every pane shares one ground. Shaped rows carry
    /// their colours, so a change drops them once.
    pub fn set_dimmed(&mut self, dimmed: bool, cx: &mut Context<Self>) {
        if self.dimmed == dimmed {
            return;
        }
        self.dimmed = dimmed;
        self.cache.clear();
        cx.notify();
    }

    /// Drawn as an unfocused pane (see [`TerminalView::set_dimmed`]).
    pub fn is_dimmed(&self) -> bool {
        self.dimmed
    }

    /// The factor every colour but the default ground is drawn at.
    pub(crate) fn paint_alpha(&self) -> f32 {
        if self.dimmed {
            UNFOCUSED_PANE_OPACITY
        } else {
            1.0
        }
    }

    /// The default background the view paints, with the window opacity.
    pub fn background(&self) -> Rgba {
        let mut background = rgb_to_rgba(self.colors.background);
        background.a = self.opacity;
        background
    }

    /// The colours cells were last resolved with.
    pub fn colors(&self) -> &EngineResolvedColors {
        &self.colors
    }

    /// Recolours the grid from `look`'s tokens and takes its opacity for
    /// the default background. Colours a program set stay (see
    /// `TerminalEngine::set_theme_colors`); the engine raises no
    /// `ColorsChanged` for a theme change on every engine, so the colours
    /// are read back here.
    pub fn set_look(&mut self, look: &Look, cx: &mut Context<Self>) {
        let theme_colors = EngineColors::from_tokens(look.tokens(), look.base());
        if theme_colors != self.theme_colors {
            let colors = {
                let mut engine = self.pane.engine();
                engine.set_theme_colors(&theme_colors);
                engine.colors()
            };
            self.theme_colors = theme_colors;
            self.colors = colors;
            self.cache.clear();
        }
        self.opacity = look.opacity.clamp(0.0, 1.0);
        self.outline = look.color(TokenKey::Fg3);
        self.selection_color = look.color(TokenKey::Selection);
        self.match_color = look.color(TokenKey::Match);
        self.match_current_color = look.color(TokenKey::MatchCurrent);
        self.on_match_current = on_match_current(look);
        self.thumb_color = look.color(TokenKey::Fg);
        cx.notify();
    }
}
