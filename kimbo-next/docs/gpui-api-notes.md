# GPUI 0.3.0 API notes

Checked against the vendored sources on 2026-12-13. Paths are relative to
`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`. Abbreviations:
`G` = `gpui-0.3.0/src`, `M` = `gpui_platform_macos-0.3.0/src`,
`A` = `gpui_platform_apple-0.3.0/src`, `P` = `gpui_platform-0.3.0/src`.
Line numbers are for 0.3.0 only; re-check them after any upgrade.

Kill-switch result: **pass**. `set_native_titlebar_visibility`,
`start_window_move` and `titlebar_double_click` all exist and have real macOS
implementations.

## Crate layout and toolchain

- `gpui` 0.3.0 has **no platform backend**. Windows need the separate crate
  `gpui_platform = "=0.3.0"`; `gpui_platform::application()` (`P/gpui_platform.rs:16`)
  returns `gpui::Application` on `MacPlatform`.
- `gpui_platform` must have feature `font-kit`, or `MacPlatform` falls back to
  `NoopTextSystem` and draws no text (`M/platform.rs:223-233`, logs a warning).
- Test support feature is named `test-support` on both `gpui` and
  `gpui_platform` (`gpui_platform/test-support` turns on
  `gpui_platform_macos/test-support` and `gpui_platform_apple/test-support`).
- gpui 0.3.0 needs Rust 1.100 (`gpui-macros` uses `str::trim_prefix`; 1.99.1
  fails with E0658). Pinned in `kimbo-next/rust-toolchain.toml` and the CI job.
- `gpui` does not re-export `raw_window_handle`; add `raw-window-handle = "0.6"`
  (the version gpui uses) to call the trait methods.
- `gpui::prelude::*` brings `Styled`, `ParentElement`, `InteractiveElement`,
  `AppContext as _`, `TaskExt as _` (`G/prelude.rs:5`). `Task::detach_and_log_err`
  needs `TaskExt` in scope.

## Opening a window

| Item | Location | Signature | Note |
|---|---|---|---|
| `Application::run` | `G/app.rs:317` | `pub fn run<F>(self, on_finish_launching: F) where F: 'static + FnOnce(&mut App)` | Blocks for the app's life on macOS. |
| `App::open_window` | `G/app.rs:1768` | `pub fn open_window<V: 'static + Render>(&mut self, options: WindowOptions, build_root_view: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static) -> Task<anyhow::Result<WindowHandle<V>>>` | **Async in 0.3.0.** The sync `open_window_sync` is `pub(crate)`. So `kimbo_next::open_main_window` returns the `Task`. |
| `App::windows` | `G/app.rs:1714` | `pub fn windows(&self) -> Vec<AnyWindowHandle>` | |
| `AnyWindowHandle::update` | `G/window.rs:8580` | `pub fn update<C, R>(self, cx: &mut C, update: impl FnOnce(AnyView, &mut Window, &mut App) -> R) -> Result<R>` | `AnyView::entity_type()` gives the root view's `TypeId`. |
| `AnyWindowHandle::downcast` | `G/window.rs:8565` | `pub fn downcast<T: 'static>(&self) -> Option<WindowHandle<T>>` | |

## Title bar and window options

| Item | Location | Signature | Note |
|---|---|---|---|
| `TitlebarOptions` | `G/platform.rs:3053` | `pub struct TitlebarOptions { pub title: Option<SharedString>, pub appears_transparent: bool, pub traffic_light_position: Option<Point<Pixels>> }` | `#[derive(Debug, Default)]`. `appears_transparent` adds `NSWindowStyleMask::FullSizeContentView` (`M/window.rs:1064`). |
| `WindowOptions` | `G/platform.rs:2829` | struct; fields used here: `window_bounds: Option<WindowBounds>`, `titlebar: Option<TitlebarOptions>`, `window_background: WindowBackgroundAppearance`, `app_owns_titlebar_drag: bool`, `is_movable`, `is_resizable`, `is_minimizable`, `window_min_size` | `Default` at `G/platform.rs:3020`: titlebar `Some` (opaque), `app_owns_titlebar_drag: false`, `is_movable: true`. |
| `WindowOptions::app_owns_titlebar_drag` | `G/platform.rs:2863` | `pub app_owns_titlebar_drag: bool` | Exists under this exact name. macOS only. When `true`, the whole content view is claimed as app-owned titlebar content (`M/window.rs:4016`), so AppKit neither drags from the titlebar nor delays clicks to disambiguate double-clicks (macOS 27 delay). The app must then drag via `start_window_move`. |
| `WindowBackgroundAppearance` | `G/platform.rs:3127` | `enum { Opaque (default), Transparent, Blurred, MicaBackdrop, MicaAltBackdrop }` | |
| `Window::set_native_titlebar_visibility` | `G/window.rs:3750` | `#[cfg(target_os = "macos")] pub fn set_native_titlebar_visibility(&self, visible: bool)` | macOS impl `M/window.rs:1751` hides the titlebar container view that holds the traffic lights (`M/window.rs:786`). Re-applied whenever traffic lights are repositioned (`M/window.rs:723`). Test platform: trait default no-op (`G/platform.rs:1445`). |
| `Window::set_traffic_light_position` | `G/window.rs:3744` | `#[cfg(target_os = "macos")] pub fn set_traffic_light_position(&self, position: Point<Pixels>)` | |
| `Window::set_background_appearance` | `G/window.rs:3760` | `pub fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance)` | Test window: no-op. |
| `Window::set_window_title` | `G/window.rs:3737` | `pub fn set_window_title(&mut self, title: &str)` | Test window records it (`VisualTestContext::window_title`). |

