//! The living mascot of one window (A9): its mood machine and milestones,
//! the bubble and overlay glyph, the per-mood motion, the drag to a corner
//! and the right click menu. [`emit`] sends an event to the active
//! window's mascot.
//!
//! Test lookup keys: `mascot-badge` (the badge's resting box, which a drag
//! moves), `mascot-bubble`, `mascot-overlay`, `mascot-menu` and
//! `mascot-menu-item:<label>`.

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    anchored, canvas, deferred, div, point, px, Animation, AnimationExt as _, AnyElement, App,
    Context, DispatchPhase, Div, ElementId, Entity, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, Task, WeakEntity, Window, WindowId,
};
use kimbo_config::look::{Corner, GEIST_MONO};

use super::{react, KimboEvent, Milestones, Mood, MoodMachine, Now};
use crate::chrome::mascot::{badge_origin, LABEL};
use crate::look::metrics::{
    BADGE_HEIGHT, BADGE_RADIUS, BADGE_TEXT, BADGE_WIDTH, LINE, LISTBOX_OPTION_HEIGHT, LISTBOX_PAD,
    LISTBOX_WINDOW_MARGIN, RADIUS_PILL, RADIUS_POPOVER, RADIUS_ROW_TIGHT,
};
use crate::look::ui::floating_layer;
use crate::look::widgets::swallow_mouse;
use crate::look::{self, text, Look, TokenKey};
use crate::settings_ui::SettingsPage;
use crate::KimboWindow;

/// How long a bubble stays.
pub const BUBBLE_FOR: Duration = Duration::from_millis(2500);
/// How long an overlay glyph stays.
pub const OVERLAY_FOR: Duration = Duration::from_millis(1600);
/// A primary press that moves further than this is a drag, not a click.
pub const DRAG_THRESHOLD: f32 = 4.0;
/// The menu's items.
pub const HIDE_ITEM: &str = "Hide for this session";
pub const SETTINGS_ITEM: &str = "Kimbo settings\u{2026}";

const BUBBLE_GAP: f32 = 8.0;
const BUBBLE_PAD_X: f32 = 10.0;
const BUBBLE_PAD_Y: f32 = 4.0;
const OVERLAY_SIZE: f32 = 14.0;
const MENU_WIDTH: f32 = 180.0;
/// Long loops (breathe, sway, focus) redraw at most this often: their
/// motion is slow, and each step redraws the window.
const SLOW_LOOP_FPS: f32 = 15.0;

/// The mascots of the open windows, and whether the app's greeting went.
#[derive(Default)]
struct MascotBus {
    app_started: bool,
    /// How often a window asked for the greeting (test seam).
    app_start_asks: usize,
    mascots: Vec<(WindowId, WeakEntity<Mascot>)>,
}

impl gpui::Global for MascotBus {}

/// Registers `mascot` as window `id`'s.
pub(crate) fn register(cx: &mut App, id: WindowId, mascot: &Entity<Mascot>) {
    let bus = cx.default_global::<MascotBus>();
    bus.mascots.retain(|(_, m)| m.upgrade().is_some());
    bus.mascots.push((id, mascot.downgrade()));
}

/// Sends `event` to the active window's mascot only; nothing without an
/// active Kimbo window.
pub fn emit(cx: &mut App, event: KimboEvent) {
    let Some(id) = cx.active_window().map(|w| w.window_id()) else {
        return;
    };
    let mascot = cx.try_global::<MascotBus>().and_then(|bus| {
        bus.mascots
            .iter()
            .find(|(w, _)| *w == id)
            .and_then(|(_, m)| m.upgrade())
    });
    if let Some(mascot) = mascot {
        mascot.update(cx, |m, cx| m.event(event, cx));
    }
}

/// `true` the first time it is asked in this app run: the window asking
/// gets the greeting ([`KimboEvent::AppStart`]).
#[doc(hidden)]
pub fn take_app_start(cx: &mut App) -> bool {
    let bus = cx.default_global::<MascotBus>();
    bus.app_start_asks += 1;
    !std::mem::replace(&mut bus.app_started, true)
}

/// How often windows asked for the greeting so far (test seam).
#[doc(hidden)]
pub fn app_start_asks(cx: &App) -> usize {
    cx.try_global::<MascotBus>()
        .map_or(0, |bus| bus.app_start_asks)
}

