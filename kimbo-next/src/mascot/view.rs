//! The living mascot of one window, ported from today's `kimbo.ts`,
//! `kimbo-dom.ts` and `kimbo.css`: its mood machine and milestones, the
//! picture with the mood's CSS motion ([`super::motion`], drawn by
//! [`super::sprite`]), the bubble and overlay glyphs, the drag to a corner
//! and the right click menu. [`emit`] sends an event to the active
//! window's mascot.
//!
//! Test lookup keys: `mascot-badge` (the picture's 56 x 56 box, which a
//! drag moves), `mascot-picture` (the drawn frame, with room for the
//! shadow and the motion), `mascot-bubble`, `mascot-overlay`,
//! `mascot-menu` and `mascot-menu-item:<label>`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    anchored, canvas, deferred, div, point, px, Animation, AnimationExt as _, AnyElement, App,
    BoxShadow, Context, Corners, CursorStyle, DispatchPhase, Div, ElementId, Entity, Font,
    FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, Point, RenderImage, Rgba, Role, SharedString, Task, TextRun, WeakEntity, Window,
    WindowId,
};
use kimbo_config::look::Corner;

use super::motion::{self, bubble_pose, Across, Ease, OverlayKind, Transform};
use super::sprite::{self, Dress, Filter, Picture, BOX, ROOM};
use super::{on_mood, react, KimboEvent, Milestones, Mood, MoodMachine, Now, Reaction};
use crate::chrome::mascot::{badge_origin, LABEL};
use crate::look::metrics::{BADGE_HEIGHT, BADGE_WIDTH, LISTBOX_WINDOW_MARGIN};
use crate::look::widgets::swallow_mouse;
use crate::look::{self, Look, TokenKey};
use crate::settings_ui::SettingsPage;
use crate::KimboWindow;

/// How long a bubble stays (`setTimeout(.., 2500)`).
pub const BUBBLE_FOR: Duration = Duration::from_millis(2500);
/// How long an overlay glyph stays (`showOverlay`'s 1600 ms).
pub const OVERLAY_FOR: Duration = Duration::from_millis(1600);
/// A press that moves further than this before its release is a drag,
/// not a click.
pub const DRAG_THRESHOLD: f32 = 4.0;
/// The menu's items.
pub const HIDE_ITEM: &str = "Hide for this session";
pub const SETTINGS_ITEM: &str = "Kimbo settings\u{2026}";
/// The picture's filter and shadow change over this long (`transition:
/// filter 0.2s`, CSS's default `ease`).
pub const FILTER_TRANSITION: Duration = Duration::from_millis(200);

/// Today's UI font for the bubble and the menu (`system-ui`).
const SYSTEM_FONT: &str = ".SystemUIFont";
/// `.kimbo-bubble`: 11 px, padding 4 8, radius 10, 6 px above the
/// picture, a 4 px tail.
const BUBBLE_TEXT: f32 = 11.0;
const BUBBLE_PAD_X: f32 = 8.0;
const BUBBLE_PAD_Y: f32 = 4.0;
const BUBBLE_RADIUS: f32 = 10.0;
const BUBBLE_GAP: f32 = 6.0;
const BUBBLE_TAIL: f32 = 4.0;
/// `.kimbo-menu`: 13 px, radius 6, padding 4 0, items 6 14, at least
/// 160 wide, `box-shadow: 0 4px 12px rgba(0,0,0,0.4)`.
const MENU_TEXT: f32 = 13.0;
const MENU_RADIUS: f32 = 6.0;
const MENU_PAD_Y: f32 = 4.0;
const MENU_ITEM_PAD_X: f32 = 14.0;
const MENU_ITEM_PAD_Y: f32 = 6.0;
const MENU_MIN_WIDTH: f32 = 160.0;
/// CSS's `line-height: normal` for the system font, near enough.
const LINE_NORMAL: f32 = 1.2;
/// Long loops (breathe, sway, focus) redraw at most this often while
/// nothing else moves: their motion is slow, and each step redraws the
/// window.
const SLOW_LOOP_FPS: f32 = 15.0;

