//! Claude's chrome on the real Metal renderer: the HUD strip's colours,
//! the faded stale limits, the waiting tab dot with and without motion,
//! and the bell's flash. Each test opens two windows and checks the one
//! it did not touch as well.
//!
//! The strips show fixture segments built by the real model
//! (`hud_segments`) and handed to the monitor through its test seam, so no
//! `ps` or Claude file is read. Every pane runs a real `/bin/sh` with a
//! temporary `HOME` that hides its cursor and then waits; the settings
//! store sits on a temporary `HOME` too. The mascot rests (no greeting,
//! reduced motion): nothing here samples its corner.
//!
//! `harness = false`, same runner as `tests/theme_pixels.rs`.

mod support;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{px, Bounds, HeadlessAppContext, Pixels, Size, WindowHandle};
use image::RgbaImage;
use kimbo_claude_statusline::{LimitWindow, RateLimits};
use kimbo_config::look::{Color, LookTheme};
use kimbo_next::claude::account::AccountInfo;
use kimbo_next::claude::activity::{Activity, PaneActivity};
use kimbo_next::claude::hud::{hud_segments, ClaudeStatus, HudPrefs};
use kimbo_next::claude::monitor::{ClaudeMonitor, PaneClaude};
use kimbo_next::data::DataPaths;
use kimbo_next::look::metrics::{BOARD_HEIGHT, BOARD_WIDTH};
use kimbo_next::look::widgets::probe;
use kimbo_next::panes::PaneId;
use kimbo_next::settings;
use kimbo_next::themes::builtin::builtin;
use kimbo_next::{KimboWindow, TerminalLaunch};

use support::{activate, assert_within, capture, composite, headless, open, pixel, scale_factor};

const CLEAR: [u8; 4] = [0, 0, 0, 255];
const BOARD: Size<Pixels> = Size {
    width: px(BOARD_WIDTH),
    height: px(BOARD_HEIGHT),
};
/// The brief's exact Kimbo Dark values.
const DARK_FG: [u8; 4] = [0xF4, 0xF4, 0xF4, 255];
const DARK_RED: [u8; 4] = [0xE3, 0x8C, 0x82, 255];
const DARK_YELLOW: [u8; 4] = [0xDC, 0xC7, 0x93, 255];

fn dark() -> LookTheme {
    builtin("kimbo-dark").expect("kimbo-dark is built in")
}

fn rgb(c: Color) -> [u8; 4] {
    [c.r, c.g, c.b, 255]
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A headless app in kimbo-dark with the settings store on a temporary
/// `HOME`, whose panes hide the cursor and wait, the mascot at rest.
fn app(tag: &str) -> HeadlessAppContext {
    app_with(tag, true)
}

/// As [`app`]; `reduce`: reduced motion (the mascot breathes without it).
fn app_with(tag: &str, reduce: bool) -> HeadlessAppContext {
    let mut cx = headless();
    probe::enable();
    probe::clear();
    let home = support::test_home(tag);
    std::fs::create_dir_all(&home).expect("temp HOME");
    cx.update(|cx| {
        settings::store::install(cx, Some(DataPaths::from_home(&home)));
    });
    cx.run_until_parked();
    let mut launch = TerminalLaunch::isolated_sh(home);
    launch.pane.command = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        "stty -echo; printf '\\033[?25l'; while IFS= read -r l; do printf \"$l\"; done".into(),
    ]);
    cx.update(|cx| {
        cx.set_global(launch);
        kimbo_next::mascot::view::take_app_start(cx);
        cx.set_reduce_motion(reduce);
        cx.set_global(kimbo_next::tab_drag::ReduceMotion(reduce));
    });
    cx
}

fn window(cx: &mut HeadlessAppContext) -> WindowHandle<KimboWindow> {
    let window = open(cx);
    activate(cx, window);
    support::resize(cx, window, BOARD);
    window
}