/// The local hour of day (0 to 23).
fn local_hour() -> u8 {
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    extern "C" {
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // SAFETY: `localtime_r` writes only into `tm`, which is a valid,
    // writable `struct tm` (the macOS layout above); `now` outlives it.
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !localtime_r(&now, &mut tm).is_null() };
    if ok {
        tm.hour.clamp(0, 23) as u8
    } else {
        12
    }
}

/// A primary press on the badge, until its release.
#[derive(Clone, Copy)]
struct Press {
    /// Where the pointer went down, in the window.
    at: Point<Pixels>,
    /// The badge's top left corner then.
    origin: Point<Pixels>,
    /// It moved past [`DRAG_THRESHOLD`]: a drag.
    dragging: bool,
}

/// One window's mascot.
pub struct Mascot {
    machine: MoodMachine,
    milestones: Milestones,
    /// The mascot's clock starts here (the executor's clock).
    start: Instant,
    rng: u64,
    /// The bubble's text and when it goes (ms on the mascot's clock).
    bubble: Option<(String, u64)>,
    overlay: Option<(&'static str, u64)>,
    /// Hidden in this window until relaunch (the menu).
    hidden: bool,
    press: Option<Press>,
    /// The badge's top left corner while it is dragged.
    drag_origin: Option<Point<Pixels>>,
    /// The open menu, where it was asked for.
    menu: Option<Point<Pixels>>,
    root: WeakEntity<KimboWindow>,
    timer: Option<Task<()>>,
    /// The face and bubble drawn in the last frame (`None`: no badge).
    shown_face: Option<&'static str>,
    shown_bubble: Option<String>,
    /// Frames the badge's motion drew (test seam: an inactive or hidden
    /// window draws none).
    motion_frames: std::rc::Rc<std::cell::Cell<u64>>,
    /// Redraws when the window shows or hides (gpui redraws on focus
    /// changes by itself), so the motion stops and starts with it.
    _visibility: Option<gpui::Subscription>,
    /// The local hour and the wall clock minute it was read in.
    hour_cache: std::cell::Cell<Option<(u64, u8)>>,
}

impl Mascot {
    pub fn new(root: WeakEntity<KimboWindow>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = cx.background_executor().now();
        let now = Now {
            ms: 0,
            hour: local_hour(),
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let mut this = Self {
            machine: MoodMachine::new(now),
            milestones: Milestones::new(now),
            start,
            rng: seed | 1,
            bubble: None,
            overlay: None,
            hidden: false,
            press: None,
            drag_origin: None,
            menu: None,
            root,
            timer: None,
            shown_face: None,
            shown_bubble: None,
            motion_frames: Default::default(),
            hour_cache: Default::default(),
            _visibility: Some(cx.observe_window_visibility(window, |_, _, _, cx| cx.notify())),
        };
        this.schedule(cx);
        this
    }

    fn now(&self, cx: &App) -> Now {
        let ms = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.start)
            .as_millis() as u64;
        Now {
            ms,
            hour: self.hour(),
        }
    }

    /// The local hour, read again at most once a minute (a keystroke reads
    /// the clock; `localtime_r` is not worth a call per key).
    fn hour(&self) -> u8 {
        let minute = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 60)
            .unwrap_or(0);
        match self.hour_cache.get() {
            Some((m, hour)) if m == minute => hour,
            _ => {
                let hour = local_hour();
                self.hour_cache.set(Some((minute, hour)));
                hour
            }
        }
    }

    fn random(&mut self) -> f64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// The mood showing now.
    pub fn mood(&self) -> Mood {
        self.machine.current()
    }

