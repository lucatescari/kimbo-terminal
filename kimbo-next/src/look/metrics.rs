//! Every size of spec sections 9 and 10, in logical px, from the boards'
//! CSS. Only some are drawn in 1c; the others are here so phase 2 screens
//! use the same numbers.
//!
//! Vertical layout, measured on board-00 and board-05 at x = 900: the
//! title bar fills rows 0..44 and its 1 px `line` is row 44, so the tab row
//! starts at y 45, its line is row 89 and the pane starts at y 90. The
//! status bar's line is at `window_height - 29`, the bar the 28 rows below
//! it. Spec 11 says "y = 44, 88"; the boards say 44 and 89.

// ---- 10.1 Shape: corner radii ---------------------------------------------

pub const RADIUS_KBD: f32 = 6.0;
pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_ROW_TIGHT: f32 = 10.0;
pub const RADIUS_ROW: f32 = 12.0;
pub const RADIUS_POPOVER: f32 = 14.0;
pub const RADIUS_CARD: f32 = 16.0;
pub const RADIUS_DIALOG: f32 = 24.0;
/// `pill`: fully rounded (half the height of anything Kimbo draws).
pub const RADIUS_PILL: f32 = 9999.0;

// ---- 10.3 Lines and elevation ---------------------------------------------

/// `line` and `line-strong` hairlines: 1 logical px.
pub const LINE: f32 = 1.0;
/// Floating layers: a ring in `fg` at this alpha, plus the kit's two
/// layered shadows (`ui::tokens::FLOATING_SHADOWS`).
pub const SHADOW_RING_ALPHA: f32 = 0.04;

// ---- Window ----------------------------------------------------------------

pub const WINDOW_WIDTH: f32 = 900.0;
pub const WINDOW_HEIGHT: f32 = 600.0;
/// The size tests that compare with the boards open.
pub const BOARD_WIDTH: f32 = 1280.0;
pub const BOARD_HEIGHT: f32 = 800.0;

// ---- 9 Title bar -----------------------------------------------------------

pub const TITLE_BAR_HEIGHT: f32 = 44.0;
/// The title bar's bottom line.
pub const TITLE_BAR_LINE_Y: f32 = TITLE_BAR_HEIGHT;
pub const TITLE_BAR_PAD_LEFT: f32 = 16.0;
pub const TITLE_BAR_PAD_RIGHT: f32 = 12.0;
pub const LIGHT_SIZE: f32 = 12.0;
pub const LIGHT_GAP: f32 = 8.0;
/// The first light's left edge (so 16, 36, 56).
pub const LIGHT_FIRST_X: f32 = 16.0;
pub const LIGHT_CENTRE_Y: f32 = 22.0;
pub const TITLE_TEXT_GAP: f32 = 8.0;
pub const TITLE_BUTTON: f32 = 32.0;
pub const TITLE_BUTTON_GAP: f32 = 2.0;

// ---- 9 Tab row -------------------------------------------------------------