fn first_pane(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> PaneId {
    cx.update(|cx| window.read(cx).expect("open").tabs().panes(0).ids()[0])
}

fn status() -> ClaudeStatus {
    ClaudeStatus {
        session_id: "6523937f-34ba-4eec-b5f8-615d4958802f".into(),
        model: Some("claude-opus-5-5".into()),
        started_at_ms: now_ms() - 65 * 60_000,
        input_tokens: 45_000,
        output_tokens: 1_200_000,
        permission_mode: None,
        message_count: 3,
        tool_count: 2,
    }
}

/// a@x's limits: 5h at 47 %, the week at 96 %, captured `age_ms` ago.
fn claude(age_ms: u64) -> PaneClaude {
    let now = now_ms();
    let account = AccountInfo {
        logged_in: true,
        email: Some("a@x".into()),
        subscription_type: Some("max".into()),
    };
    let limits = RateLimits {
        five_hour: Some(LimitWindow {
            used_percentage: 47,
            resets_at: now / 1000 + 7200,
        }),
        seven_day: Some(LimitWindow {
            used_percentage: 96,
            resets_at: now / 1000 + 3 * 86_400,
        }),
        captured_at_ms: now - age_ms,
        version_too_old: false,
        account_email: Some("a@x".into()),
    };
    let prefs = HudPrefs {
        enabled: true,
        extended: false,
        show_plan: false,
    };
    let status = status();
    let segments = hud_segments(Some(&status), Some(&account), Some(&limits), prefs, now);
    PaneClaude { status, segments }
}

/// Shows `claude` as `pane`'s session, inside `window`'s update so the
/// windows' observers run.
fn show(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    pane: PaneId,
    claude: Option<PaneClaude>,
) {
    cx.update_window(window.into(), |_, _, cx| {
        ClaudeMonitor::show_for_test(cx, pane, claude)
    })
    .expect("window open");
    cx.run_until_parked();
}

fn bounds(window: WindowHandle<KimboWindow>, name: &str) -> Bounds<Pixels> {
    probe::bounds(window.window_id(), name).unwrap_or_else(|| panic!("{name} was not drawn"))
}

/// A fresh frame, drawn twice, with every probed box recorded anew.
fn frame(cx: &mut HeadlessAppContext, window: WindowHandle<KimboWindow>) -> RgbaImage {
    probe::clear();
    let _ = capture(cx, window);
    capture(cx, window)
}

/// The index of the segment whose text is `text`.
fn seg_index(claude: &PaneClaude, text: &str) -> usize {
    claude
        .segments
        .as_ref()
        .unwrap()
        .iter()
        .position(|s| s.text == text)
        .unwrap_or_else(|| panic!("no {text:?} segment"))
}

fn distance(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// The device pixels inside `bounds`.
fn pixels_in(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> Vec<[u8; 4]> {
    let x0 = (f32::from(bounds.origin.x) * scale).ceil() as u32;
    let y0 = (f32::from(bounds.origin.y) * scale).ceil() as u32;
    let x1 = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
    let y1 = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(image.get_pixel(x, y).0);
        }
    }
    out
}

/// The pixel of `bounds` closest to `target`, and its distance.
fn nearest(
    image: &RgbaImage,
    scale: f32,
    bounds: Bounds<Pixels>,
    target: [u8; 4],
) -> ([u8; 4], u8) {
    pixels_in(image, scale, bounds)
        .into_iter()
        .map(|p| (p, distance(p, target)))
        .min_by_key(|(_, d)| *d)
        .expect("a box with pixels")
}

/// The brightest pixel of `bounds` (its fullest glyph coverage).
fn brightest(image: &RgbaImage, scale: f32, bounds: Bounds<Pixels>) -> [u8; 4] {
    pixels_in(image, scale, bounds)
        .into_iter()
        .max_by_key(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
        .expect("a box with pixels")
}

/// Window `b` drew no strip, and where `a`'s strip shows is its blank
/// terminal ground.
fn assert_no_strip(
    cx: &mut HeadlessAppContext,
    b: WindowHandle<KimboWindow>,
    where_a: Bounds<Pixels>,
    who: &str,
) {
    let pane = first_pane(cx, b);
    let image = frame(cx, b);
    let scale = scale_factor(cx, b);
    assert!(
        probe::bounds(b.window_id(), &format!("hud-{}", pane.0)).is_none(),
        "{who}: window B drew a strip"
    );
    let bg = composite(dark().tokens.bg, CLEAR);
    for p in pixels_in(&image, scale, where_a) {
        assert_within(p, bg, 2, &format!("{who}: window B under A's strip"));
    }
}

fn hud_colours_in_pixels() {
    let t = dark().tokens;
    assert_eq!(rgb(t.fg), DARK_FG, "kimbo-dark's fg");
    assert_eq!(rgb(t.ansi[1]), DARK_RED, "kimbo-dark's red");

    let mut cx = app("colours");
    let a = window(&mut cx);
    let b = window(&mut cx);
    activate(&mut cx, a);
    let pane = first_pane(&mut cx, a);
    let fixture = claude(30_000);
    show(&mut cx, a, pane, Some(fixture.clone()));

    let image = frame(&mut cx, a);
    let scale = scale_factor(&mut cx, a);
    let strip = bounds(a, &format!("hud-{}", pane.0));
    assert_eq!(strip.size.height, px(24.0), "the strip's height");
    let email = bounds(
        a,
        &format!("hud-{}-seg-{}", pane.0, seg_index(&fixture, "a@x")),
    );
    let (p, d) = nearest(&image, scale, email, DARK_FG);
    assert!(d <= 2, "the email's ink nearest fg is {p:?} (±{d})");
    let week = bounds(
        a,
        &format!("hud-{}-seg-{}", pane.0, seg_index(&fixture, "96%")),
    );
    let (p, d) = nearest(&image, scale, week, DARK_RED);
    assert!(d <= 2, "the 96 % limit's ink nearest red is {p:?} (±{d})");
    // The bottom line, right of the last span.
    let bg = composite(t.bg, CLEAR);
    let line_y = f32::from(strip.origin.y + strip.size.height) - 0.25;
    let line_x = f32::from(strip.origin.x + strip.size.width) - 40.0;
    assert_within(
        pixel(&image, scale, gpui::point(px(line_x), px(line_y))),
        composite(t.line, bg),
        2,
        "the strip's bottom line is line over bg",
    );
    // Above the line: the pane ground.
    assert_within(
        pixel(&image, scale, gpui::point(px(line_x), px(line_y - 4.0))),
        bg,
        2,
        "the strip's ground is bg",
    );

    assert_no_strip(&mut cx, b, strip, "colours");
}

fn stale_limits_are_dimmed() {
    let t = dark().tokens;
    let mut cx = app("stale");
    let a = window(&mut cx);
    let b = window(&mut cx);
    activate(&mut cx, a);
    let pane = first_pane(&mut cx, a);
    let scale = scale_factor(&mut cx, a);

    let fresh = claude(30_000);
    show(&mut cx, a, pane, Some(fresh.clone()));
    let image = frame(&mut cx, a);
    let name = format!("hud-{}-seg-{}", pane.0, seg_index(&fresh, "47%"));
    let fresh_ink = brightest(&image, scale, bounds(a, &name));

    let stale = claude(10 * 60_000);
    assert!(
        stale
            .segments
            .as_ref()
            .unwrap()
            .iter()
            .any(|s| s.text.starts_with(" · stale")),
        "the fixture is stale"
    );
    show(&mut cx, a, pane, Some(stale.clone()));
    let image = frame(&mut cx, a);
    let stale_name = format!("hud-{}-seg-{}", pane.0, seg_index(&stale, "47%"));
    let stale_box = bounds(a, &stale_name);
    assert_eq!(stale_box, bounds(a, &name), "the limit did not move");
    let stale_ink = brightest(&image, scale, stale_box);

    let bg = composite(t.bg, CLEAR);
    let expected: Vec<u8> = (0..3)
        .map(|i| {
            let (g, f) = (f32::from(bg[i]), f32::from(fresh_ink[i]));
            (g + 0.55 * (f - g)).round() as u8
        })
        .collect();
    assert_within(
        stale_ink,
        [expected[0], expected[1], expected[2], 255],
        3,
        &format!("stale ink at 0.55 of the fresh {fresh_ink:?}"),
    );
    let strip = bounds(a, &format!("hud-{}", pane.0));
    assert_no_strip(&mut cx, b, strip, "stale");
}

/// Window `a` with a second tab in front, its first (hidden) tab's Claude
/// waiting for the user.
fn waiting_hidden_tab(cx: &mut HeadlessAppContext, a: WindowHandle<KimboWindow>) {
    cx.update_window(a.into(), |_, window, cx| {
        window.dispatch_action(Box::new(kimbo_next::NewTab), cx)
    })
    .expect("window open");
    cx.run_until_parked();
    let pane = first_pane(cx, a);
    cx.update_window(a.into(), |_, _, cx| {
        ClaudeMonitor::show_activity_for_test(
            cx,
            pane,
            PaneActivity {
                activity: Activity::Waiting,
                reason: Some("approve Bash".into()),
            },
        )
    })
    .expect("window open");
    cx.run_until_parked();
}

/// `colour` at `alpha` over an opaque `under`.
fn tint(colour: Color, alpha: f32, under: [u8; 4]) -> [u8; 4] {
    let mut c = colour;
    c.a = (alpha * 255.0).round() as u8;
    composite(c, under)
}

/// Window `b`, untouched, draws no tab dot.
fn assert_no_dot(cx: &mut HeadlessAppContext, b: WindowHandle<KimboWindow>, who: &str) {
    let _ = frame(cx, b);
    assert!(
        probe::bounds(b.window_id(), "tab-dot-0").is_none(),
        "{who}: window B drew a tab dot"
    );
}

fn waiting_dot_is_yellow_and_tinted() {
    let t = dark().tokens;
    assert_eq!(rgb(t.ansi[3]), DARK_YELLOW, "kimbo-dark's yellow");
    let mut cx = app_with("waiting", false);
    let a = window(&mut cx);
    let b = window(&mut cx);
    activate(&mut cx, a);
    waiting_hidden_tab(&mut cx, a);
    let scale = scale_factor(&mut cx, a);

    // The breath starts with the first frame; one whole cycle later the
    // dot is back at full size and opacity.
    let _ = frame(&mut cx, a);
    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(900));
    let image = frame(&mut cx, a);
    let dot = bounds(a, "tab-dot-0");
    assert!(
        probe::bounds(a.window_id(), "tab-dot-1").is_none(),
        "the tab in front has no dot"
    );
    let chrome = composite(t.chrome, CLEAR);
    let fill = tint(t.ansi[3], 0.14, chrome);
    assert_within(
        pixel(&image, scale, dot.center()),
        DARK_YELLOW,
        2,
        "the waiting dot's centre is yellow",
    );
    let right = f32::from(dot.origin.x + dot.size.width) + 5.0;
    assert_within(
        pixel(&image, scale, gpui::point(px(right), dot.center().y)),
        fill,
        2,
        "the waiting tab is filled yellow at 14 % over chrome",
    );
    // Halfway through a breath the dot is smaller and fainter.
    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(450));
    let half = frame(&mut cx, a);
    let edge = gpui::point(dot.center().x + px(2.5), dot.center().y);
    assert!(
        distance(pixel(&half, scale, edge), pixel(&image, scale, edge)) > 8,
        "the waiting dot breathes"
    );
    assert_no_dot(&mut cx, b, "waiting");
}