    /// Hidden in this window by the menu.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// The face drawn in the last frame; `None` when no badge was drawn.
    pub fn face_shown(&self) -> Option<&'static str> {
        self.shown_face
    }

    /// How many frames the badge's motion has drawn so far.
    pub fn motion_frames(&self) -> u64 {
        self.motion_frames.get()
    }

    /// The bubble drawn in the last frame.
    pub fn bubble_shown(&self) -> Option<&str> {
        self.shown_bubble.as_deref()
    }

    /// The window did not draw the badge this frame.
    pub(crate) fn not_drawn(&mut self) {
        self.shown_face = None;
        self.shown_bubble = None;
        self.press = None;
        self.drag_origin = None;
        self.menu = None;
    }

    /// Reacts to `event`: the mood, a bubble or the overlay glyph.
    pub fn event(&mut self, event: KimboEvent, cx: &mut Context<Self>) {
        let now = self.now(cx);
        let ticked = self.machine.tick(now).is_some();
        // `react` draws at most twice (bubble or not, which bubble).
        let draws = [self.random(), self.random()];
        let mut i = 0;
        let mut next = || {
            let v = draws[i.min(1)];
            i += 1;
            v
        };
        let r = react(
            event,
            &mut self.machine,
            &mut self.milestones,
            &mut next,
            now,
        );
        // A keystroke that changed nothing shown (the usual one) only moved
        // the sleepy deadline: the waiting timer finds it moved and waits
        // again, so neither a new timer nor a redraw.
        let quiet = event == KimboEvent::Typed
            && !ticked
            && r == super::Reaction::default()
            && self.timer.is_some();
        if quiet {
            return;
        }
        if let Some(text) = r.bubble {
            self.bubble = Some((text, now.ms + BUBBLE_FOR.as_millis() as u64));
            self.overlay = None;
        } else if let Some(glyph) = r.overlay {
            self.overlay = Some((glyph, now.ms + OVERLAY_FOR.as_millis() as u64));
        }
        self.schedule(cx);
        cx.notify();
    }

    /// Test seam: shows `mood` as a reaction would, without a bubble.
    #[doc(hidden)]
    pub fn force_mood(&mut self, mood: Mood, cx: &mut Context<Self>) {
        let now = self.now(cx);
        self.machine.trigger(mood, now);
        self.schedule(cx);
        cx.notify();
    }

    /// Fires due timers and drops what expired; then waits for the next.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = self.now(cx);
        let mut changed = self.machine.tick(now).is_some();
        if self
            .bubble
            .as_ref()
            .is_some_and(|(_, until)| now.ms >= *until)
        {
            self.bubble = None;
            changed = true;
        }
        if self
            .overlay
            .as_ref()
            .is_some_and(|(_, until)| now.ms >= *until)
        {
            self.overlay = None;
            changed = true;
        }
        if changed {
            cx.notify();
        }
        self.schedule(cx);
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        let next = [
            self.machine.next_deadline(),
            self.bubble.as_ref().map(|(_, u)| *u),
            self.overlay.as_ref().map(|(_, u)| *u),
        ]
        .into_iter()
        .flatten()
        .min();
        let Some(next) = next else {
            self.timer = None;
            return;
        };
        let wait = Duration::from_millis(next.saturating_sub(self.now(cx).ms));
        self.timer = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.tick(cx));
        }));
    }

    /// Closes the menu; whether one was open.
    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.menu.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// The menu is open.
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    fn hide_for_session(&mut self, cx: &mut Context<Self>) {
        self.hidden = true;
        self.menu = None;
        cx.notify();
        if let Some(root) = self.root.upgrade() {
            root.update(cx, |_, cx| cx.notify());
        }
    }

    fn press_left(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.menu = None;
        let corner = look::current(cx).mascot.corner;
        self.press = Some(Press {
            at,
            origin: badge_origin(corner, window.viewport_size()),
            dragging: false,
        });
        cx.notify();
    }

    fn pointer_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(press) = self.press.as_mut() else {
            return;
        };
        let delta = at - press.at;
        let far = f32::from(delta.x).hypot(f32::from(delta.y)) > DRAG_THRESHOLD;
        if !press.dragging && far {
            press.dragging = true;
        }
        if press.dragging {
            self.drag_origin = Some(press.origin + delta);
            cx.notify();
        }
    }

    fn press_lost(&mut self, cx: &mut Context<Self>) {
        let had_press = self.press.take().is_some();
        let had_drag = self.drag_origin.take().is_some();
        if had_press || had_drag {
            cx.notify();
        }
    }

    fn released(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        let dropped = self.drag_origin.take();
        cx.notify();
        if !press.dragging {
            self.event(KimboEvent::Click, cx);
            return;
        }
        let origin = dropped.unwrap_or(press.origin);
        let viewport = window.viewport_size();
        let centre_x = f32::from(origin.x) + BADGE_WIDTH / 2.0;
        let centre_y = f32::from(origin.y) + BADGE_HEIGHT / 2.0;
        let left = centre_x < f32::from(viewport.width) / 2.0;
        let top = centre_y < f32::from(viewport.height) / 2.0;
        let corner = match (top, left) {
            (true, true) => Corner::TopLeft,
            (true, false) => Corner::TopRight,
            (false, true) => Corner::BottomLeft,
            (false, false) => Corner::BottomRight,
        };
        let name = corner_name(corner).to_string();
        crate::settings::update(cx, |s| s.config.kimbo.corner = name);
    }
}