pub const TAB_ROW_TOP: f32 = TITLE_BAR_LINE_Y + LINE;
pub const TAB_ROW_HEIGHT: f32 = 44.0;
/// The tab row's bottom line.
pub const TAB_ROW_LINE_Y: f32 = TAB_ROW_TOP + TAB_ROW_HEIGHT;
pub const TAB_ROW_PAD_X: f32 = 8.0;
pub const TAB_GAP: f32 = 4.0;
pub const TAB_HEIGHT: f32 = 30.0;
pub const TAB_INDEX_GAP: f32 = 8.0;
pub const TAB_PAD_LEFT: f32 = 12.0;
pub const TAB_ACTIVE_PAD_RIGHT: f32 = 8.0;
pub const TAB_INACTIVE_PAD_RIGHT: f32 = 14.0;
pub const TAB_CLOSE: f32 = 18.0;
pub const TAB_CLOSE_ICON: f32 = 12.0;
pub const TAB_LABEL_MAX_WIDTH: f32 = 200.0;
/// Every tab is as wide as the others: they share the strip's room, no
/// wider than this (today's `.tab { max-width: 240px }` held the index,
/// a 24-character name and the close button; the boards' tabs are
/// narrower, so a full row stays compact)...
pub const TAB_MAX_WIDTH: f32 = 200.0;
/// ...and no narrower than this: the index, the first letters of the
/// name, the dot and the close button (today's tabs shrink to their
/// number and a short name before the bar scrolls); past it the strip
/// scrolls.
pub const TAB_MIN_WIDTH: f32 = 100.0;
pub const ACTIVITY_DOT: f32 = 6.0;
/// Reduced motion: the waiting dot's ring, outside the dot.
pub const ACTIVITY_DOT_RING: f32 = 2.0;
pub const ACTIVITY_DOT_RING_ALPHA: f32 = 0.40;
/// A tab whose Claude waits for the user is filled `yellow` at this alpha.
pub const TAB_WAITING_FILL_ALPHA: f32 = 0.14;
/// The busy and waiting dots breathe: one cycle in these, down to this
/// opacity and scale and back.
pub const BUSY_BREATH_MS: u64 = 1400;
pub const WAITING_BREATH_MS: u64 = 900;
pub const BREATH_MIN_OPACITY: f32 = 0.4;
pub const BREATH_MIN_SCALE: f32 = 0.78;
pub const NEW_TAB_BUTTON: f32 = 30.0;

// ---- 9 Pane ----------------------------------------------------------------

pub const PANE_TOP: f32 = TAB_ROW_LINE_Y + LINE;
pub const PANE_HEAD_HEIGHT: f32 = 30.0;
pub const PANE_HEAD_PAD_X: f32 = 14.0;
pub const PANE_HEAD_GAP: f32 = 8.0;
pub const PANE_DOT: f32 = 6.0;
pub const TERMINAL_PAD_TOP: f32 = 2.0;
pub const TERMINAL_PAD_X: f32 = 14.0;
/// The visible divider between two panes: one hairline.
pub const PANE_DIVIDER: f32 = LINE;
/// The invisible grab area centred on the divider (today's handle is 2 px
/// wide and the design draws 1 px, so the grab area is wider than both).
pub const PANE_DIVIDER_HIT: f32 = 7.0;
/// The least a pane may be dragged down to, along the split.
pub const MIN_PANE: f32 = 80.0;
/// Phase 2 splits: unfocused panes are drawn at this opacity.
pub const UNFOCUSED_PANE_OPACITY: f32 = 0.72;
/// With more than one pane, the focused one is outlined (today's
/// `.pane.active`): a `PANE_RING` line in the theme's accent
/// (`panel.activeBorder`) at `PANE_RING_ALPHA` at its edge, square, and inside it a second
/// line of the accent at `PANE_RING_TINT_ALPHA` (today's
/// `box-shadow: inset 0 0 0 1px var(--accent-tint)`, the accent at 14 %).
pub const PANE_RING: f32 = LINE;
/// The outer line is the accent at this alpha, a little quieter than the
/// accent itself so a bright one does not shout.
pub const PANE_RING_ALPHA: f32 = 0.6;
pub const PANE_RING_TINT_ALPHA: f32 = 0.14;
/// How long the outline takes to fade out of the pane that lost the
/// focus and into the one that took it.
pub const PANE_RING_FADE_MS: u64 = 150;

// ---- Claude HUD strip (plan 6, spike 1c section 10) -------------------------

/// The strip under a pane head while Claude runs there.
pub const HUD_HEIGHT: f32 = 24.0;
pub const HUD_PAD_X: f32 = 14.0;
pub const HUD_GAP: f32 = 6.0;
/// A copyable span's hover fill: radius and side padding.
pub const HUD_COPY_RADIUS: f32 = 4.0;
pub const HUD_COPY_PAD_X: f32 = 3.0;
/// A stale rate-limit run is drawn at this opacity.
pub const HUD_STALE_OPACITY: f32 = 0.55;
/// The upgrade pill: height, text size, side padding, extra left margin.
pub const HUD_PILL_HEIGHT: f32 = 16.0;
pub const HUD_PILL_TEXT: f32 = 10.0;
pub const HUD_PILL_PAD_X: f32 = 6.0;
pub const HUD_PILL_MARGIN: f32 = 6.0;

