// Ported from Ghostty (MIT), src/terminal/stream_terminal.zig,
// device_attributes.zig, device_status.zig, size_report.zig and modes.zig at
// vt-1.0.2.

//! Replies to queries: device attributes, device status, mode reports,
//! size reports, the colour scheme and visibility reports, XTVERSION, the
//! ENQ answerback, and synchronized output.
//!
//! Every reply is written to [`crate::Terminal::take_pty_output`] and is
//! byte for byte what Ghostty writes for the same state (the differential
//! suite compares them against libghostty-vt). Ghostty asks its embedder for
//! some of the facts a reply needs through effect callbacks; kimbo-vt takes
//! them from the embedder through [`crate::Config`] and setters, with
//! Ghostty's defaults:
//!
//! | Ghostty effect        | kimbo-vt                                          |
//! |-----------------------|---------------------------------------------------|
//! | `device_attributes`   | `Config::device_attributes` (VT220, ANSI colour)  |
//! | `xtversion`           | `Config::xtversion` (`kimbo-vt <version>`, a recorded difference from `libghostty`) |
//! | `enquiry`             | `Config::answerback` (empty, so no reply)         |
//! | `size`                | `Terminal::set_cell_pixel_size` and the grid (0 pixels until set) |
//! | `color_scheme`        | `Terminal::set_color_scheme` (no reply until set) |
//! | `title_report`        | `Config::title_report` (off)                      |
//! | `render_hold`         | [`crate::Event::RenderHold`]                      |
//!
//! Synchronized output (mode 2026) is a hold the renderer keeps: the engine
//! keeps processing bytes, [`crate::Terminal::synchronized`] says whether a
//! hold is in progress, and `Event::RenderHold` marks its start and end.
//! Ghostty's one second safety timeout lives in its termio thread
//! (`Thread.zig` `sync_reset_ms`, `Termio.resetSynchronizedOutput`), not in
//! the terminal, so here the renderer owns it: it starts a timer of
//! [`SYNC_OUTPUT_TIMEOUT`] on `RenderHold(true)` and calls
//! [`crate::Terminal::end_synchronized_output`] when it fires.

use std::time::Duration;

use super::{Core, Mode, Modes};
use crate::event::Event;

/// How long a synchronized output hold may last before the renderer must end
/// it, whether or not the program did (Ghostty's `sync_reset_ms`).
pub const SYNC_OUTPUT_TIMEOUT: Duration = Duration::from_millis(1000);

/// The colour scheme the app reports (DSR 996, mode 2031).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    Light,
    Dark,
}

/// The status display DECSASD selects. Ghostty draws nothing on the status
/// line, so while it is selected printing is dropped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusDisplay {
    #[default]
    Main,
    StatusLine,
}

/// What the terminal says about itself to DA1, DA2 and DA3 (Ghostty's
/// `device_attributes.Attributes`). The defaults are Ghostty's: a VT220
/// with ANSI colour, firmware 0, unit id 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceAttributes {
    /// DA1: the conformance level (`62` is VT220, `64` VT420).
    pub conformance_level: u16,
    /// DA1: the feature codes after it (`22` is ANSI colour, `52` clipboard).
    pub features: Vec<u16>,
    /// DA2: the device type (`1` is VT220, `41` VT420).
    pub device_type: u16,
    /// DA2: the firmware version.
    pub firmware_version: u16,
    /// DA2: the ROM cartridge registration number.
    pub rom_cartridge: u16,
    /// DA3: the unit id, printed as eight hex digits.
    pub unit_id: u32,
}

impl Default for DeviceAttributes {
    fn default() -> Self {
        DeviceAttributes {
            conformance_level: 62,
            features: vec![22],
            device_type: 1,
            firmware_version: 0,
            rom_cartridge: 0,
            unit_id: 0,
        }
    }
}