/// The breathing dot's shape in one frame: its area in device pixels with
/// the fade divided out, and the centre of that area, in device pixels.
fn dot_shape(
    image: &RgbaImage,
    scale: f32,
    dot: Bounds<Pixels>,
    ground: [u8; 4],
) -> (f32, f32, f32) {
    let x0 = (f32::from(dot.origin.x) * scale).floor() as u32 - 3;
    let y0 = (f32::from(dot.origin.y) * scale).floor() as u32 - 3;
    let side = (f32::from(dot.size.width) * scale).ceil() as u32 + 6;
    let mut weights = Vec::new();
    for y in y0..y0 + side {
        for x in x0..x0 + side {
            let w = f32::from(distance(image.get_pixel(x, y).0, ground));
            weights.push((x as f32 + 0.5, y as f32 + 0.5, w));
        }
    }
    let peak = weights.iter().map(|w| w.2).fold(0.0, f32::max);
    assert!(peak > 0.0, "no dot drawn");
    let sum: f32 = weights.iter().map(|w| w.2).sum();
    let cx = weights.iter().map(|w| w.0 * w.2).sum::<f32>() / sum;
    let cy = weights.iter().map(|w| w.1 * w.2).sum::<f32>() / sum;
    (sum / peak, cx, cy)
}