/// The mascots of the open windows.
#[derive(Default)]
struct MascotBus {
    /// Windows opened from now on do not greet (test seam).
    greetings_off: bool,
    /// How often a window asked whether it greets (test seam).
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

/// Whether a window opening now greets ([`KimboEvent::AppStart`]). Today
/// every window runs its own Kimbo and greets once when it opens.
pub(crate) fn window_greets(cx: &mut App) -> bool {
    let bus = cx.default_global::<MascotBus>();
    bus.app_start_asks += 1;
    !bus.greetings_off
}

/// Test seam: windows opened after this call do not greet. `true` the
/// first time it is called.
#[doc(hidden)]
pub fn take_app_start(cx: &mut App) -> bool {
    let bus = cx.default_global::<MascotBus>();
    !std::mem::replace(&mut bus.greetings_off, true)
}

/// How often windows asked whether they greet so far (test seam).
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

/// A primary press on the badge, until its release (today's `dragging`).
#[derive(Clone, Copy)]
struct Press {
    /// Where the pointer went down, in the window.
    at: Point<Pixels>,
}

/// The bubble showing: its text and when it came and goes (ms on the
/// mascot's clock).
#[derive(Clone)]
struct Bubble {
    text: String,
    since: u64,
    until: u64,
    serial: u64,
}

#[derive(Clone, Copy)]
struct Overlay {
    kind: OverlayKind,
    since: u64,
    until: u64,
    serial: u64,
}

/// The last frame drawn and what it showed, so a still picture is not
/// drawn again.
#[derive(Default)]
struct FrameCache {
    last: Option<(FrameKey, Arc<RenderImage>)>,
}

#[derive(Clone, Copy, PartialEq)]
struct FrameKey {
    dress: Dress,
    from: Option<(Dress, i32)>,
    pose: [i32; 5],
    scale: i32,
}

impl FrameCache {
    fn get(
        &mut self,
        dress: Dress,
        from: Option<(Dress, f32)>,
        pose: Transform,
        scale: f32,
    ) -> Arc<RenderImage> {
        let q = |v: f32| (v * 1000.0).round() as i32;
        let key = FrameKey {
            dress,
            from: from.map(|(d, mix)| (d, q(mix))),
            pose: [q(pose.tx), q(pose.ty), q(pose.sx), q(pose.sy), q(pose.rot)],
            scale: q(scale),
        };
        if let Some((k, img)) = &self.last {
            if *k == key {
                return img.clone();
            }
        }
        // The frame it replaces is dropped here; gpui frees its atlas tile
        // after the next frame that does not paint it.
        let img = sprite::render_image(dress, from, pose, scale);
        self.last = Some((key, img.clone()));
        img
    }
}

/// One window's mascot.
pub struct Mascot {
    machine: MoodMachine,
    milestones: Milestones,
    /// The mascot's clock starts here (the executor's clock).
    start: Instant,
    rng: u64,
    bubble: Option<Bubble>,
    /// Today appends an overlay per reaction; each goes after 1.6 s.
    overlays: Vec<Overlay>,
    serial: u64,
    /// Hidden in this window until relaunch (the menu).
    hidden: bool,
    press: Option<Press>,
    /// The badge's top left corner while it is dragged.
    drag_origin: Option<Point<Pixels>>,
    /// The open menu, where it was asked for.
    menu: Option<Point<Pixels>>,
    root: WeakEntity<KimboWindow>,
    timer: Option<Task<()>>,
    /// What the last frame drew (`None`: no badge).
    shown_mood: Option<Mood>,
    shown_picture: Option<Picture>,
    shown_bubble: Option<String>,
    shown_overlays: Vec<OverlayKind>,
    shown_dragging: bool,
    /// The dress drawn last, and the filter transition running: the dress
    /// it started from and when (ms).
    dress: Option<Dress>,
    transition: Option<(Dress, u64)>,
    frames: Rc<RefCell<FrameCache>>,
    /// Frames the badge's motion drew (test seam: an inactive or hidden
    /// window draws none).
    motion_frames: Rc<std::cell::Cell<u64>>,
    /// The body pose of the last motion frame (test seam).
    last_pose: Rc<std::cell::Cell<Transform>>,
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
            overlays: Vec::new(),
            serial: 0,
            hidden: false,
            press: None,
            drag_origin: None,
            menu: None,
            root,
            timer: None,
            shown_mood: None,
            shown_picture: None,
            shown_bubble: None,
            shown_overlays: Vec::new(),
            shown_dragging: false,
            dress: None,
            transition: None,
            frames: Default::default(),
            motion_frames: Default::default(),
            last_pose: Rc::new(std::cell::Cell::new(Transform::IDENTITY)),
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