/// The facts replies need that are not part of the grid.
pub(crate) struct Reports {
    pub answerback: Vec<u8>,
    pub xtversion: Option<String>,
    pub device_attributes: DeviceAttributes,
    pub title_report: bool,
    /// The size of a cell in pixels, as the embedder set it (0 until then).
    pub cell_px: (u32, u32),
    /// The size of the grid in pixels (Ghostty's `width_px` and
    /// `height_px`).
    pub width_px: u32,
    pub height_px: u32,
    pub color_scheme: Option<ColorScheme>,
    /// Ghostty's `flags.visible`: a terminal is visible until told otherwise.
    pub visible: bool,
    pub status_display: StatusDisplay,
}

impl Reports {
    pub(crate) fn new(config: &super::Config) -> Self {
        Reports {
            answerback: config.answerback.clone(),
            xtversion: config.xtversion.clone(),
            device_attributes: config.device_attributes.clone(),
            title_report: config.title_report,
            cell_px: (0, 0),
            width_px: 0,
            height_px: 0,
            color_scheme: None,
            visible: true,
            status_display: StatusDisplay::Main,
        }
    }
}

/// The state a DECRQM reply names (Ghostty's `modes.Report.State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportState {
    NotRecognized = 0,
    Set = 1,
    Reset = 2,
    /// Mirrors Ghostty's `Report.State`; no mode reports it.
    #[expect(
        dead_code,
        reason = "mirrors Ghostty's Report.State; no mode reports it"
    )]
    PermanentlySet = 3,
    PermanentlyReset = 4,
}

/// A DECRPM mode report (Ghostty's `modes.Report`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModeReport {
    pub value: u16,
    pub ansi: bool,
    pub state: ReportState,
}

impl ModeReport {
    /// The DECRPM sequence: `CSI [?] Pd ; Ps $ y`.
    pub(crate) fn encode(&self) -> String {
        format!(
            "\x1b[{}{};{}$y",
            if self.ansi { "" } else { "?" },
            self.value,
            self.state as u8
        )
    }
}

impl Modes {
    /// The report for mode `value` (Ghostty's `ModeState.getReport`).
    ///
    /// Ghostty's behaviour is fixed equivalent to DECECM (DEC mode 117)
    /// reset, so that reports permanently reset; the ANSI modes GATM, SRTM,
    /// VEM, HEM, PUM, FEAM, FETM, MATM, TTM, SATM, TSM and EBM are
    /// unimplemented and report permanently reset like xterm does. Mode
    /// 5522 (kitty paste events) is unrecognised: kimbo-vt does not
    /// implement the protocol, as Ghostty without a clipboard read effect.
    pub(crate) fn get_report(&self, value: u16, ansi: bool) -> ModeReport {
        let fixed_reset = if ansi {
            matches!(value, 1 | 5 | 7 | 10 | 11 | 13..=19)
        } else {
            value == 117
        };
        let state = if fixed_reset {
            ReportState::PermanentlyReset
        } else {
            match super::mode_from_int(value, ansi) {
                None | Some(Mode::KittyPasteEvents) => ReportState::NotRecognized,
                Some(mode) if self.get(mode) => ReportState::Set,
                Some(_) => ReportState::Reset,
            }
        };
        ModeReport { value, ansi, state }
    }
}

/// The size report styles (Ghostty's `size_report.Style`, and `CSI 21 t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SizeReport {
    Mode2048,
    Csi14T,
    Csi16T,
    Csi18T,
    Csi19T,
    Csi21T,
}

/// What `CSI Ps ; ... t` (XTWINOPS) asks for, as Ghostty's stream parses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Xtwinops {
    /// A size or title report to send.
    Report(SizeReport),
    /// `CSI 8 ; rows ; cols t`: resize the window. Ghostty acts only if its
    /// embedder installs a `resize_window` effect; the embedder here owns
    /// the window, so the engine ignores it.
    ResizeWindow { rows: u16, columns: u16 },
    /// `CSI 22 ; 0|2 [; index] t`: push the title. Ghostty's terminal handler
    /// ignores it.
    TitlePush(u16),
    /// `CSI 23 ; 0|2 [; index] t`: pop the title. Ignored likewise.
    TitlePop(u16),
}