/// The waiting dot breathes about its centre and smoothly: over one breath
/// its shape stays centred in its slot and takes many sizes. Animating the
/// element's size snapped it to whole device pixels, so a 12 px dot took
/// four sizes and the odd ones sat half a pixel up and left.
fn waiting_dot_breathes_smoothly_about_its_centre() {
    let t = dark().tokens;
    let mut cx = app_with("smooth", false);
    let a = window(&mut cx);
    activate(&mut cx, a);
    waiting_hidden_tab(&mut cx, a);
    let scale = scale_factor(&mut cx, a);
    let _ = frame(&mut cx, a);
    let dot = bounds(a, "tab-dot-0");
    let ground = tint(t.ansi[3], 0.14, composite(t.chrome, CLEAR));
    let (mid_x, mid_y) = (
        f32::from(dot.center().x) * scale,
        f32::from(dot.center().y) * scale,
    );
    let mut areas = Vec::new();
    for _ in 0..20 {
        cx.background_executor()
            .advance_clock(std::time::Duration::from_millis(45));
        let image = frame(&mut cx, a);
        let (area, x, y) = dot_shape(&image, scale, dot, ground);
        assert!(
            (x - mid_x).abs() <= 0.2 && (y - mid_y).abs() <= 0.2,
            "the dot's centre ({x:.2}, {y:.2}) left its slot's ({mid_x:.2}, {mid_y:.2})"
        );
        areas.push((area * 10.0).round() as i32);
    }
    areas.sort_unstable();
    areas.dedup();
    // The breath is symmetric, so 20 samples of one cycle give at most 11
    // sizes; snapped to whole pixels it took 4.
    assert!(
        areas.len() >= 8,
        "the dot took only {} sizes in one breath: {areas:?}",
        areas.len()
    );
}