/// The setting's text for `corner`.
pub fn corner_name(corner: Corner) -> &'static str {
    match corner {
        Corner::BottomRight => "bottom_right",
        Corner::BottomLeft => "bottom_left",
        Corner::TopRight => "top_right",
        Corner::TopLeft => "top_left",
    }
}

/// An offset, scale and opacity for the badge at one moment of a motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    pub opacity: f32,
}

impl Pose {
    pub const REST: Pose = Pose {
        dx: 0.0,
        dy: 0.0,
        scale: 1.0,
        opacity: 1.0,
    };
}

/// One loop of `mood`'s motion: its length, whether it is a slow loop
/// (fewer redraws), and its pose at time `t` (0 to 1) of the loop.
///
/// gpui can transform only SVGs and images, so the rotations of today's
/// wiggle (curious) and tilt (wave) are drawn as a sideways shake and a
/// lean (a small shift right and up).
pub fn motion(mood: Mood) -> (Duration, bool, fn(f32) -> Pose) {
    fn pose(dx: f32, dy: f32, scale: f32, opacity: f32) -> Pose {
        Pose {
            dx,
            dy,
            scale,
            opacity,
        }
    }
    // 0 at the start and end of the loop, 1 halfway.
    fn swell(t: f32) -> f32 {
        (1.0 - (2.0 * PI * t).cos()) / 2.0
    }
    match mood {
        Mood::Idle => (Duration::from_millis(3000), true, |t| {
            pose(0.0, 0.0, 1.0 + 0.03 * swell(t), 1.0)
        }),
        Mood::Happy | Mood::Excited => (Duration::from_millis(400), false, |t| {
            pose(0.0, -4.0 * (PI * t).sin(), 1.0, 1.0)
        }),
        Mood::Curious => (Duration::from_millis(400), false, |t| {
            pose(2.0 * (2.0 * PI * t).sin(), 0.0, 1.0, 1.0)
        }),
        Mood::Sad => (Duration::from_millis(1800), false, |t| {
            pose(0.0, 2.0 * (PI * t).sin(), 1.0, 1.0)
        }),
        Mood::Sleepy => (Duration::from_millis(4000), true, |t| {
            pose((2.0 * PI * t).sin(), 0.0, 1.0, 1.0)
        }),
        Mood::Focused => (Duration::from_millis(2000), true, |t| {
            pose(0.0, 0.0, 1.0, 1.0 - 0.15 * swell(t))
        }),
        Mood::Love => (Duration::from_millis(600), false, |t| {
            pose(0.0, -6.0 * (PI * t).sin(), 1.0, 1.0)
        }),
        Mood::Wave => (Duration::from_millis(600), false, |t| {
            let lean = (PI * t).sin();
            pose(2.0 * lean, -lean, 1.0, 1.0)
        }),
    }
}

fn mood_index(mood: Mood) -> usize {
    match mood {
        Mood::Idle => 0,
        Mood::Sleepy => 1,
        Mood::Focused => 2,
        Mood::Curious => 3,
        Mood::Happy => 4,
        Mood::Excited => 5,
        Mood::Love => 6,
        Mood::Sad => 7,
        Mood::Wave => 8,
    }
}

/// Places the badge's face box at `pose` inside its resting box.
fn posed(el: Div, p: Pose) -> Div {
    let w = BADGE_WIDTH * p.scale;
    let h = BADGE_HEIGHT * p.scale;
    el.left(px(p.dx - (w - BADGE_WIDTH) / 2.0))
        .top(px(p.dy - (h - BADGE_HEIGHT) / 2.0))
        .w(px(w))
        .h(px(h))
        .opacity(p.opacity)
}