/// Parse the parameters of `CSI ... t` without intermediates.
pub(crate) fn parse_xtwinops(p: &[u16]) -> Option<Xtwinops> {
    let first = *p.first()?;
    match first {
        8 if p.len() <= 3 => Some(Xtwinops::ResizeWindow {
            rows: p.get(1).copied().unwrap_or(0),
            columns: p.get(2).copied().unwrap_or(0),
        }),
        14 | 16 | 18 | 19 | 21 if p.len() == 1 => Some(Xtwinops::Report(match first {
            14 => SizeReport::Csi14T,
            16 => SizeReport::Csi16T,
            18 => SizeReport::Csi18T,
            19 => SizeReport::Csi19T,
            _ => SizeReport::Csi21T,
        })),
        // Only the window title (0 and 2), not the icon (1).
        22 | 23 if (p.len() == 2 || p.len() == 3) && (p[1] == 0 || p[1] == 2) => {
            let index = p.get(2).copied().unwrap_or(0);
            Some(if first == 22 {
                Xtwinops::TitlePush(index)
            } else {
                Xtwinops::TitlePop(index)
            })
        }
        _ => None,
    }
}

/// The device status requests (Ghostty's `device_status.reqFromInt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceStatus {
    OperatingStatus,
    CursorPosition,
    CursorPositionExtended,
    ColorScheme,
    Visibility,
}

pub(crate) fn device_status_from_int(value: u16, question: bool) -> Option<DeviceStatus> {
    Some(match (value, question) {
        (5, false) => DeviceStatus::OperatingStatus,
        (6, false) => DeviceStatus::CursorPosition,
        (6, true) => DeviceStatus::CursorPositionExtended,
        (996, true) => DeviceStatus::ColorScheme,
        (998, true) => DeviceStatus::Visibility,
        _ => return None,
    })
}

/// Which device attributes a `CSI c` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttributesRequest {
    Primary,
    Secondary,
    Tertiary,
}

/// The longest XTVERSION name Ghostty sends: its reply buffer is 288 bytes,
/// `ESC P > |` and `ESC \` take six and the sentinel one.
const MAX_XTVERSION: usize = 281;

/// ENQ answerbacks of this length or more are not sent.
const MAX_ANSWERBACK: usize = 256;

impl Core {
    fn reply(&mut self, bytes: &[u8]) {
        self.pty_out.extend_from_slice(bytes);
    }

    /// DA1, DA2, DA3 and DECID.
    pub(crate) fn report_device_attributes(&mut self, request: AttributesRequest) {
        let da = &self.reports.device_attributes;
        let out = match request {
            AttributesRequest::Primary => {
                let mut s = format!("\x1b[?{}", da.conformance_level);
                for f in &da.features {
                    s.push_str(&format!(";{f}"));
                }
                s.push('c');
                s
            }
            AttributesRequest::Secondary => format!(
                "\x1b[>{};{};{}c",
                da.device_type, da.firmware_version, da.rom_cartridge
            ),
            AttributesRequest::Tertiary => format!("\x1bP!|{:08X}\x1b\\", da.unit_id),
        };
        self.reply(out.as_bytes());
    }

    /// ENQ.
    pub(crate) fn enquiry(&mut self) {
        let a = &self.reports.answerback;
        if a.is_empty() || a.len() >= MAX_ANSWERBACK {
            return;
        }
        let a = a.clone();
        self.reply(&a);
    }

    /// XTVERSION.
    pub(crate) fn report_xtversion(&mut self) {
        let default = format!("kimbo-vt {}", crate::VERSION);
        let name = match &self.reports.xtversion {
            Some(v) if !v.is_empty() => v.clone(),
            _ => default,
        };
        if name.len() > MAX_XTVERSION {
            return;
        }
        self.reply(format!("\x1bP>|{name}\x1b\\").as_bytes());
    }