// ---- 9 Status bar ----------------------------------------------------------

pub const STATUS_BAR_HEIGHT: f32 = 28.0;
/// The status bar's top line is this far above the window's bottom edge.
pub const STATUS_LINE_FROM_BOTTOM: f32 = STATUS_BAR_HEIGHT + LINE;
pub const STATUS_PAD_X: f32 = 14.0;

// ---- 9 Mascot badge --------------------------------------------------------

/// Today's picture box (`.kimbo`, 56 x 56); the picture is contained in it.
pub const BADGE_WIDTH: f32 = 56.0;
pub const BADGE_HEIGHT: f32 = 56.0;
/// From the window's right (or left) edge (today's 16 px).
pub const BADGE_MARGIN_X: f32 = 16.0;
/// Today's gap between the picture and the bar next to it: 14 px above
/// the 22 px status bar (`bottom: 36px`) and 14 px under the 36 + 38 px
/// title and tab bars (`top: 88px`). Kimbo Next's bars are taller, so the
/// gap is kept rather than the window offsets.
pub const BADGE_GAP: f32 = 14.0;
/// From the window's bottom edge: the gap above the status bar's line.
pub const BADGE_MARGIN_BOTTOM: f32 = STATUS_LINE_FROM_BOTTOM + BADGE_GAP;
/// From the pane's top (under the tab row), for the top corners.
pub const BADGE_MARGIN_TOP: f32 = BADGE_GAP;

// ---- 10.4 Components -------------------------------------------------------

pub const ICON_SIZE: f32 = 16.0;
pub const ICON_STROKE: f32 = 1.5;
pub const ICON_BUTTON_TITLE_BAR: f32 = 32.0;
pub const ICON_BUTTON_TAB_ROW: f32 = 30.0;
pub const ICON_BUTTON_FIND_BAR: f32 = 28.0;

pub const KEY_CAP_MIN_WIDTH: f32 = 20.0;
pub const KEY_CAP_HEIGHT: f32 = 20.0;
pub const KEY_CAP_HEIGHT_IN_CHIP: f32 = 18.0;
pub const KEY_CAP_PAD_X: f32 = 5.0;

/// Primary button heights and their horizontal paddings, small to large.
pub const BUTTON_HEIGHTS: [f32; 3] = [30.0, 32.0, 36.0];
pub const BUTTON_PADS_X: [f32; 3] = [14.0, 16.0, 20.0];

pub const CHIP_HEIGHT: f32 = 30.0;
pub const CHIP_PAD_X: f32 = 14.0;

pub const SELECT_HEIGHT: f32 = 34.0;
pub const SELECT_PAD_LEFT: f32 = 14.0;
pub const SELECT_PAD_RIGHT: f32 = 10.0;

pub const LISTBOX_PAD: f32 = 4.0;
pub const LISTBOX_OPTION_HEIGHT: f32 = 32.0;

pub const SWITCH_WIDTH: f32 = 36.0;
pub const SWITCH_HEIGHT: f32 = 20.0;
pub const SWITCH_KNOB: f32 = 16.0;
pub const SWITCH_INSET: f32 = 2.0;