## Window controls and dragging

| Item | Location | Signature | Note |
|---|---|---|---|
| `WindowControlArea` | `G/window.rs:767` | `pub enum WindowControlArea { Drag, Close, Max, Min }` | |
| `InteractiveElement::window_control_area` | `G/elements/div.rs:1303` | `fn window_control_area(mut self, area: WindowControlArea) -> Self` | Imperative form `Interactivity::window_control_area` at `G/elements/div.rs:772`. **No effect on macOS**: `MacWindow::on_hit_test_window_control` is empty (`M/window.rs:2189`). It is a Windows (and CSD) hit-test hint only. On macOS, drag with `start_window_move` from a mouse-down handler. |
| `Window::start_window_move` | `G/window.rs:3696` | `pub fn start_window_move(&self)` | macOS (`M/window.rs:2460`): `performWindowDragWithEvent:` with `NSApp.currentEvent`, so call it synchronously inside a mouse-down handler. Ignored in simple fullscreen. |
| `Window::titlebar_double_click` | `G/window.rs:7967` | `pub fn titlebar_double_click(&self)` | macOS (`M/window.rs:2393`) reads `AppleActionOnDoubleClick` (None, Minimize, Maximize, Fill, default zoom) and respects `is_resizable`/`is_minimizable`. Runs on a spawned foreground task. |
| `Window::minimize_window` | `G/window.rs:7670` | `pub fn minimize_window(&self)` | Name is `minimize_window`, not `minimize`. |
| `Window::zoom_window` | `G/window.rs:3683` | `pub fn zoom_window(&self)` | macOS: deferred to a foreground task. |
| `Window::toggle_fullscreen` | `G/window.rs:7675` | `pub fn toggle_fullscreen(&self)` | macOS: deferred. `Window::is_fullscreen` at `G/window.rs:3587`. |
| `Window::is_maximized` | `G/window.rs:3136` | `pub fn is_maximized(&self) -> bool` | |
| `InteractiveElement::on_mouse_down` | `G/elements/div.rs:892` | `fn on_mouse_down(self, button: MouseButton, listener: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self` | `MouseDownEvent` (`G/interactive.rs:148`) has `button`, `position`, `modifiers`, `click_count`, `first_mouse`. Use `click_count == 2` for the double-click path. |

## Activation

| Item | Location | Signature | Note |
|---|---|---|---|
| `Context::observe_window_activation` | `G/app/context.rs:410` | `pub fn observe_window_activation(&self, window: &mut Window, callback: impl FnMut(&mut T, &mut Window, &mut Context<T>) + 'static) -> Subscription` | Keep the `Subscription` or it drops. |
| `Window::is_window_active` | `G/window.rs:3663` | `pub fn is_window_active(&self) -> bool` | |
| `Window::activate_window` | `G/window.rs:7660` | `pub fn activate_window(&self)` | In tests this calls `TestPlatform::set_active_window`, which fires activation observers on a spawned task (run `run_until_parked`). |
| `VisualTestContext::deactivate_window` | `G/app/test_context.rs:1114` | `pub fn deactivate_window(&mut self)` | Fires deactivation observers. |

## Raw window handle (Task 5)

- `impl HasWindowHandle for Window` at `G/window.rs:8607` (and `HasDisplayHandle`
  just below), `raw-window-handle` 0.6.
- macOS impl `M/window.rs:2662`: `RawWindowHandle::AppKit(AppKitWindowHandle::new(native_view))`,
  so `ns_view` is the content `NSView`; get the `NSWindow` with `[view window]`.
- Test window returns `Err(HandleError::NotSupported)` (`G/platform/test/window.rs:77`),
  so vibrancy code must tolerate the error in tests.

## Tests: test platform (`TestAppContext`)

- `#[gpui::test]` from `gpui-macros`. Supports `async fn t(cx: &mut TestAppContext)`
  and sync forms, seeds via `seed = n` / `iterations = n` / `SEED` env. Needs
  `gpui` with `test-support` (dev-dependency).
- `TestAppContext` (`G/app/test_context.rs:35`): `update`, `read`, `windows()`
  (`:573`), `run_until_parked`, `add_window` (`:298`), `add_window_view`
  (`:366`) returning `(Entity<V>, &mut VisualTestContext)`.
- `VisualTestContext` (`G/app/test_context.rs:887`): `from_window(window, &cx)`
  (`:906`), `update(|window, cx| ..)`, `simulate_mouse_down` (`:981`),
  `simulate_click` (`:1012`), `simulate_event`, `debug_bounds(selector)` (debug
  builds only), `deactivate_window` (`:1114`), `window_title()`.
- Test windows default to **scale factor 2.0** (`G/platform/test/window.rs:166`).
- **What the test window records for window controls (answer to (b)):**
  - `start_window_move`: `unimplemented!()` (`G/platform/test/window.rs:752`). It
    **panics**; nothing is recorded.
  - `minimize` / `zoom`: `unimplemented!()` (`:573`, `:577`). Panic.
  - `show_window_menu`: `unimplemented!()` (`:748`).
  - `titlebar_double_click`, `set_native_titlebar_visibility`,
    `set_traffic_light_position`: not overridden, trait default no-ops
    (`G/platform.rs:1443-1447`). Nothing recorded.
  - `toggle_fullscreen`: flips a flag, readable via `Window::is_fullscreen`.
  - So "no window move started" can only be asserted as "did not panic", and a
    positive "move started" test would panic. To assert on these calls, Kimbo
    needs its own seam (for example a `WindowChrome` trait with a real impl
    calling `Window::*` and a recording impl in tests). Planning item for Task 3.