    /// The cursor for a CPR or DECXCPR report, 0-based: relative to the
    /// scrolling region in origin mode.
    fn cursor_report_pos(&self) -> (u16, u16) {
        let c = &self.screen.cursor;
        if self.modes.get(Mode::Origin) {
            (
                c.x.saturating_sub(self.region.left),
                c.y.saturating_sub(self.region.top),
            )
        } else {
            (c.x, c.y)
        }
    }

    /// DSR: `CSI 5 n`, `CSI 6 n`, `CSI ? 6 n`, `CSI ? 996 n` and
    /// `CSI ? 998 n`.
    pub(crate) fn device_status(&mut self, request: DeviceStatus) {
        match request {
            DeviceStatus::OperatingStatus => self.reply(b"\x1b[0n"),
            DeviceStatus::CursorPosition => {
                let (x, y) = self.cursor_report_pos();
                self.reply(format!("\x1b[{};{}R", u32::from(y) + 1, u32::from(x) + 1).as_bytes());
            }
            // DECXCPR adds a page number; Ghostty has no page memory, so it
            // is always 1.
            DeviceStatus::CursorPositionExtended => {
                let (x, y) = self.cursor_report_pos();
                self.reply(
                    format!("\x1b[?{};{};1R", u32::from(y) + 1, u32::from(x) + 1).as_bytes(),
                );
            }
            DeviceStatus::ColorScheme => {
                if let Some(scheme) = self.reports.color_scheme {
                    self.reply(color_scheme_report(scheme));
                }
            }
            DeviceStatus::Visibility => self.report_visibility(),
        }
    }

    pub(crate) fn report_visibility(&mut self) {
        let report: &[u8] = if self.reports.visible {
            b"\x1b[?999;1n"
        } else {
            b"\x1b[?999;2n"
        };
        self.reply(report);
    }

    /// DECRQM, for known and unknown numbers alike.
    pub(crate) fn request_mode(&mut self, value: u16, ansi: bool) {
        let report = self.modes.get_report(value, ansi);
        self.reply(report.encode().as_bytes());
    }

    /// The text of a size report in `style`, with the grid size and cell
    /// size given (Ghostty's `size_report.encode`).
    fn size_report_text(style: SizeReport, rows: u16, cols: u16, cell: (u32, u32)) -> String {
        let (cw, ch) = (u64::from(cell.0), u64::from(cell.1));
        let width_px = u64::from(cols) * cw;
        let height_px = u64::from(rows) * ch;
        match style {
            SizeReport::Mode2048 => format!("\x1b[48;{rows};{cols};{height_px};{width_px}t"),
            SizeReport::Csi14T => format!("\x1b[4;{height_px};{width_px}t"),
            SizeReport::Csi16T => format!("\x1b[6;{ch};{cw}t"),
            SizeReport::Csi18T => format!("\x1b[8;{rows};{cols}t"),
            SizeReport::Csi19T => format!("\x1b[9;{rows};{cols}t"),
            SizeReport::Csi21T => unreachable!("the title report is not a size"),
        }
    }

    /// `CSI 14 t`, `16 t`, `18 t`, `19 t`, `21 t`.
    pub(crate) fn report_size(&mut self, style: SizeReport) {
        if style == SizeReport::Csi21T {
            if !self.reports.title_report {
                return;
            }
            let out = format!("\x1b]l{}\x1b\\", self.title);
            self.reply(out.as_bytes());
            return;
        }
        let text = Self::size_report_text(style, self.rows(), self.cols(), self.reports.cell_px);
        self.reply(text.as_bytes());
    }

    /// The mode 2048 report for a grid of `cols` x `rows`.
    pub(crate) fn report_mode_2048(&mut self, cols: u16, rows: u16, cell: (u32, u32)) {
        let text = Self::size_report_text(SizeReport::Mode2048, rows, cols, cell);
        self.reply(text.as_bytes());
    }