fn reduced_motion_waiting_has_a_ring() {
    let t = dark().tokens;
    let mut cx = app_with("ring", true);
    let a = window(&mut cx);
    let b = window(&mut cx);
    activate(&mut cx, a);
    waiting_hidden_tab(&mut cx, a);
    let scale = scale_factor(&mut cx, a);

    let first = frame(&mut cx, a);
    let dot = bounds(a, "tab-dot-0");
    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(450));
    let second = frame(&mut cx, a);
    let around = Bounds::new(
        dot.origin - gpui::point(px(4.0), px(4.0)),
        dot.size + gpui::size(px(8.0), px(8.0)),
    );
    assert_eq!(
        pixels_in(&first, scale, around),
        pixels_in(&second, scale, around),
        "the dot moved under reduced motion"
    );
    let chrome = composite(t.chrome, CLEAR);
    let ring = tint(t.ansi[3], 0.40, tint(t.ansi[3], 0.14, chrome));
    let at = gpui::point(dot.center().x + px(4.0), dot.center().y);
    assert_within(
        pixel(&second, scale, at),
        ring,
        3,
        "the ring at radius 4 is yellow at 40 %",
    );
    assert_within(
        pixel(&second, scale, dot.center()),
        DARK_YELLOW,
        2,
        "the dot itself is yellow",
    );
    assert_no_dot(&mut cx, b, "ring");
}