## Tests: real Metal pixels (answer to (c), Task 4)

Works, verified with a throwaway probe test on this machine under the normal
libtest harness (not committed):

```rust
let text_system = Arc::new(gpui_platform_apple::AppleTextSystem::new());
let mut cx = gpui::HeadlessAppContext::with_platform(
    text_system,
    Arc::new(()),
    gpui_platform::current_headless_renderer,
);
let handle = cx.open_window(size(px(100.), px(50.)), |_, cx| cx.new(|_| View)).unwrap();
cx.run_until_parked();
let img: image::RgbaImage = cx.capture_screenshot(*handle).unwrap();
// 200x100 at scale 2.0; pixels matched the drawn colours exactly.
```

- `HeadlessAppContext` (`G/app/headless_app_context.rs:38`), `with_platform`
  (`:65`): `(Arc<dyn PlatformTextSystem>, Arc<dyn AssetSource>, impl Fn() -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> + 'static)`.
  Uses `TestPlatform` plus a real `MetalHeadlessRenderer` per window.
- `HeadlessAppContext::open_window` (`:104`) uses fixed options (origin 0,0,
  `show: false`). To open with `main_window_options`, call
  `cx.update(|cx| open_main_window(cx))` and `run_until_parked()` instead.
- `HeadlessAppContext::capture_screenshot` (`:177`):
  `pub fn capture_screenshot(&mut self, window: AnyWindowHandle) -> Result<RgbaImage>`;
  renders the last rendered frame's scene via `Window::render_to_image`
  (`G/window.rs:3554`, `cfg(test-support)`). Scale 2.0 comes from the test
  window default; `simulate_window_scale_factor_change` exists to change it.
- `gpui_platform::current_headless_renderer` (`P/gpui_platform.rs:109`), needs
  `gpui_platform/test-support`. Returns `MetalHeadlessRenderer::new()`
  (`A/metal_renderer.rs:1692`).
- Text system: `gpui_platform::current_platform(true).text_system()` **cannot**
  be used in a libtest test: it builds `MacPlatform`, which panics "Mac platform
  not created on main thread" (`M/platform.rs:220`). Use
  `gpui_platform_apple::AppleTextSystem::new()` instead, which needs dev-dep
  `gpui_platform_apple = "=0.3.0"` (its `font-kit` feature is unified on by
  `gpui_platform/font-kit`).
- Caveat: this renders the GPUI scene to an offscreen texture. It does not
  include anything AppKit draws (native traffic lights, vibrancy, window
  corner mask, shadow).
- Alternative with a real `NSWindow`: `VisualTestAppContext`
  (`G/app/visual_test_context.rs:21`, `new(platform)` at `:45`,
  `capture_screenshot` at `:385`) wraps a real `MacPlatform`, places windows
  off-screen at about (-10000, -10000) and reads back via the window's Metal
  renderer (`M/window.rs:2602`, needs `gpui_platform/test-support`). Because
  `MacPlatform` must be created on the main thread, such tests need a test
  target with `harness = false`. Also renders only GPUI's scene. For pixels
  including AppKit chrome, the route is a real window plus
  `CGWindowListCreateImage`/ScreenCaptureKit (needs Screen Recording
  permission), not covered by gpui.

## Title bar (Task 3)