pub const SELECT_WIDTH: f32 = 210.0;
/// The gap between a select and its listbox, below it or above it.
pub const LISTBOX_OFFSET: f32 = 6.0;
/// The least room a listbox keeps from the window's top and bottom edges.
pub const LISTBOX_WINDOW_MARGIN: f32 = 16.0;
pub const SELECT_GAP: f32 = 8.0;
pub const SLIDER_WIDTH: f32 = 160.0;
pub const SLIDER_VALUE_WIDTH: f32 = 36.0;
pub const SLIDER_GAP: f32 = 12.0;
pub const NUMBER_FIELD_WIDTH: f32 = 96.0;
pub const COMING_SOON_HEIGHT: f32 = 20.0;
pub const COMING_SOON_PAD_X: f32 = 8.0;
pub const COMING_SOON_GAP: f32 = 8.0;
/// A disabled ("coming soon") control is drawn at this opacity.
pub const DISABLED_OPACITY: f32 = 0.55;
pub const CHIP_GAP: f32 = 6.0;
pub const SETTINGS_ROW_TEXT_GAP: f32 = 2.0;
pub const SECTION_LABEL_MARGIN_BOTTOM: f32 = 4.0;

pub const SLIDER_TRACK: f32 = 4.0;
pub const SLIDER_KNOB: f32 = 16.0;
pub const SLIDER_KNOB_RING: f32 = 1.5;

pub const SETTINGS_ROW_PAD_Y: f32 = 14.0;
pub const SETTINGS_ROW_GAP: f32 = 24.0;
/// A row description's widest line (today's `.hint { max-width: 480px }`).
pub const SETTINGS_ROW_DESC_MAX_WIDTH: f32 = 480.0;
/// Below this content width a row stacks its control under its text
/// (today's `.row.stacked`): beside a 210 px select the text would keep
/// barely 200 px.
pub const SETTINGS_ROW_STACK_BELOW: f32 = 440.0;
/// The gap between a stacked row's text and its control.
pub const SETTINGS_ROW_STACKED_GAP: f32 = 10.0;

pub const LIST_ROW_HEIGHT: f32 = 40.0;
pub const LIST_ROW_PAD_X: f32 = 12.0;
pub const LIST_ROW_GAP: f32 = 12.0;

pub const NAV_ITEM_HEIGHT: f32 = 36.0;
pub const NAV_ITEM_PAD_X: f32 = 10.0;
pub const NAV_ITEM_GAP: f32 = 10.0;

/// The accent ring of a selected card (a theme, a skin): thicker than the
/// card's 1 px resting line, in the same family as the focused pane's and
/// the active tab's 1 px lines.
pub const CARD_SELECTED_RING: f32 = 1.5;

pub const PALETTE_WIDTH: f32 = 640.0;
pub const PALETTE_TOP: f32 = 112.0;
/// The least room kept between the palette and the window's edges (left,
/// right and bottom) in a small window.
pub const PALETTE_MARGIN: f32 = 16.0;
/// Input row: padding 18 18 14 22, gap 12, an 18 px search icon and one
/// line of `text::input` (16/24).
pub const PALETTE_INPUT_PAD_TOP: f32 = 18.0;
pub const PALETTE_INPUT_PAD_RIGHT: f32 = 18.0;
pub const PALETTE_INPUT_PAD_BOTTOM: f32 = 14.0;
pub const PALETTE_INPUT_PAD_LEFT: f32 = 22.0;
pub const PALETTE_INPUT_GAP: f32 = 12.0;
pub const PALETTE_SEARCH_ICON: f32 = 18.0;
pub const PALETTE_INPUT_LINE_HEIGHT: f32 = 24.0;
/// The input row's height: 18 + 24 + 14 = 56.
pub const PALETTE_INPUT_HEIGHT: f32 =
    PALETTE_INPUT_PAD_TOP + PALETTE_INPUT_LINE_HEIGHT + PALETTE_INPUT_PAD_BOTTOM;