    /// Two draws for a reaction (it uses at most two).
    fn draws(&mut self) -> impl FnMut() -> f64 {
        let draws = [self.random(), self.random()];
        let mut i = 0;
        move || {
            let v = draws[i.min(1)];
            i += 1;
            v
        }
    }

    /// The mood showing now.
    pub fn mood(&self) -> Mood {
        self.machine.current()
    }

    /// Hidden in this window by the menu.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// The mood drawn in the last frame; `None` when no badge was drawn.
    pub fn mood_shown(&self) -> Option<Mood> {
        self.shown_mood
    }

    /// The picture drawn in the last frame; `None` when no badge was
    /// drawn.
    pub fn shown_image(&self) -> Option<Picture> {
        self.shown_picture
    }

    /// How many frames the badge's motion has drawn so far.
    pub fn motion_frames(&self) -> u64 {
        self.motion_frames.get()
    }

    /// The body pose of the last motion frame.
    pub fn last_pose(&self) -> Transform {
        self.last_pose.get()
    }

    /// The bubble drawn in the last frame.
    pub fn bubble_shown(&self) -> Option<&str> {
        self.shown_bubble.as_deref()
    }

    /// The overlays drawn in the last frame.
    pub fn overlays_shown(&self) -> &[OverlayKind] {
        &self.shown_overlays
    }

    /// The last frame drew the drag shadow (a press is held).
    pub fn dragging_shown(&self) -> bool {
        self.shown_dragging
    }

    /// The window did not draw the badge this frame.
    pub(crate) fn not_drawn(&mut self) {
        self.shown_mood = None;
        self.shown_picture = None;
        self.shown_bubble = None;
        self.shown_overlays.clear();
        self.shown_dragging = false;
        self.press = None;
        self.drag_origin = None;
        self.menu = None;
    }

    /// Shows a reaction's bubble (replacing any bubble) or overlay (added
    /// to any showing), as today's `showBubble` and `showOverlay`.
    fn show(&mut self, r: Reaction, now: u64) {
        if let Some(text) = r.bubble {
            self.serial += 1;
            self.bubble = Some(Bubble {
                text,
                since: now,
                until: now + BUBBLE_FOR.as_millis() as u64,
                serial: self.serial,
            });
        }
        if let Some(kind) = r.overlay {
            self.serial += 1;
            self.overlays.push(Overlay {
                kind,
                since: now,
                until: now + OVERLAY_FOR.as_millis() as u64,
                serial: self.serial,
            });
        }
    }

    /// Fires due mood timers; a mood they set rolls its bubble or overlay
    /// as today's subscriber does (falling asleep shows its zzz).
    fn tick_mood(&mut self, now: Now) -> bool {
        match self.machine.tick(now) {
            Some(mood) => {
                let mut rng = self.draws();
                let r = on_mood(mood, &mut rng);
                self.show(r, now.ms);
                true
            }
            None => false,
        }
    }