| Item | Location | Signature | Note |
|---|---|---|---|
| `PathBuilder::stroke` | `G/path_builder.rs:126` | `pub fn stroke(width: Pixels) -> Self` | Default caps are `LineCap::Butt`. For round caps use `.with_style(PathStyle::Stroke(StrokeOptions { line_width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }))`. `StrokeOptions`, `LineCap`, `LineJoin`, `FillRule` are re-exported from `gpui`. |
| `PathBuilder::add_polygon` | `G/path_builder.rs:230` | `pub fn add_polygon(&mut self, points: &[Point<Pixels>], closed: bool)` | Used for the filled zoom triangles (`PathBuilder::fill()`, even-odd by default). |
| `Path` | `G/path_builder.rs:387` | `pub struct Path` | **Not generic** in 0.3.0 (older docs show `Path<Pixels>`). `build()` returns `anyhow::Result<Path>`. Coordinates are window logical pixels. |
| `Window::paint_path` | `G/window.rs:5605` | `pub fn paint_path(&mut self, path: Path, color: impl Into<Background>)` | Multiplies by `element_opacity()`, so a parent div's `.opacity(x)` fades canvas-drawn paths. |
| `canvas` | `G/elements/canvas.rs:10` | `pub fn canvas<T>(prepaint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> T, paint: impl FnOnce(Bounds<Pixels>, T, &mut Window, &mut App)) -> Canvas<T>` | Give it `.size_full()`. |
| `Window::dispatch_action` | `G/window.rs:3208` | `pub fn dispatch_action(&mut self, action: Box<dyn Action>, cx: &mut App)` | **Deferred** (`cx.defer`). Dispatches from the focused node, or the root node when nothing is focused. Tests need a `run_until_parked` (the `simulate_*` helpers do it). |
| `App::on_action` (global) | `G/app.rs:3014` | `pub fn on_action<A: Action>(&mut self, listener: impl Fn(&A, &mut Self))` | Bubble phase only, so it never sees an action a window handler already handled. Not usable as a test spy. |
| `ClickEvent::click_count` | `G/interactive.rs:424` | `pub fn click_count(&self) -> usize` | For mouse clicks it is the **mouse-up** event's `click_count`. |
| `InteractiveElement::on_hover` | `G/elements/div.rs:1707` | `fn on_hover(self, listener: impl Fn(&bool, &mut Window, &mut App)) -> Self` | Needs `.id(..)`. Fires on enter and leave. |
| `Bounds::contains` | `G/geometry.rs:1500` | `pub fn contains(&self, point: &Point<T>) -> bool` | Right and bottom edges exclusive. |
| `BackgroundExecutor::now` | `G/executor.rs:192` | `pub fn now(&self) -> Instant` | `gpui_scheduler::Instant` is `web_time::Instant`, which is `std::time::Instant` on macOS, so a `std::time::Instant` field can store it. Test clock; `TestAppContext::executor().advance_clock(d)` moves it. |
| `Window::request_animation_frame` | `G/window.rs:3389` | `pub fn request_animation_frame(&self)` | Notifies the current view next frame. Call from `render` while a transition runs. |
| `AnimationExt::with_animation` | `G/elements/animation.rs:98` | `fn with_animation(self, id, Animation, animator: impl Fn(Self, f32) -> Self)` | State is keyed by element id and starts on first render; no built-in retarget from the current value. Kimbo uses a small `Fade` struct on the executor clock instead (title bar), so a hover that ends mid-fade reverses from where it is. Spring animations (`SpringAnimationElement`) do retarget but have no fixed duration. |
| `cx.bind_keys` / `KeyBinding::new` | `G/app.rs:2995`, `G/keymap/binding.rs:35` | `KeyBinding::new("cmd-shift-t", Action, None)` | `VisualTestContext::simulate_keystrokes("cmd-shift-t")` drives it in tests. |
| `actions!` | `G/action.rs:24` | `actions!(namespace, [A, B])` | Doc comments on each name are allowed. |

Test platform behaviour found in Task 3:

- `VisualTestContext::simulate_click` always sends `click_count: 1`. For a
  double-click send `MouseDownEvent`/`MouseUpEvent` pairs with counts 1 then 2
  via `simulate_event`.
- A window opened in a test is not treated as active until
  `window.activate_window()` plus `run_until_parked`. Activating a second
  window deactivates the first (observers fire on both).
- Window-control calls go through Kimbo's seam `kimbo_next::WindowControls`
  (gpui global; `Native` when absent, `Recording` in tests) because of the
  test-window panics listed above.
- Calling `set_native_titlebar_visibility(false)` inside the `open_window`
  build closure works: the platform window exists by then.

## Pixel tests and fullscreen (Task 4)

Used by `tests/pixels.rs` and `tests/support/`.

| Item | Location | Signature | Note |
|---|---|---|---|
| `HeadlessAppContext::simulate_window_scale_factor_change` | `G/app/headless_app_context.rs:134` | `pub fn simulate_window_scale_factor_change(&mut self, window: AnyWindowHandle, scale_factor: f32)` | Calls the test window's `simulate_resize` with its stored bounds. `TestWindow::simulate_resize` itself is not reachable from a `HeadlessAppContext` (`test_window` is `pub(crate)`). |
| `Window::resize` | `G/window.rs:3582` | `pub fn resize(&mut self, size: Size<Pixels>)` | On the test window it only stores the bounds (no layout). Headless resize recipe: `window.resize(size)`, then `simulate_window_scale_factor_change(window, same_scale)` fires the resize callback, so `viewport_size()` and layout follow. On a real `MacWindow` it resizes the content and AppKit relayouts. |
| `Window::render_to_image` | `G/window.rs:3554` | `pub fn render_to_image(&self) -> anyhow::Result<image::RgbaImage>` | `cfg(test-support)`. Works on a **real** `MacWindow` too (`M/window.rs:2602`), rendering the last frame offscreen with the window's own Metal renderer. Renders the last drawn scene: `window.refresh()` and let a frame pass first. |
| `Window::refresh` | `G/window.rs:3031` | `pub fn refresh(&mut self)` | Marks the window dirty. In test mode (`HeadlessAppContext`) dirty windows are drawn on effect flush (`G/app.rs:2437`), so `refresh` + `run_until_parked` gives a fresh frame. |
| `MetalRenderer::new_headless` | `A/metal_renderer.rs:220` | | Created with `opaque = true`. |

Capture colour model (headless, `A/metal_renderer.rs`):

- Target `BGRA8Unorm` (not `_sRGB`): values are the sRGB-encoded bytes,
  no linear conversion. Verified: `#141414` reads back as 20, 20, 20.
- Headless clear colour is opaque black (alpha 1, `draw_primitives_to_texture`
  :718). `WindowBackgroundAppearance::Transparent` never reaches the headless
  renderer, so captured alpha is 255 and RGB is already composited.
  A real transparent window clears to (0, 0, 0, 0) instead.
- Blending is straight source-over (`SourceAlpha`, `OneMinusSourceAlpha`,
  :1386), not premultiplied.