impl Render for Mascot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let corner = look.mascot.corner;
        let mood = self.machine.current();
        let face = mood.face();
        self.shown_face = Some(face);
        let bubble = self.bubble.as_ref().map(|(t, _)| t.clone());
        self.shown_bubble = bubble.clone();
        let overlay = self.overlay.map(|(g, _)| g);
        // gpui's setting (its animations honour it too) or Kimbo's own.
        let reduce = cx.reduce_motion() || crate::tab_drag::reduce_motion(cx);
        let this = cx.entity();

        let face_box = div()
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(BADGE_RADIUS))
            .bg(look.color(TokenKey::Surface))
            .border(px(LINE))
            .border_color(look.color(TokenKey::LineStrong))
            .font_family(GEIST_MONO)
            .text_size(px(BADGE_TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(look.color(TokenKey::Fg))
            .child(face);
        // Ruling P6C-2: the motion runs only while the window is active
        // and shown; otherwise the badge rests and asks for no frames.
        let still = reduce || !window.is_window_active() || !window.is_visible();
        let face_el: AnyElement = if still {
            posed(face_box, Pose::REST).into_any_element()
        } else {
            let (length, slow, pose_at) = motion(mood);
            let mut animation = Animation::new(length).repeat();
            if slow {
                animation = animation.with_max_fps(SLOW_LOOP_FPS);
            }
            let frames = self.motion_frames.clone();
            face_box
                .with_animation(
                    ElementId::from(("mascot-motion", mood_index(mood))),
                    animation,
                    move |el, t| {
                        frames.set(frames.get() + 1);
                        posed(el, pose_at(t))
                    },
                )
                .into_any_element()
        };

        let right_side = matches!(corner, Corner::BottomRight | Corner::TopRight);
        let top_side = matches!(corner, Corner::TopLeft | Corner::TopRight);
        let bubble_el = bubble.map(|text| {
            let el = text::desc(floating_layer(
                &look,
                div()
                    .id("mascot-bubble")
                    .debug_selector(|| "mascot-bubble".into())
                    .absolute()
                    .whitespace_nowrap()
                    .px(px(BUBBLE_PAD_X))
                    .py(px(BUBBLE_PAD_Y))
                    .rounded(px(RADIUS_PILL))
                    .bg(look.color(TokenKey::Surface)),
            ))
            .text_color(look.color(TokenKey::Fg))
            .on_mouse_move(hover_stops_here)
            .child(text);
            // Above the badge; under it in the top corners (above would
            // cover the tab row). On the badge's outer edge side.
            let el = if top_side {
                el.top(px(BADGE_HEIGHT + BUBBLE_GAP))
            } else {
                el.bottom(px(BADGE_HEIGHT + BUBBLE_GAP))
            };
            if right_side {
                el.right_0()
            } else {
                el.left_0()
            }
        });
        let overlay_el = overlay.map(|glyph| {
            div()
                .debug_selector(|| "mascot-overlay".into())
                .absolute()
                .top(px(-OVERLAY_SIZE / 2.0))
                .right(px(-OVERLAY_SIZE / 2.0))
                .text_size(px(OVERLAY_SIZE))
                .line_height(px(OVERLAY_SIZE))
                .on_mouse_move(hover_stops_here)
                .child(glyph)
        });

        let downs = this.clone();
        let ups = this.clone();
        let rights = this.clone();
        let mut root = div()
            .id("mascot-badge")
            .debug_selector(|| "mascot-badge".into())
            .role(Role::Image)
            .aria_label(LABEL)
            .absolute()
            .w(px(BADGE_WIDTH))
            .h(px(BADGE_HEIGHT))
            .occlude()
            .on_mouse_move(hover_stops_here)
            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                downs.update(cx, |m, cx| m.press_left(e.position, window, cx));
            })
            // The release of a press that came before the drag catcher was
            // drawn (no frame between the two).
            .on_mouse_up(MouseButton::Left, move |e: &MouseUpEvent, window, cx| {
                cx.stop_propagation();
                ups.update(cx, |m, cx| {
                    if m.press.is_some() {
                        m.pointer_moved(e.position, cx);
                        m.released(window, cx);
                    }
                });
            })
            .on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                rights.update(cx, |m, cx| {
                    m.press = None;
                    m.menu = Some(e.position);
                    cx.notify();
                });
            })
            .child(face_el)
            .children(bubble_el)
            .children(overlay_el);
        root = match self.drag_origin {
            Some(o) => root.left(o.x).top(o.y),
            None => {
                let o = badge_origin(corner, window.viewport_size());
                root.left(o.x).top(o.y)
            }
        };
        if self.press.is_some() {
            root = root.child(drag_catcher(this.clone()));
        }
        if let Some(at) = self.menu {
            root = root.child(menu(&look, at, &this, &self.root));
        }
        root
    }
}

/// A pointer moving over the mascot (no button held) is the mascot's: the
/// terminal under it reports no motion and shows no link or preview. A
/// drag that started in the terminal still passes over it.
fn hover_stops_here(e: &MouseMoveEvent, _: &mut Window, cx: &mut App) {
    if e.pressed_button.is_none() {
        cx.stop_propagation();
    }
}