    /// Reacts to `event`: the mood, a bubble or the overlay glyph.
    pub fn event(&mut self, event: KimboEvent, cx: &mut Context<Self>) {
        let now = self.now(cx);
        let ticked = self.tick_mood(now);
        let mut next = self.draws();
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
            && r == Reaction::default()
            && self.timer.is_some();
        if quiet {
            return;
        }
        self.show(r, now.ms);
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
        let mut changed = self.tick_mood(now);
        if self.bubble.as_ref().is_some_and(|b| now.ms >= b.until) {
            self.bubble = None;
            changed = true;
        }
        let before = self.overlays.len();
        self.overlays.retain(|o| now.ms < o.until);
        changed |= self.overlays.len() != before;
        if changed {
            cx.notify();
        }
        self.schedule(cx);
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        let next = [
            self.machine.next_deadline(),
            self.bubble.as_ref().map(|b| b.until),
            self.overlays.iter().map(|o| o.until).min(),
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

    fn press_left(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        self.press = Some(Press { at });
        cx.notify();
    }

    /// Today's `mousemove` while dragging: the picture follows the
    /// pointer, centred on it.
    fn pointer_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.press.is_none() {
            return;
        }
        self.drag_origin = Some(at - point(px(BADGE_WIDTH / 2.0), px(BADGE_HEIGHT / 2.0)));
        cx.notify();
    }

    fn press_lost(&mut self, cx: &mut Context<Self>) {
        let had_press = self.press.take().is_some();
        let had_drag = self.drag_origin.take().is_some();
        if had_press || had_drag {
            cx.notify();
        }
    }

    /// Today's `mouseup`: a move of more than 4 px snaps to the corner
    /// nearest the pointer, saves it and swallows the click; otherwise it
    /// is a click.
    fn released(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        self.drag_origin = None;
        cx.notify();
        let delta = at - press.at;
        let moved = f32::from(delta.x).hypot(f32::from(delta.y)) > DRAG_THRESHOLD;
        if !moved {
            self.event(KimboEvent::Click, cx);
            return;
        }
        let corner = nearest_corner(at, window.viewport_size());
        let name = corner_name(corner).to_string();
        crate::settings::update(cx, |s| s.config.kimbo.corner = name);
    }

    /// The dress to draw now, and the filter transition's start dress and
    /// progress while one runs. A still badge changes at once.
    fn dress_now(&mut self, dress: Dress, now: u64, still: bool) -> Option<(Dress, f32)> {
        let prev = self.dress.replace(dress);
        if still {
            self.transition = None;
            return None;
        }
        if let Some(prev) = prev {
            if (prev.filter, prev.shadow) != (dress.filter, dress.shadow) {
                self.transition = Some((prev, now));
            }
        }
        let (from, since) = self.transition?;
        let length = FILTER_TRANSITION.as_millis() as u64;
        if now >= since + length {
            self.transition = None;
            return None;
        }
        let mix = Ease::EASE.at((now - since) as f32 / length as f32);
        Some((
            Dress {
                picture: dress.picture,
                ..from
            },
            mix,
        ))
    }
}

/// Today's `nearestCorner`: the window quarter the pointer is in.
pub fn nearest_corner(at: Point<Pixels>, viewport: gpui::Size<Pixels>) -> Corner {
    let top = at.y < viewport.height / 2.0;
    let left = at.x < viewport.width / 2.0;
    match (top, left) {
        (true, true) => Corner::TopLeft,
        (true, false) => Corner::TopRight,
        (false, true) => Corner::BottomLeft,
        (false, false) => Corner::BottomRight,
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

/// `c` through the mood's CSS filter (it covers the bubble and glyphs
/// too, as they are the picture element's children today).
fn filtered(c: Rgba, f: Filter) -> Hsla {
    let s = f.saturate;
    let r = (0.213 + 0.787 * s) * c.r + (0.715 - 0.715 * s) * c.g + (0.072 - 0.072 * s) * c.b;
    let g = (0.213 - 0.213 * s) * c.r + (0.715 + 0.285 * s) * c.g + (0.072 - 0.072 * s) * c.b;
    let b = (0.213 - 0.213 * s) * c.r + (0.715 - 0.715 * s) * c.g + (0.072 + 0.928 * s) * c.b;
    let k = f.brightness;
    Rgba {
        r: (r * k).clamp(0.0, 1.0),
        g: (g * k).clamp(0.0, 1.0),
        b: (b * k).clamp(0.0, 1.0),
        a: c.a,
    }
    .into()
}

/// The picture's `drop-shadow`, as a box shadow for the bubble.
fn drop_shadow(alpha: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: alpha,
        },
        offset: point(px(0.0), px(sprite::Shadow::REST.dy)),
        blur_radius: px(sprite::Shadow::REST.blur),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Everything one frame of the badge draws besides the pose: built in
/// `render`, drawn at each motion step.
#[derive(Clone)]
struct Scene {
    dress: Dress,
    from: Option<(Dress, f32)>,
    still: bool,
    frames: Rc<RefCell<FrameCache>>,
    bubble: Option<(String, Duration, u64)>,
    /// Each overlay, its age and the glyph's width at its own size.
    overlays: Vec<(OverlayKind, Duration, u64, f32)>,
    surface: Rgba,
    fg: Rgba,
    accent: Rgba,
    yellow: Rgba,
}

impl Scene {
    /// The badge's contents at body pose `pose`, in `el` (the 56 x 56 box).
    fn draw(&self, el: Div, pose: Transform) -> Div {
        let centre = BOX / 2.0;
        // A point of the box (from its top left) moved with the body.
        let moved = |x: f32, y: f32| {
            let (mx, my) = pose.apply((x - centre, y - centre));
            (mx + centre, my + centre)
        };
        let frames = self.frames.clone();
        let (dress, from) = (self.dress, self.from);
        let picture = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let image = frames
                    .borrow_mut()
                    .get(dress, from, pose, window.scale_factor());
                if let Err(e) =
                    window.paint_image(bounds, bounds, Corners::default(), image, 0, false)
                {
                    log::warn!("could not paint the mascot: {e:#}");
                }
            },
        )
        .absolute()
        .left(px(-ROOM))
        .top(px(-ROOM))
        .w(px(BOX + 2.0 * ROOM))
        .h(px(BOX + 2.0 * ROOM));
        let picture = div()
            .debug_selector(|| "mascot-picture".into())
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(picture);

        let filter = self.dress.filter;
        let scale_of = |t: Transform| (t.sx * t.sy).sqrt();
        let overlays = self.overlays.iter().map(|&(kind, age, serial, width)| {
            let spec = kind.spec();
            let p = if self.still {
                spec.resting()
            } else {
                spec.pose(age)
            };
            let f = spec.font_size;
            let h = f * LINE_NORMAL;
            let left = match spec.across {
                Across::FromCentre => centre,
                Across::Right(r) => BOX - r - width,
            };
            let shift = if spec.centred { -width / 2.0 } else { 0.0 };
            let (cx, cy) = moved(
                left + width / 2.0 + shift + p.transform.tx,
                spec.top + h / 2.0 + p.transform.ty,
            );
            let s = scale_of(p.transform) * scale_of(pose);
            let colour = match kind {
                OverlayKind::Zzz => self.accent,
                OverlayKind::Question => self.yellow,
                _ => self.fg,
            };
            div()
                .id(("mascot-overlay", serial))
                .debug_selector(|| "mascot-overlay".into())
                .absolute()
                .left(px(cx - width * s / 2.0))
                .top(px(cy - h * s / 2.0))
                .w(px(width * s))
                .h(px(h * s))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .font_family(SYSTEM_FONT)
                .text_size(px(f * s))
                .line_height(px(h * s))
                .font_weight(if spec.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(filtered(colour, filter))
                .opacity(p.opacity)
                .on_mouse_move(hover_stops_here)
                .child(spec.glyph)
        });

        let bubble = self.bubble.as_ref().map(|(text, age, serial)| {
            let (dy, opacity) = if self.still {
                (0.0, 1.0)
            } else {
                bubble_pose(*age)
            };
            // The tail's tip, 2 px above the picture's box, centred.
            let (ax, ay) = moved(centre, -(BUBBLE_GAP - BUBBLE_TAIL));
            let surface = filtered(self.surface, filter);
            let tail = canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let mut path = PathBuilder::fill();
                    path.move_to(b.origin);
                    path.line_to(point(b.right(), b.top()));
                    path.line_to(point(b.center().x, b.bottom()));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, surface);
                    }
                },
            )
            .w(px(2.0 * BUBBLE_TAIL))
            .h(px(BUBBLE_TAIL));
            const ROOM_W: f32 = 600.0;
            const ROOM_H: f32 = 200.0;
            div()
                .id(("mascot-bubble-room", *serial))
                .absolute()
                .left(px(ax - ROOM_W / 2.0))
                .top(px(ay + dy - ROOM_H))
                .w(px(ROOM_W))
                .h(px(ROOM_H))
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .opacity(opacity)
                .child(
                    div()
                        .id("mascot-bubble")
                        .debug_selector(|| "mascot-bubble".into())
                        .whitespace_nowrap()
                        .px(px(BUBBLE_PAD_X))
                        .py(px(BUBBLE_PAD_Y))
                        .rounded(px(BUBBLE_RADIUS))
                        .bg(surface)
                        .shadow(drop_shadow(sprite::Shadow::REST.alpha))
                        .font_family(SYSTEM_FONT)
                        .text_size(px(BUBBLE_TEXT))
                        .line_height(px(BUBBLE_TEXT * LINE_NORMAL))
                        .text_color(filtered(self.fg, filter))
                        .on_mouse_move(hover_stops_here)
                        .child(SharedString::from(text.clone())),
                )
                .child(tail)
        });

