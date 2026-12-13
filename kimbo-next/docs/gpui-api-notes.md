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