/// While a press on the badge is held: every move and the release, from
/// anywhere in the window.
fn drag_catcher(mascot: Entity<Mascot>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let moves = mascot.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    // The release happened where the window did not see it
                    // (outside it): the press is over, with no click.
                    moves.update(cx, |m, cx| m.press_lost(cx));
                    return;
                }
                moves.update(cx, |m, cx| m.pointer_moved(e.position, cx));
                cx.stop_propagation();
            });
            let ups = mascot.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                ups.update(cx, |m, cx| {
                    m.pointer_moved(e.position, cx);
                    m.released(window, cx);
                });
                cx.stop_propagation();
            });
        },
    )
}

/// The right click menu (plan 3's listbox popover look).
fn menu(
    look: &Look,
    at: Point<Pixels>,
    mascot: &Entity<Mascot>,
    root: &WeakEntity<KimboWindow>,
) -> AnyElement {
    let item = |label: &'static str| {
        text::desc(div())
            .id(label)
            .debug_selector(move || format!("mascot-menu-item:{label}"))
            .role(Role::MenuItem)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .h(px(LISTBOX_OPTION_HEIGHT))
            .px(px(10.0))
            .rounded(px(RADIUS_ROW_TIGHT))
            .text_color(look.color(TokenKey::Fg))
            .hover({
                let hover = look.color(TokenKey::Hover);
                move |style| style.bg(hover)
            })
            .child(label)
    };
    let hide = mascot.downgrade();
    let open = mascot.downgrade();
    let outside = mascot.downgrade();
    let window_root = root.clone();
    let list = swallow_mouse(floating_layer(
        look,
        div()
            .id("mascot-menu")
            .debug_selector(|| "mascot-menu".into())
            .role(Role::Menu)
            .aria_label("Kimbo menu")
            .occlude()
            .flex()
            .flex_col()
            .w(px(MENU_WIDTH))
            .p(px(LISTBOX_PAD))
            .rounded(px(RADIUS_POPOVER))
            .bg(look.color(TokenKey::Surface)),
    ))
    .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
        let _ = outside.update(cx, |m, cx| m.close_menu(cx));
    })
    .child(item(HIDE_ITEM).on_click(move |_, _, cx| {
        let _ = hide.update(cx, |m, cx| m.hide_for_session(cx));
    }))
    .child(item(SETTINGS_ITEM).on_click(move |_, window, cx| {
        let _ = open.update(cx, |m, cx| m.close_menu(cx));
        let _ = window_root.update(cx, |w, cx| {
            w.open_settings(Some(SettingsPage::Kimbo), window, cx)
        });
    }));
    deferred(
        anchored()
            .position(point(at.x, at.y))
            .snap_to_window_with_margin(px(LISTBOX_WINDOW_MARGIN))
            .child(list),
    )
    .with_priority(1)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_motion_starts_at_rest_and_moves() {
        for mood in [
            Mood::Idle,
            Mood::Sleepy,
            Mood::Focused,
            Mood::Curious,
            Mood::Happy,
            Mood::Excited,
            Mood::Love,
            Mood::Sad,
            Mood::Wave,
        ] {
            let (_, _, at) = motion(mood);
            let start = at(0.0);
            assert!((start.dx).abs() < 1e-4 && start.dy.abs() < 1e-4, "{mood:?}");
            assert!((start.scale - 1.0).abs() < 1e-4 && (start.opacity - 1.0).abs() < 1e-4);
            assert_ne!(at(0.25), start, "{mood:?} moves");
        }
    }

    #[test]
    fn motion_sizes_follow_the_spec() {
        let (d, slow, at) = motion(Mood::Idle);
        assert_eq!((d, slow), (Duration::from_millis(3000), true));
        assert!((at(0.5).scale - 1.03).abs() < 1e-4);
        let (d, _, at) = motion(Mood::Happy);
        assert_eq!(d, Duration::from_millis(400));
        assert!((at(0.5).dy + 4.0).abs() < 1e-4);
        assert!((motion(Mood::Love).2(0.5).dy + 6.0).abs() < 1e-4);
        assert!((motion(Mood::Sad).2(0.5).dy - 2.0).abs() < 1e-4);
        assert!((motion(Mood::Focused).2(0.5).opacity - 0.85).abs() < 1e-4);
        assert!((motion(Mood::Sleepy).2(0.25).dx - 1.0).abs() < 1e-4);
    }

    #[test]
    fn corner_names_parse_back() {
        for c in [
            Corner::BottomRight,
            Corner::BottomLeft,
            Corner::TopRight,
            Corner::TopLeft,
        ] {
            assert_eq!(Corner::parse(corner_name(c)), c);
        }
    }

    #[test]
    fn local_hour_is_an_hour() {
        assert!(local_hour() < 24);
    }
}