        el.child(picture).children(overlays).children(bubble)
    }
}

impl Render for Mascot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look::current(cx).clone();
        let corner = look.mascot.corner;
        let mood = self.machine.current();
        let now = self.now(cx).ms;
        // gpui's setting (its animations honour it too) or Kimbo's own.
        let reduce = cx.reduce_motion() || crate::tab_drag::reduce_motion(cx);
        // Ruling P6C-2: the motion runs only while the window is active
        // and shown; otherwise the badge rests and asks for no frames.
        let still = reduce || !window.is_window_active() || !window.is_visible();
        let dragging = self.press.is_some();
        let dress = Dress::new(mood, dragging);
        let from = self.dress_now(dress, now, still);
        self.shown_mood = Some(mood);
        self.shown_picture = Some(dress.picture);
        self.shown_dragging = dragging;
        self.shown_bubble = self.bubble.as_ref().map(|b| b.text.clone());
        self.shown_overlays = self.overlays.iter().map(|o| o.kind).collect();
        let this = cx.entity();

        let age = |since: u64| Duration::from_millis(now.saturating_sub(since));
        let text_system = window.text_system().clone();
        let measure = |spec: &motion::OverlaySpec| {
            let font = Font {
                weight: if spec.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                ..gpui::font(SYSTEM_FONT)
            };
            let run = TextRun {
                len: spec.glyph.len(),
                font,
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = text_system.shape_line(spec.glyph.into(), px(spec.font_size), &[run], None);
            f32::from(line.width).max(1.0)
        };
        let scene = Scene {
            dress,
            from,
            still,
            frames: self.frames.clone(),
            bubble: self
                .bubble
                .as_ref()
                .map(|b| (b.text.clone(), age(b.since), b.serial)),
            overlays: self
                .overlays
                .iter()
                .map(|o| (o.kind, age(o.since), o.serial, measure(&o.kind.spec())))
                .collect(),
            surface: look.rgba(TokenKey::Surface),
            fg: look.rgba(TokenKey::Fg),
            accent: look.rgba(TokenKey::Accent),
            yellow: look.rgba(TokenKey::Yellow),
        };
        // Something besides the body moves: draw every frame.
        let busy = scene.bubble.is_some() || !scene.overlays.is_empty() || from.is_some();
        if from.is_some() {
            window.request_animation_frame();
        }

        let body = div().absolute().left_0().top_0().size_full();
        let body: AnyElement = if still {
            scene.draw(body, Transform::IDENTITY).into_any_element()
        } else {
            let motion = motion::body(mood);
            let slow = matches!(mood, Mood::Idle | Mood::Sleepy | Mood::Focused);
            let mut animation = Animation::new(motion.length).repeat();
            if slow && !busy {
                animation = animation.with_max_fps(SLOW_LOOP_FPS);
            }
            let frames = self.motion_frames.clone();
            let last_pose = self.last_pose.clone();
            body.with_animation(
                ElementId::from(("mascot-motion", mood_index(mood))),
                animation,
                move |el, t| {
                    frames.set(frames.get() + 1);
                    let pose = motion.pose(t);
                    last_pose.set(pose);
                    scene.draw(el, pose)
                },
            )
            .into_any_element()
        };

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
            // `cursor: grab`, `grabbing` while dragged.
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_move(hover_stops_here)
            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                downs.update(cx, |m, cx| m.press_left(e.position, cx));
            })
            // The release of a press that came before the drag catcher was
            // drawn (no frame between the two).
            .on_mouse_up(MouseButton::Left, move |e: &MouseUpEvent, window, cx| {
                cx.stop_propagation();
                ups.update(cx, |m, cx| {
                    if m.press.is_some() {
                        m.released(e.position, window, cx);
                    }
                });
            })
            .on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                rights.update(cx, |m, cx| {
                    m.press = None;
                    m.drag_origin = None;
                    m.menu = Some(e.position);
                    cx.notify();
                });
            })
            .child(body);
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
/// anywhere in the window (today listens on `window`).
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
                ups.update(cx, |m, cx| m.released(e.position, window, cx));
                cx.stop_propagation();
            });
        },
    )
}