/// Chip row: padding 0 18 14, gap 6; chips are [`CHIP_HEIGHT`] pills with
/// [`CHIP_PAD_X`]. The Projects chip has padding 0 8 0 14 and gap 8 before
/// its [`KEY_CAP_HEIGHT_IN_CHIP`] caps.
pub const PALETTE_CHIP_GAP: f32 = 6.0;
pub const PALETTE_CHIP_ROW_PAD_X: f32 = 18.0;
pub const PALETTE_CHIP_ROW_PAD_BOTTOM: f32 = 14.0;
pub const PALETTE_CHIP_KEYS_PAD_RIGHT: f32 = 8.0;
pub const PALETTE_CHIP_KEYS_GAP: f32 = 8.0;
/// The chip row's height: 30 + 14 = 44.
pub const PALETTE_CHIP_ROW_HEIGHT: f32 = CHIP_HEIGHT + PALETTE_CHIP_ROW_PAD_BOTTOM;
/// List: the board's fixed height (it shrinks only in small windows) and
/// its padding. Rows are [`LIST_ROW_HEIGHT`] with [`LIST_ROW_PAD_X`],
/// [`LIST_ROW_GAP`], radius [`RADIUS_ROW`] and a [`ICON_SIZE`] icon.
pub const PALETTE_LIST_HEIGHT: f32 = 404.0;
pub const PALETTE_LIST_PAD: f32 = 8.0;
/// Group label padding: 8 12 6 for the first group, 12 12 6 after.
pub const PALETTE_GROUP_PAD_TOP_FIRST: f32 = 8.0;
pub const PALETTE_GROUP_PAD_TOP: f32 = 12.0;
pub const PALETTE_GROUP_PAD_X: f32 = 12.0;
pub const PALETTE_GROUP_PAD_BOTTOM: f32 = 6.0;
/// Between the key caps of one row's chord.
pub const PALETTE_ROW_KEY_GAP: f32 = 3.0;
/// Footer: height 40 under a 1 px `line`, padding 0 20, gap 16 between
/// items and 6 inside one.
pub const PALETTE_FOOTER_HEIGHT: f32 = 40.0;
pub const PALETTE_FOOTER_PAD_X: f32 = 20.0;
pub const PALETTE_FOOTER_GAP: f32 = 16.0;
pub const PALETTE_FOOTER_ITEM_GAP: f32 = 6.0;
pub const SETTINGS_WIDTH: f32 = 920.0;
pub const SETTINGS_HEIGHT: f32 = 640.0;
pub const SETTINGS_NAV_WIDTH: f32 = 220.0;
pub const WELCOME_WIDTH: f32 = 520.0;
pub const WELCOME_PAD: f32 = 28.0;
pub const WELCOME_GAP: f32 = 16.0;

pub const TOAST_WIDTH: f32 = 300.0;
pub const TOAST_HEIGHT: f32 = 52.0;
pub const TOAST_PAD_LEFT: f32 = 16.0;
pub const TOAST_PAD_RIGHT: f32 = 8.0;
pub const TOAST_GAP: f32 = 12.0;
pub const TOAST_ACTION_HEIGHT: f32 = 34.0;
pub const TOAST_ACTION_TEXT: f32 = 12.0;
pub const TOAST_MAX_WIDTH: f32 = 480.0;
pub const TOAST_ICON: f32 = 22.0;
pub const TOAST_STACK_GAP: f32 = 8.0;
/// From the window's bottom edge.
pub const TOAST_BOTTOM: f32 = 32.0;
/// Below the tab row's line.
pub const TOAST_TOP_GAP: f32 = 8.0;