`HeadlessAppContext` and Kimbo's async window open: `open_main_window` returns
a `Task`; hold it (dropping it cancels the open), `run_until_parked()`, then
find the new handle in `cx.windows()`. Activation is the test platform's: one
active window at a time, activating one deactivates the other.

Real-window tests (fullscreen):

- `MacPlatform` must be created on the main thread, so the test target uses
  `harness = false` and runs `gpui_platform::application().run(..)` in
  `main`. End it with `std::process::exit(code)` from a foreground task; a
  watchdog thread exits with a failure after a timeout.
- `AsyncApp` (`cx.spawn(async move |cx: &mut AsyncApp| ..)`): `WindowHandle::update(cx, ..)`
  works with it; wait with `cx.background_executor().timer(d).await`.
- `Window::toggle_fullscreen` is deferred; `Window::is_fullscreen` reads the
  `FullScreen` style mask, which flips at the start of AppKit's animation.
  Wait for `window.bounds()` to stop changing before checking anything.
- `Window` has an inherent `window_handle()` (gpui's handle), so call the
  raw one as `raw_window_handle::HasWindowHandle::window_handle(window)`.
- objc2 0.6 and objc2-app-kit 0.3.2 (`default-features = false`, features
  `std NSButton NSControl NSResponder NSView NSWindow`) are the versions
  `gpui_platform_macos` already uses; adding them as dev-deps adds no crates.
- Fullscreen and AppKit's own traffic lights (macOS 27.0): after
  `set_native_titlebar_visibility(false)`, a full enter/exit round trip and a
  live resize leave the close, minimize and zoom buttons hidden. gpui
  re-applies the hidden state on `windowDidExitFullScreen:` and
  `windowDidResize:` through `move_traffic_light` (`M/window.rs:722`,
  :3402, :3443) whenever `native_titlebar_visible` is false. An experiment
  that hid the container directly (without gpui's flag) also survived the
  round trip, so AppKit itself did not re-show it on this macOS. No
  workaround in `window.rs` is needed.

## Vibrancy and opacity (Task 5)

- Raw handle route works in 0.3.0: `HasWindowHandle for Window` gives
  `RawWindowHandle::AppKit` whose `ns_view` is gpui's own `GPUIView`
  (`M/window.rs:2662`), not the window's content view. Its backing layer is
  the renderer's `CAMetalLayer` (`make_backing_layer`, `M/window.rs:3664`).
  `GPUIView` is a subview of the NSWindow's `contentView` (`M/window.rs:1288`).
- So `window_vibrancy::apply_vibrancy(window, ..)` straight on gpui's handle
  would add the `NSVisualEffectView` as a subview of `GPUIView`, i.e. a
  sublayer drawn **above** the Metal content. Kimbo builds its own
  `AppKitWindowHandle` for `GPUIView.superview` (the content view) and passes
  that, so the effect view lands at the bottom of the content view's
  subviews, behind gpui. gpui's own `Blurred` view goes to the same place
  (`M/window.rs:1982-1995`); gpui's embedded native views go
  `Below relativeTo: gpui_view` (`M/window/native_views.rs:285`).
- `window_vibrancy::clear_vibrancy` removes one tagged view
  (`viewWithTag`, tag 91376254) per call; loop until it returns `false`.
- `raw-window-handle` 0.6 without its `std` feature: `HandleError` does not
  implement `std::error::Error`, so `anyhow::Context` does not apply; map it.
- `WindowBackgroundAppearance::Transparent` on macOS
  (`M/window.rs:1958`): `NSWindow.opaque = NO`, background colour alpha
  0.0001, renderer `update_transparency(true)`, so the `CAMetalLayer` is
  `opaque = NO` and every frame clears to (0, 0, 0, 0)
  (`A/metal_renderer.rs:718`). The window renderer's `render_to_image` uses
  the same `render_frame` path and clear as a presented frame, so its alpha
  is the alpha the window server composites. The headless renderer differs
  (opaque black clear), see Task 4.
- Activation on a real window: `Window::activate_window` is
  `makeKeyAndOrderFront` on a foreground task; `is_window_active` follows
  `windowDidBecomeKey`/`windowDidResignKey`. Activating a second window
  deactivates the first, so refocus can be tested without keystrokes.
- `NSWindow.appearance` is on the `NSAppearanceCustomization` trait in
  objc2-app-kit 0.3.2 (feature `NSAppearance`).
- Dependencies: `window-vibrancy` 0.8.1 uses objc2 0.6.5 / objc2-app-kit
  0.3.2 / objc2-foundation 0.3.2, the same tree gpui uses; it adds one
  package to `Cargo.lock` (itself). The objc2 0.5 tree already in the lock
  comes from elsewhere in gpui's graph, not from this.

## Menus and quitting (final review fixes)

| Item | Location | Signature | Note |
|---|---|---|---|
| `App::set_menus` | `G/app.rs:3164` | `pub fn set_menus(&self, menus: impl IntoIterator<Item = Menu>)` | Replaces the menu bar. On macOS a top-level menu named exactly `"Window"` becomes AppKit's Windows menu (`setWindowsMenu:`, `M/platform.rs:299-302`). |
| `App::get_menus` | `G/app.rs:3170` | `pub fn get_menus(&self) -> Option<Vec<OwnedMenu>>` | The test platform keeps what `set_menus` got (`G/platform/test/platform.rs:756-762`), so tests can read the menu bar. |
| `Menu` / `MenuItem` | `G/platform/app_menu.rs` | `Menu::new(name).items([..])`, `MenuItem::action(name, action)`, `MenuItem::separator()` | |
| Menu shortcuts | `M/platform.rs:327-400` | | gpui has no per-item accelerator argument. It looks up the action's first key binding in the keymap (`bindings_for_action`) when it builds each `NSMenuItem`. So `cx.bind_keys` before `set_menus` is what puts ⌘Q, ⌘W and so on onto the items. |
| Menu clicks | `G/platform/app_menu.rs:340-357` | | A menu click calls `App::dispatch_action(action)` (active window, else global listeners). Items are validated with `App::is_action_available`. Neither can be clicked on the test platform (`on_app_menu_action` is a no-op there), so tests call `App::dispatch_action` themselves. Call it from `TestAppContext::update`, not from inside `VisualTestContext::update`: there the window is already borrowed and `App` silently skips it. |
| `Application::with_quit_mode` | `G/app.rs:296` | `pub fn with_quit_mode(self, mode: QuitMode) -> Self` | Builder on `Application`. `App::set_quit_mode` (`G/app.rs:2358`) also exists. `QuitMode::Default` is `Explicit` on macOS (`G/app.rs:531`, checked at `:3584`). Kimbo uses `LastWindowClosed` through `kimbo_next::application()`. There is no getter, and the test platform's `quit` is a no-op, so the quit mode is tested in a real app (`tests/lifecycle.rs`). |
| `App::on_app_quit` | `G/app.rs:3107` | `pub fn on_app_quit<Fut>(&self, f: impl FnMut(&mut App) -> Fut + 'static) -> Subscription` | Runs from `applicationWillTerminate:` on macOS (`App::shutdown`), so it only fires on a real `NSApp terminate:`. |
| `App::quit` | `G/app.rs:1456` | `pub fn quit(&self)` | macOS: `NSApp terminate:` on the main queue. |

## Terminal view (spike 1b, Task 5)

| Item | Location | Signature | Note |
|---|---|---|---|
| `Element` | `G/element.rs` | `type RequestLayoutState; type PrepaintState; fn id; fn source_location; fn request_layout; fn prepaint; fn paint` | `IntoElement` has a blanket impl for every `Element` (`G/element.rs:146`), so a custom element must not implement it itself (E0119). `PrepaintState` is part of the public trait, so it must be a `pub` type (a `pub(crate)` one is E0446); its fields can stay crate-private. |
| `WindowTextSystem::shape_line` | `G/text_system.rs:784` | `pub fn shape_line(&self, text: SharedString, font_size: Pixels, runs: &[TextRun], force_width: Option<Pixels>) -> ShapedLine` | No `\n` in `text`. The runs' `len` must add up to `text.len()` (bytes). `force_width` puts every base glyph on a multiple of that width and leaves combining marks on their base (`apply_force_width_to_layout`, `G/text_system/line_layout.rs:958`): the terminal grid for narrow runs. |
| `ShapedLine::paint` | `G/text_system/line.rs:107` | `pub fn paint(&self, origin: Point<Pixels>, line_height: Pixels, align: TextAlign, align_width: Option<Pixels>, window: &mut Window, cx: &mut App) -> Result<()>` | Draws underline and strikethrough from the `TextRun`. A `ShapedLine` holds an `Arc` of its layout, so keeping one across frames (the row cache) is cheap and safe. |
| `TextSystem::all_font_names` | `G/text_system.rs:293` | `pub fn all_font_names(&self) -> Vec<String>` | Used to fall back to Menlo when the configured family is missing. |
| `TextSystem::advance` | `G/text_system.rs:406` | `pub fn advance(&self, font_id: FontId, font_size: Pixels, ch: char) -> Result<Size<Pixels>>` | Cell width is the advance of `M`. `resolve_font` (`:354`) gives the `FontId`. |
| `FontFeatures::disable_ligatures` | `G/text_system/font_features.rs:21` | `pub fn disable_ligatures() -> Self` | A ligature would join cells. |
| `Window::with_content_mask` | `G/window.rs:4972` | `pub fn with_content_mask<R>(&mut self, mask: Option<ContentMask<Pixels>>, f: impl FnOnce(&mut Self) -> R) -> R` | Clips a wide glyph to its two cells and the block cursor's glyph to its cell. |

- `kimbo_config::FontConfig` lives at `kimbo_config::config::FontConfig` (not
  re-exported at the crate root).
- Waking a view from another thread: the pane's waker (reader thread) only
  `try_send`s on a bounded `async_channel` of 1; a task from `cx.spawn` on
  the view awaits the receiver and calls `cx.notify()`. `notify` on a child
  view redraws the window that shows it. In the real app this is all it
  takes.
- **Test scheduler and real threads.** In `#[gpui::test]` (`TestAppContext`),
  a foreground task woken from a thread the scheduler does not own (the
  pane's reader) records "Detected activity on thread ... Your test is not
  deterministic" and fails the test at its end
  (`gpui_scheduler-0.3.0/src/test_scheduler.rs:565`). Any test that opens a
  window with a live pane must call `cx.executor().allow_parking()` first
  (it sets `parking_allowed_once`, which skips that check).
  `HeadlessAppContext` (pixel tests) does not need it: poll with
  `run_until_parked` plus a short sleep until the engine shows the output.
- In the headless pixel tests a frame drawn from the waker alone (no
  `window.refresh()`) does happen: `run_until_parked` runs the woken task,
  `cx.notify()` marks the window dirty and the effect flush draws it.
- `TestAppContext::on_quit` callbacks do **not** run at the end of a
  `#[gpui::test]`: the macro's teardown calls `App::quit` through
  `cx.update`, not `TestAppContext::quit` (`gpui-macros-0.3.0/src/test.rs:173`).
  To clean up after a test, store a guard in a gpui global (dropped with the
  app) or keep it as a local in the test function.

## Viewport, resize and the hold timer (spike 1b, Task 6)

| Item | Location | Signature | Note |
|---|---|---|---|
| `ScrollEvent` | `G/interactive.rs:522` | `pub struct ScrollEvent { pub position, pub delta: ScrollDelta, pub modifiers, pub touch_phase: TouchPhase, pub source: ScrollSource }` | Renamed in 0.3.0: `ScrollWheelEvent` is now a deprecated alias (`:542`). `#[derive(Default)]`. |
| `ScrollDelta` | `G/interactive.rs:575` | `enum { Pixels(Point<Pixels>), Lines(Point<f32>) }` | Positive `y` moves content down, towards the top (div scrolling adds it to `scroll_offset.y`, `G/elements/div.rs:3503`), so it scrolls a terminal back into history. `pixel_delta(line_height)` converts lines to pixels. |
| `Window::on_mouse_event` | `G/window.rs:6443` | `pub fn on_mouse_event<Event: MouseEvent>(&mut self, listener: impl FnMut(&Event, DispatchPhase, &mut Window, &mut App) + 'static)` | Paint phase only (`debug_assert_paint`). A custom element registers its wheel handler here, checks `DispatchPhase::Bubble` and its own bounds, and may `cx.stop_propagation()`. |
| `BackgroundExecutor::timer` | `G/executor.rs:200` | `pub fn timer(&self, duration: Duration) -> Task<()>` | Used for the resize debounce and the hold timer, spawned with `cx.spawn` on the view; replacing the stored `Task` cancels the old one. |
| `BackgroundExecutor::advance_clock` | `G/executor.rs:215` | `pub fn advance_clock(&self, duration: Duration)` | test-support. `HeadlessAppContext::background_executor` is a pub field, so pixel tests call it directly. |

- **Timers in tests run on a virtual clock.** Under the test dispatcher
  (`TestAppContext` and `HeadlessAppContext`), `run_until_parked` only runs
  timers whose deadline has passed on the test clock; it never moves the
  clock (`gpui_scheduler-0.3.0/src/test_scheduler.rs`, `step_filtered`).
  So a timer fires in a test only after `advance_clock`. Kimbo relies on
  this: windows in tests keep their pane's launch size unless the test
  advances the clock past `RESIZE_DEBOUNCE`, and the hold test drives the
  1 s timer with `advance_clock`. `BackgroundExecutor::now` reads the same
  clock, so deadlines compare against it, never `std::time::Instant::now`.
- The element's `prepaint` gets `&mut App`; `Entity::update` hands the
  view a `Context<Self>`, so `prepare_frame` can spawn the debounce and
  hold tasks while drawing.
- `VisualTestContext::simulate_resize(size)` (`G/app/test_context.rs:1045`)
  relayouts a `TestAppContext` window at the new size; with
  `vcx.executor().advance_clock(..)` it drives the resize debounce in
  `tests/term_view.rs`. Kimbo fits a new window's pane on its first frame
  (no debounce), so tests that need a fixed grid set
  `TerminalLaunch::fit_to_window = false`.

## Keyboard, paste and mouse input (spike 1b, Task 7)

| Item | Location | Signature | Note |
|---|---|---|---|
| `KeyDownEvent` | `G/interactive.rs:25` | `pub struct KeyDownEvent { pub keystroke: Keystroke, pub is_held: bool, pub prefer_character_input: bool }` | `is_held` is an auto-repeat. There is no key-up for terminal use yet. |
| `Keystroke` | `G/platform/keystroke.rs:18` | `pub struct Keystroke { pub modifiers: Modifiers, pub key: String, pub key_char: Option<String> }` | `key` is lowercase (`"a"` with `shift` for Shift+A) or a name: `space`, `tab`, `enter`, `backspace`, `escape`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, `f1`..`f35` (`M/events.rs:348`). `key_char` is the typed text; `None` with Control, Command or Function held. |
| macOS shifted symbols | `M/events.rs:476` | | For a non-letter with Shift, macOS gpui reports the layout's shifted character as `key` and clears `shift` (Shift+1 is key `"!"`, no shift). With Option held, `key` is still that character and `key_char` is the Option character (`"⁄"`), so Option as Meta sends ESC `!`. |
| `Modifiers` | `G/platform/keystroke.rs:492` | `control, alt, shift, platform, function` | No left or right Option: Kimbo's `OptionAsAlt::Left`/`Right` cannot tell the sides apart through gpui 0.3.0. |
| `Keystroke::parse` | `G/platform/keystroke.rs:118` | `pub fn parse(source: &'static str) -> Result<Self, InvalidKeystrokeError>` | Test syntax `alt-b->∫` sets `key_char`. `with_simulated_ime` (`:268`) fills `key_char` for plain keys only (not with Option), as `simulate_keystrokes` does. |
| Key dispatch order | `G/window.rs:7032` | | Bindings first: an action bound to the keystroke whose handler is on the focus path runs and stops the event; only then do key-down listeners run (capture, then bubble). So `cmd-v` bound in context `Terminal` reaches the paste action and never the terminal's key-down listener, and Control+C (no binding) reaches it. |
| `div().track_focus` / `key_context` / `on_key_down` / `on_action` | `G/elements/div.rs` | | The terminal view wraps its element in a focusable div with key context `Terminal`. Window-level actions on the root div (⌘W, ⌘Q) still fire: the root is on the focus path. |
| `App::read_from_clipboard` / `write_to_clipboard` | `G/app.rs:2088`, `:2122` | `-> Option<ClipboardItem>`; `ClipboardItem::text() -> Option<String>` (`G/platform.rs:3418`) | The test platform keeps the last written item, so tests paste through the real ⌘V path. |
| `Window::play_system_bell` | `G/window.rs:8017` | `pub fn play_system_bell(&self)` | macOS: `NSBeep()` (`M/window.rs:2597`). The test platform's window keeps the trait default, a no-op (`G/platform.rs:1532`), so tests cannot observe it. Kimbo plays it when the pane refuses typed or pasted input. |
| Keypad keys | `M/events.rs:348` | | gpui 0.3.0 does not mark keypad keys: keypad digits arrive as `"1"` and keypad Enter as `"enter"` (`NUMPAD_ENTER_KEY`). Application keypad mode (DECKPAM) therefore has no effect in Kimbo. |
| Mouse events in a custom element | `G/window.rs:6443` | `window.on_mouse_event::<MouseDownEvent / MouseUpEvent / MouseMoveEvent / ScrollEvent>` | Global listeners: they see events outside the element too, so a release or drag outside the grid is still seen. `MouseMoveEvent::pressed_button` gives the held button. `VisualTestContext::simulate_mouse_move/down/up/click` and `simulate_event(ScrollEvent)` drive them. |

## Tabs and hibernation (spike 1b, Task 8)

| Item | Location | Signature | Note |
|---|---|---|---|
| `EventEmitter` / `Context::emit` | `G/gpui.rs`, `G/app/context.rs:739` | `impl EventEmitter<E> for V {}`; `cx.emit(event)` | `TerminalView` emits `TerminalEvent` (output, engine events for the tab, exit) for its tab. Emitting is cheap and works while the view is not rendered. |
| `Context::subscribe_in` | `G/app/context.rs:336` | `fn subscribe_in(&mut self, emitter: &Entity<E>, window: &Window, f: impl FnMut(&mut T, &Entity<E>, &Evt, &mut Window, &mut Context<T>))` | The callback gets the `Window`, which closing a tab needs (the last tab closes the window through `perform`). Keep the returned `Subscription`: dropping it unsubscribes. |
| Views not rendered | | | A view entity that is not a child of the window's tree this frame gets no `render` or prepaint, but its tasks and subscriptions keep running. Hidden tabs rely on this: their pane wakes the view, which drains events and emits without `cx.notify()`. |
| `Task::detach` inside its own task | `G/executor.rs` | | Dropping a `Task` cancels it. When the hibernation timer decides to stop, `Tabs` takes the timer's own handle and `detach`es it rather than dropping it from inside its own poll, then the loop ends; this way the outcome does not depend on how a cancelled task finishes the poll it is in. |
| Mouse down propagation | `G/window.rs` | `cx.stop_propagation()` | Mouse listeners of every hit element run, topmost first (bubble). The tab strip lies over the title bar, whose press starts a window move, so a press on a tab label stops propagation. |
| Tab key bindings | `G/keymap/binding.rs` | `ctrl-tab`, `ctrl-shift-tab`, `cmd-1`..`cmd-9`, `cmd-t` | Bound with no context, handled on the root div: bindings run before the terminal's key-down listener, so the program never sees these keys. |

Not gpui, but it matters to tab tests: a pane's `command` runs as
`sh -l -c "COMMAND; exec sh -l"` (`crates/kimbo-terminal`), so a command
that exits hands the PTY to a login shell and the pane stays Running. A
test that needs the pane to end kills that outer shell (`kill -KILL $PPID`).

## Frames on a locked screen, and the bench harness (spike 1b, Task 9)

`M/` here is `gpui_platform_macos-0.3.0/src`.

| Item | Location | Signature | Note |
|---|---|---|---|
| Display link and occlusion | `M/window.rs:883`, `:3354` | `start_display_link` | gpui starts a window's display link only while `occlusionState()` contains `Visible`, and stops it when the window becomes occluded. With the screen locked every window is occluded, so the window gets no frame requests and draws nothing after its first frame. |
| Inactive window throttling | `G/window.rs:2192` (`on_request_frame`) | `minimum_frame_interval(...)` | A window that is not active is drawn at the inactive frame interval unless input is arriving fast. A locked screen also keeps the window from becoming active. |
| `Window::draw` | `G/window.rs:4186` | `pub fn draw(&mut self, cx: &mut App) -> ArenaClearNeeded` | Public: layout, prepaint and paint into the next scene, without presenting (`present` is private). Call it through `cx.update_window(any_handle, ...)` so the root view is not leased, then `ArenaClearNeeded::clear(cx)`. The bench's `--bench-draw <hz>` uses it to draw on a locked screen; the Metal present is skipped. |