/// The right click menu, as today's `.kimbo-menu`.
fn menu(
    look: &Look,
    at: Point<Pixels>,
    mascot: &Entity<Mascot>,
    root: &WeakEntity<KimboWindow>,
) -> AnyElement {
    // `:hover` paints `--active-border` with `--bg` text: the accent and
    // the theme's own ground (without the window's opacity).
    let bg = look.tokens().get(TokenKey::Bg);
    let on_hover: Hsla = Rgba {
        r: f32::from(bg.r) / 255.0,
        g: f32::from(bg.g) / 255.0,
        b: f32::from(bg.b) / 255.0,
        a: 1.0,
    }
    .into();
    let accent = look.color(TokenKey::Accent);
    let item = |label: &'static str| {
        div()
            .id(label)
            .debug_selector(move || format!("mascot-menu-item:{label}"))
            .role(Role::MenuItem)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .px(px(MENU_ITEM_PAD_X))
            .py(px(MENU_ITEM_PAD_Y))
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(look.color(TokenKey::Fg))
            .hover(move |style| style.bg(accent).text_color(on_hover))
            .child(label)
    };
    let hide = mascot.downgrade();
    let open = mascot.downgrade();
    let outside = mascot.downgrade();
    let window_root = root.clone();
    let list = swallow_mouse(
        div()
            .id("mascot-menu")
            .debug_selector(|| "mascot-menu".into())
            .role(Role::Menu)
            .aria_label("Kimbo menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(MENU_MIN_WIDTH))
            .py(px(MENU_PAD_Y))
            .rounded(px(MENU_RADIUS))
            .border_1()
            .border_color(look.color(TokenKey::Line))
            .bg(look.color(TokenKey::Surface))
            .shadow(vec![BoxShadow {
                color: Hsla {
                    h: 0.0,
                    s: 0.0,
                    l: 0.0,
                    a: 0.4,
                },
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .font_family(SYSTEM_FONT)
            .text_size(px(MENU_TEXT))
            .line_height(px(MENU_TEXT * LINE_NORMAL)),
    )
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
    use gpui::size;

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
    fn nearest_corner_is_the_pointers_quarter() {
        let v = size(px(1000.0), px(600.0));
        let at = |x, y| nearest_corner(point(px(x), px(y)), v);
        assert_eq!(at(10.0, 10.0), Corner::TopLeft);
        assert_eq!(at(990.0, 10.0), Corner::TopRight);
        assert_eq!(at(10.0, 590.0), Corner::BottomLeft);
        assert_eq!(at(500.0, 300.0), Corner::BottomRight);
    }

    #[test]
    fn filters_dim_like_css() {
        let white = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let dim = Rgba::from(filtered(white, Filter::SLEEPY));
        assert!((dim.r - 0.85).abs() < 1e-3 && (dim.b - 0.85).abs() < 1e-3);
        let same = Rgba::from(filtered(white, Filter::NONE));
        assert!((same.g - 1.0).abs() < 1e-3);
    }

    #[test]
    fn local_hour_is_an_hour() {
        assert!(local_hour() < 24);
    }
}