pub const FIND_BAR_WIDTH: f32 = 372.0;
pub const FIND_BAR_HEIGHT: f32 = 38.0;
/// From the pane's bottom and right edges.
pub const FIND_BAR_BOTTOM: f32 = 16.0;
pub const FIND_BAR_RIGHT: f32 = 12.0;
pub const FIND_BAR_PAD_LEFT: f32 = 14.0;
pub const FIND_BAR_PAD_RIGHT: f32 = 5.0;
pub const FIND_BAR_GAP: f32 = 6.0;
pub const FIND_TOGGLE_HEIGHT: f32 = 24.0;
pub const FIND_SEPARATOR_HEIGHT: f32 = 16.0;
/// A find toggle's (`Aa`, `.*`) horizontal padding.
pub const FIND_TOGGLE_PAD_X: f32 = 7.0;
/// The find count's horizontal padding.
pub const FIND_COUNT_PAD_X: f32 = 4.0;
/// The find bar separator's horizontal margin.
pub const FIND_SEPARATOR_MARGIN: f32 = 2.0;
/// Corner radius of a find match's highlight in the terminal.
pub const MATCH_RADIUS: f32 = 3.0;
/// Thickness of a hovered link's underline.
pub const LINK_UNDERLINE: f32 = 1.0;
/// How far above the cell's bottom the link underline's top sits.
pub const LINK_UNDERLINE_FROM_BOTTOM: f32 = 2.0;
/// The image preview's longest image edge.
pub const PREVIEW_MAX_EDGE: f32 = 360.0;
/// Space between the hovered link and its image preview.
pub const PREVIEW_GAP: f32 = 12.0;
/// The least space kept between an image preview and the window's edge.
pub const PREVIEW_MARGIN: f32 = 8.0;
/// The image preview's padding, and the gap between image and caption.
pub const PREVIEW_PAD: f32 = 6.0;
/// The image preview caption's line height (`mono_meta` gives none).
pub const PREVIEW_CAPTION_LINE: f32 = 16.0;
/// The gap between the caption's file name and its hint (today's CSS).
pub const PREVIEW_CAPTION_GAP: f32 = 12.0;
/// The dashed `accent` outline of the pane under a file drag: its width,
/// and how far it is inset from the pane's edge.
pub const DROP_OUTLINE: f32 = 2.0;
/// The `accent` tint over the pane under a file drag.
pub const DROP_TINT_ALPHA: f32 = 0.08;
/// The file drop hint pill's horizontal and vertical padding.
pub const DROP_HINT_PAD_X: f32 = 14.0;
pub const DROP_HINT_PAD_Y: f32 = 8.0;

/// The y of the status bar's top line in a window `window_height` tall.
pub fn status_line_y(window_height: f32) -> f32 {
    window_height - STATUS_LINE_FROM_BOTTOM
}

/// Where the palette goes in a window `window_w` x `window_h`: its left
/// edge, its width and its list's height. The width leaves
/// [`PALETTE_MARGIN`] on both sides and the left edge centres it; the list
/// shrinks so the panel's bottom edge, its two 1 px edges included, stays
/// [`PALETTE_MARGIN`] above the window's bottom, never below 0 nor above
/// [`PALETTE_LIST_HEIGHT`].
pub fn palette_frame(window_w: f32, window_h: f32) -> (f32, f32, f32) {
    let width = PALETTE_WIDTH.min(window_w - 2.0 * PALETTE_MARGIN);
    let left = (window_w - width) / 2.0;
    let list = (window_h
        - PALETTE_TOP
        - PALETTE_INPUT_HEIGHT
        - PALETTE_CHIP_ROW_HEIGHT
        - LINE
        - PALETTE_FOOTER_HEIGHT
        - 2.0 * LINE
        - PALETTE_MARGIN)
        .clamp(0.0, PALETTE_LIST_HEIGHT);
    (left, width, list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_match_the_boards() {
        assert_eq!(TITLE_BAR_LINE_Y, 44.0);
        assert_eq!(TAB_ROW_TOP, 45.0);
        assert_eq!(TAB_ROW_LINE_Y, 89.0);
        assert_eq!(PANE_TOP, 90.0);
        assert_eq!(status_line_y(BOARD_HEIGHT), 771.0);
    }

    #[test]
    fn palette_frame_fits_window() {
        assert_eq!(palette_frame(1280.0, 800.0), (320.0, 640.0, 404.0));
        assert_eq!(palette_frame(600.0, 400.0), (16.0, 568.0, 129.0));
        // Too short for any list: zero, never negative.
        assert_eq!(palette_frame(600.0, 200.0).2, 0.0);
        assert_eq!(PALETTE_INPUT_HEIGHT, 56.0);
        assert_eq!(PALETTE_CHIP_ROW_HEIGHT, 44.0);
    }
}