    /// Set the pixel size of the grid from a cell size, saturating as
    /// Ghostty's `std.math.mul` fallback does.
    pub(crate) fn set_pixel_size(&mut self, cell: (u32, u32)) {
        self.reports.cell_px = cell;
        self.reports.width_px = u32::from(self.cols()).saturating_mul(cell.0);
        self.reports.height_px = u32::from(self.rows()).saturating_mul(cell.1);
    }

    /// The app's colour scheme changed. Under mode 2031 the program is told
    /// (Ghostty's `colorSchemeReportLocked`), but only when it is a change.
    pub(crate) fn set_color_scheme(&mut self, scheme: ColorScheme) {
        let changed = self.reports.color_scheme != Some(scheme);
        self.reports.color_scheme = Some(scheme);
        if changed && self.modes.get(Mode::ReportColorScheme) {
            self.reply(color_scheme_report(scheme));
        }
    }

    /// The app's visibility changed. Under mode 2033 the program is told.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        if self.reports.visible == visible {
            return;
        }
        self.reports.visible = visible;
        if self.modes.get(Mode::ReportVisibility) {
            self.report_visibility();
        }
    }

    /// Mode 2026 changed. Only a real change is a transition: setting it
    /// during a hold or resetting it with none does nothing, so the events
    /// always come in pairs (Ghostty's `setMode` for synchronized output).
    pub(crate) fn set_synchronized_output(&mut self, enabled: bool) {
        if self.modes.get(Mode::SynchronizedOutput) == enabled {
            return;
        }
        self.modes.set(Mode::SynchronizedOutput, enabled);
        self.events.push(Event::RenderHold(enabled));
    }

    /// End a synchronized output hold if one is in progress, reporting its
    /// end. A resize does this.
    pub(crate) fn end_synchronized_with_event(&mut self) {
        if self.modes.get(Mode::SynchronizedOutput) {
            self.modes.set(Mode::SynchronizedOutput, false);
            self.events.push(Event::RenderHold(false));
        }
    }

    /// DECSASD.
    pub(crate) fn set_status_display(&mut self, display: StatusDisplay) {
        self.reports.status_display = display;
        self.update_print_path();
    }
}