fn bell_flash_tints_only_its_pane() {
    let t = dark().tokens;
    let mut cx = app("flash");
    let a = window(&mut cx);
    let b = window(&mut cx);
    activate(&mut cx, a);
    let pane = first_pane(&mut cx, a);
    let view = cx.update(|cx| a.read(cx).expect("open").tabs().view(0).clone());
    assert!(
        cx.update(|cx| view.read(cx).pane().write(b"\\007\n")),
        "the pane took the bell"
    );
    let flashing = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| {
            a.read(cx)
                .expect("open")
                .tabs()
                .panes(0)
                .flash_until(pane)
                .is_some()
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !flashing(&mut cx) {
        assert!(
            std::time::Instant::now() < deadline,
            "the bell never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    let image = frame(&mut cx, a);
    let scale = scale_factor(&mut cx, a);
    let area = bounds(a, &format!("pane-flash-{}", pane.0));
    let head = kimbo_next::look::metrics::PANE_TOP + kimbo_next::look::metrics::PANE_HEAD_HEIGHT;
    assert_eq!(
        f32::from(area.origin.y),
        head,
        "the flash starts under the head"
    );
    let bg = composite(t.bg, CLEAR);
    let tinted = tint(t.fg, 0.08, bg);
    let at = area.center();
    assert_within(
        pixel(&image, scale, at),
        tinted,
        2,
        "the flashing terminal is fg at 8 % over bg",
    );
    // The head is not tinted.
    let in_head = gpui::point(at.x, px(head - 10.0));
    assert_within(
        pixel(&image, scale, in_head),
        bg,
        2,
        "the head is not flashed",
    );

    // Window B, untouched, shows its plain ground there.
    let other = frame(&mut cx, b);
    assert_within(pixel(&other, scale, at), bg, 2, "window B flashed");

    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(150));
    let after = frame(&mut cx, a);
    assert_within(pixel(&after, scale, at), bg, 2, "the flash outlived 140 ms");
}

/// Shows `toast` in `window` and lets its slide in finish.
fn toast_in(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<KimboWindow>,
    toast: kimbo_next::toast::Toast,
) -> kimbo_next::toast::ToastId {
    let id = cx
        .update(|cx| window.update(cx, |root, _, cx| root.show_toast(toast, cx)))
        .expect("window open");
    cx.background_executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    id
}

/// Toasts show one Lucide icon coloured by meaning, no filled ball behind
/// it and no stripe: `yellow` for permission, `green` for finished.
fn toast_icons_are_coloured_by_meaning() {
    use kimbo_next::toast::Toast;
    let t = dark().tokens;
    let mut cx = app("accent");
    let a = window(&mut cx);
    activate(&mut cx, a);
    let perm = toast_in(
        &mut cx,
        a,
        Toast::needs_permission("Claude needs permission in t").sticky(),
    );
    let image = frame(&mut cx, a);
    let scale = scale_factor(&mut cx, a);
    assert!(
        probe::bounds(a.window_id(), &format!("toast-accent-{}", perm.0)).is_none(),
        "no accent stripe"
    );
    let pill = bounds(a, &format!("toast-{}", perm.0));
    let icon = bounds(a, &format!("toast-icon-{}", perm.0));
    assert!(
        pill.contains(&icon.origin) && pill.contains(&icon.bottom_right()),
        "the icon is inside the pill"
    );
    // The pill's fill, taken at the icon box's corner (nothing is drawn
    // there: no ball).
    let fill = pixel(&image, scale, icon.origin + gpui::point(px(1.0), px(1.0)));
    // A 1.25 px stroke is anti-aliased: the closest pixel gets near the
    // colour, never exactly on it.
    let closest = |image: &RgbaImage, icon: Bounds<Pixels>, want: [u8; 4]| {
        pixels_in(image, scale, icon)
            .into_iter()
            .map(|p| distance(p, want))
            .min()
            .expect("the icon has pixels")
    };
    assert!(
        closest(&image, icon, rgb(t.ansi[3])) <= 60,
        "the permission icon is drawn in yellow"
    );
    assert!(
        distance(fill, rgb(t.ansi[3])) > 40,
        "no filled yellow ball behind the icon"
    );

    let stop = toast_in(&mut cx, a, Toast::finished("Claude finished in t").sticky());
    let image = frame(&mut cx, a);
    let icon = bounds(a, &format!("toast-icon-{}", stop.0));
    let best = closest(&image, icon, rgb(t.ansi[2]));
    assert!(best <= 60, "the finished icon is drawn in green");
}

/// A What's new image is drawn: its centre shows the image's red, and
/// just below it the card's surface. 400x200, fitted to the width.
fn whats_new_image_is_drawn() {
    let mut cx = app("whats-new");
    let a = window(&mut cx);
    activate(&mut cx, a);
    let red = {
        let img = image::RgbaImage::from_pixel(400, 200, image::Rgba([0, 0, 255, 255]));
        std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(img)]))
    };
    let loader: kimbo_next::whats_new::view::ImageLoader =
        std::sync::Arc::new(move |_: &str| Some(red.clone()));
    let entries = kimbo_next::whats_new::notes::parse("## 1.0.0\n![red](images/red.png)\n");
    a.update(&mut cx, |root, window, cx| {
        root.show_whats_new(entries, loader, window, cx)
    })
    .expect("window open");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let image = loop {
        cx.run_until_parked();
        let image = frame(&mut cx, a);
        if probe::bounds(a.window_id(), "whats-new-image-0-0").is_some() {
            break image;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the image never loaded"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let scale = scale_factor(&mut cx, a);
    let pic = bounds(a, "whats-new-image-0-0");
    assert!(
        (f32::from(pic.size.height) - f32::from(pic.size.width) / 2.0).abs() < 1.0,
        "drawn at its aspect: {:?}",
        pic.size
    );
    assert_within(
        pixel(&image, scale, pic.center()),
        [255, 0, 0, 255],
        2,
        "the image's centre is red",
    );
    let below = gpui::point(pic.center().x, pic.origin.y + pic.size.height + px(3.0));
    assert!(
        distance(pixel(&image, scale, below), [255, 0, 0, 255]) > 60,
        "below the image is not red"
    );
}

fn main() -> ExitCode {
    let selection = support::runner::Selection::from_args();
    let tests: [(&str, fn()); 8] = [
        ("whats_new_image_is_drawn", whats_new_image_is_drawn),
        ("hud_colours_in_pixels", hud_colours_in_pixels),
        ("stale_limits_are_dimmed", stale_limits_are_dimmed),
        (
            "waiting_dot_is_yellow_and_tinted",
            waiting_dot_is_yellow_and_tinted,
        ),
        (
            "waiting_dot_breathes_smoothly_about_its_centre",
            waiting_dot_breathes_smoothly_about_its_centre,
        ),
        (
            "reduced_motion_waiting_has_a_ring",
            reduced_motion_waiting_has_a_ring,
        ),
        (
            "bell_flash_tints_only_its_pane",
            bell_flash_tints_only_its_pane,
        ),
        (
            "toast_icons_are_coloured_by_meaning",
            toast_icons_are_coloured_by_meaning,
        ),
    ];
    let names: Vec<&str> = tests.iter().map(|(name, _)| *name).collect();
    let selected = selection.select(&names);
    let mut failed = false;
    for (name, test) in tests {
        if !selected.contains(&name) {
            continue;
        }
        match panic::catch_unwind(AssertUnwindSafe(test)) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed = true;
            }
        }
    }
    support::remove_test_homes();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