fn color_scheme_report(scheme: ColorScheme) -> &'static [u8] {
    match scheme {
        ColorScheme::Dark => b"\x1b[?997;1n",
        ColorScheme::Light => b"\x1b[?997;2n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(modes: &Modes, value: u16, ansi: bool) -> ModeReport {
        modes.get_report(value, ansi)
    }

    // Ghostty: modes.zig "getReport known DEC mode".
    #[test]
    fn get_report_known_dec_mode() {
        let mut state = Modes::default();
        let r = report(&state, 1, false);
        assert_eq!(r.state, ReportState::Reset);
        assert!(!r.ansi);
        assert_eq!(r.value, 1);

        state.set(Mode::CursorKeys, true);
        assert_eq!(report(&state, 1, false).state, ReportState::Set);
    }

    // Ghostty: modes.zig "getReport known ANSI mode".
    #[test]
    fn get_report_known_ansi_mode() {
        let mut state = Modes::default();
        state.set(Mode::Insert, true);
        let r = report(&state, 4, true);
        assert_eq!(r.state, ReportState::Set);
        assert!(r.ansi);
    }

    // Ghostty: modes.zig "getReport DECECM permanently reset".
    #[test]
    fn get_report_dececm_permanently_reset() {
        let r = report(&Modes::default(), 117, false);
        assert_eq!(r.state, ReportState::PermanentlyReset);
        assert!(!r.ansi);
    }

    // Ghostty: modes.zig "getReport unsupported ANSI modes permanently
    // reset".
    #[test]
    fn get_report_unsupported_ansi_modes_permanently_reset() {
        let state = Modes::default();
        // GATM, SRTM, VEM, HEM, PUM, FEAM, FETM, MATM, TTM, SATM, TSM, EBM.
        for value in [1u16, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
            // None of these may gain a settable mode table entry without
            // leaving this list first.
            assert!(super::super::mode_from_int(value, true).is_none());
            let r = report(&state, value, true);
            assert_eq!(r.state, ReportState::PermanentlyReset);
            assert!(r.ansi);
            assert_eq!(r.value, value);
        }
        // An unlisted ANSI mode is still unknown, not permanently reset.
        assert_eq!(report(&state, 9, true).state, ReportState::NotRecognized);
    }

    // Ghostty: modes.zig "getReport unknown mode".
    #[test]
    fn get_report_unknown_mode() {
        assert_eq!(
            report(&Modes::default(), 9999, false).state,
            ReportState::NotRecognized
        );
    }

    // Ghostty: modes.zig "Report.encode DEC mode set".
    #[test]
    fn report_encode_dec_mode_set() {
        let r = ModeReport {
            value: 1,
            ansi: false,
            state: ReportState::Set,
        };
        assert_eq!(r.encode(), "\x1b[?1;1$y");
    }

    // Ghostty: modes.zig "Report.encode DEC mode reset".
    #[test]
    fn report_encode_dec_mode_reset() {
        let r = ModeReport {
            value: 1,
            ansi: false,
            state: ReportState::Reset,
        };
        assert_eq!(r.encode(), "\x1b[?1;2$y");
    }

    // Ghostty: modes.zig "Report.encode ANSI mode".
    #[test]
    fn report_encode_ansi_mode() {
        let r = ModeReport {
            value: 4,
            ansi: true,
            state: ReportState::Set,
        };
        assert_eq!(r.encode(), "\x1b[4;1$y");
    }

    // Ghostty: modes.zig "Report.encode not recognized".
    #[test]
    fn report_encode_not_recognized() {
        let r = ModeReport {
            value: 9999,
            ansi: false,
            state: ReportState::NotRecognized,
        };
        assert_eq!(r.encode(), "\x1b[?9999;0$y");
    }

    // Ghostty: modes.zig "getReport large unknown modes". These numbers
    // would alias ANSI insert mode and fixed-status DEC mode 117 if the mode
    // were packed into 15 bits.
    #[test]
    fn get_report_large_unknown_modes() {
        let state = Modes::default();
        for (value, ansi) in [(32772u16, true), (32885, false)] {
            let r = report(&state, value, ansi);
            assert_eq!(r.state, ReportState::NotRecognized);
            assert_eq!((r.value, r.ansi), (value, ansi));
        }
    }

    // Ghostty: modes.zig "Report.encode maximum size": the longest report is
    // 12 bytes.
    #[test]
    fn report_encode_maximum_size() {
        let r = ModeReport {
            value: 65535,
            ansi: false,
            state: ReportState::PermanentlyReset,
        };
        assert_eq!(r.encode(), "\x1b[?65535;4$y");
        assert_eq!(r.encode().len(), 12);
    }

    fn index_of(p: &[u16]) -> Option<(char, u16)> {
        match parse_xtwinops(p)? {
            Xtwinops::TitlePush(i) => Some(('+', i)),
            Xtwinops::TitlePop(i) => Some(('-', i)),
            _ => None,
        }
    }

    // Ghostty: stream.zig "stream: CSI t push title".
    #[test]
    fn csi_t_push_title() {
        assert_eq!(index_of(&[22, 0]), Some(('+', 0)));
    }

    // Ghostty: stream.zig "stream: CSI t push title with explicit window".
    #[test]
    fn csi_t_push_title_with_explicit_window() {
        assert_eq!(index_of(&[22, 2]), Some(('+', 0)));
    }

    // Ghostty: stream.zig "stream: CSI t push title with explicit icon".
    #[test]
    fn csi_t_push_title_with_explicit_icon() {
        assert_eq!(index_of(&[22, 1]), None);
    }

    // Ghostty: stream.zig "stream: CSI t push title with index".
    #[test]
    fn csi_t_push_title_with_index() {
        assert_eq!(index_of(&[22, 0, 5]), Some(('+', 5)));
    }

    // Ghostty: stream.zig "stream: CSI t pop title".
    #[test]
    fn csi_t_pop_title() {
        assert_eq!(index_of(&[23, 0]), Some(('-', 0)));
    }

    // Ghostty: stream.zig "stream: CSI t pop title with explicit window".
    #[test]
    fn csi_t_pop_title_with_explicit_window() {
        assert_eq!(index_of(&[23, 2]), Some(('-', 0)));
    }

    // Ghostty: stream.zig "stream: CSI t pop title with explicit icon".
    #[test]
    fn csi_t_pop_title_with_explicit_icon() {
        assert_eq!(index_of(&[23, 1]), None);
    }

    // Ghostty: stream.zig "stream: CSI t pop title with index".
    #[test]
    fn csi_t_pop_title_with_index() {
        assert_eq!(index_of(&[23, 0, 5]), Some(('-', 5)));
    }

    // Ghostty: stream.zig "stream: CSI 8 t resize window" (its handler sees
    // the rows and columns, an omitted one as 0; extra parameters make the
    // sequence invalid).
    #[test]
    fn csi_8_t_resize_window() {
        let size = |p: &[u16]| match parse_xtwinops(p) {
            Some(Xtwinops::ResizeWindow { rows, columns }) => Some((rows, columns)),
            _ => None,
        };
        assert_eq!(size(&[8, 40, 120]), Some((40, 120)));
        assert_eq!(size(&[8, 0, 100]), Some((0, 100)));
        assert_eq!(size(&[8, 30]), Some((30, 0)));
        assert_eq!(size(&[8]), Some((0, 0)));
        assert_eq!(size(&[8, 30, 100, 1]), None);
    }

    #[test]
    fn csi_t_other_forms() {
        // Too many parameters, or none.
        assert_eq!(parse_xtwinops(&[22, 0, 5, 6]), None);
        assert_eq!(parse_xtwinops(&[22]), None);
        assert_eq!(parse_xtwinops(&[]), None);
        // Size reports take exactly one parameter.
        assert_eq!(
            parse_xtwinops(&[14]),
            Some(Xtwinops::Report(SizeReport::Csi14T))
        );
        assert_eq!(parse_xtwinops(&[14, 1]), None);
        assert_eq!(
            parse_xtwinops(&[21]),
            Some(Xtwinops::Report(SizeReport::Csi21T))
        );
        // Window resize takes up to two numbers.
        assert_eq!(
            parse_xtwinops(&[8, 30, 100]),
            Some(Xtwinops::ResizeWindow {
                rows: 30,
                columns: 100
            })
        );
        assert_eq!(parse_xtwinops(&[8, 30, 100, 1]), None);
    }

    // Ghostty: size_report.zig "encode max values for all fields", for the
    // text of each style.
    #[test]
    fn size_report_text_of_each_style() {
        let t = |s| Core::size_report_text(s, 24, 80, (9, 18));
        assert_eq!(t(SizeReport::Mode2048), "\x1b[48;24;80;432;720t");
        assert_eq!(t(SizeReport::Csi14T), "\x1b[4;432;720t");
        assert_eq!(t(SizeReport::Csi16T), "\x1b[6;18;9t");
        assert_eq!(t(SizeReport::Csi18T), "\x1b[8;24;80t");
        assert_eq!(t(SizeReport::Csi19T), "\x1b[9;24;80t");
    }

    // Ghostty: modes.zig getReport must agree with the mode table for every
    // mode kimbo-vt knows (a mode set is reported set).
    #[test]
    fn every_known_mode_reports_its_state() {
        for ansi in [false, true] {
            for v in 0..=u16::MAX {
                let Some(mode) = super::super::mode_from_int(v, ansi) else {
                    continue;
                };
                if mode == Mode::KittyPasteEvents {
                    continue;
                }
                let mut m = Modes::default();
                m.set(mode, true);
                assert_eq!(m.get_report(v, ansi).state, ReportState::Set, "{mode:?}");
                m.set(mode, false);
                assert_eq!(m.get_report(v, ansi).state, ReportState::Reset, "{mode:?}");
            }
        }
    }
}
