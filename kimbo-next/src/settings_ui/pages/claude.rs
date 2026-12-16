//! Claude Code: today's page. HUD, Branches & forks, Notifications and
//! Account, every row live.
//!
//! What Kimbo writes into Claude's own config (the rate-limit shim and the
//! notification hooks) is the crossover build's: there the rate-limit
//! switch installs or removes the shim, the notification switches keep
//! the hooks in step (today's `syncHookInstall`) and the hooks row shows
//! their state with Install, Reinstall or Uninstall. Every such write
//! runs through the crossover installer on the background executor. The
//! preview build writes nothing of Claude's: those controls are drawn
//! disabled with a line that says why.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, Context, Entity, FocusHandle, Focusable, Role, SharedString,
    Subscription, WeakEntity, Window,
};

use super::{PageBody, Row, Section};
use crate::claude::monitor::ClaudeMonitor;
use crate::look::metrics::DISABLED_OPACITY;
use crate::look::widgets::{button, switch, ButtonKind, Probe, Select, SelectEvent};
use crate::look::{self, text, TokenKey};
use crate::settings::model::{Settings, SplitTarget, Tri};
use crate::settings::{self};
use crate::settings_ui::SettingsView;

#[cfg(feature = "crossover")]
use crate::crossover::claude_install as shared;

pub const HUD_ENABLED: &str = "Show Claude HUD when claude is running";
pub const HUD_EXTENDED: &str = "Show extended fields";
pub const HUD_PLAN: &str = "Show subscription plan";
pub const RATE_LIMITS: &str = "Show Claude rate limits";
pub const AUTO_SPLIT: &str = "Open branches and forks automatically";
pub const SPLIT_TARGET: &str = "Open it in";
pub const NOTIFY_STOP: &str = "Notify on turn finished";
pub const NOTIFY_PERMISSION: &str = "Notify on permission needed";
pub const NOTIFY_SOUND: &str = "Play sound on macOS notification";
pub const HOOKS: &str = "Hooks install state";
pub const ACCOUNT: &str = "Account info";

const RATE_LIMITS_DESC: &str = "Replaces tokens/cost with 5h and weekly limit percentages. Installs a tiny shim into your Claude Code config.";
/// The preview's rate-limit row (new copy).
pub const PREVIEW_RATE_NOTE: &str = "Kimbo Next shows limits when Kimbo's rate-limit shim is installed. Turn it on in Kimbo's Settings.";
const HOOKS_DESC: &str = "Kimbo hooks into Claude Code's Stop and Notification events.";
/// The preview's hooks row: its status and its note (new copy).
pub const PREVIEW_HOOKS_STATUS: &str = "Not available in the preview";
pub const PREVIEW_HOOKS_NOTE: &str =
    "Claude notifications arrive in Kimbo Next when it replaces Kimbo.";

const REFRESH: &str = "Refresh";
const REFRESHING: &str = "Refreshing\u{2026}";
const REFRESHED: &str = "Refreshed \u{2713}";
const FAILED: &str = "Failed";
/// How long Refresh reads `Refreshed ✓` or `Failed` (today's 1.5 s).
pub const REFRESH_RESULT_FOR: Duration = Duration::from_millis(1500);
const BUTTON_HEIGHT: f32 = 32.0;
const STATUS_GAP: f32 = 10.0;

/// What the hooks row's status says.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(feature = "crossover"), allow(dead_code))]
enum Hooks {
    Installed,
    Partial(Vec<String>),
    NotInstalled,
    Unknown,
}

impl Hooks {
    fn label(&self) -> String {
        match self {
            Hooks::Installed => "Installed".into(),
            Hooks::Partial(missing) => format!("Partial (missing: {})", missing.join(", ")),
            Hooks::NotInstalled => "Not installed".into(),
            Hooks::Unknown => "Unknown".into(),
        }
    }

    /// Today's button for the state.
    fn action(&self) -> &'static str {
        match self {
            Hooks::Installed => "Uninstall",
            Hooks::Partial(_) => "Reinstall",
            Hooks::NotInstalled | Hooks::Unknown => "Install",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Refresh {
    Idle,
    Busy,
    Done,
    Failed,
}

struct State {
    hooks: Hooks,
    /// The hooks button's busy label while an install or removal runs.
    hooks_busy: Option<&'static str>,
    /// The installer job whose hooks state the row shows (crossover).
    #[cfg_attr(not(feature = "crossover"), allow(dead_code))]
    hooks_seq: u64,
    /// The rate-limit shim is being installed or removed.
    rate_busy: bool,
    refresh: Refresh,
    /// Bumped on every Refresh, so an older timer does not reset a newer
    /// press.
    refresh_generation: u64,
}

impl Default for State {
    fn default() -> Self {
        State {
            hooks: Hooks::Unknown,
            hooks_busy: None,
            hooks_seq: 0,
            rate_busy: false,
            refresh: Refresh::Idle,
            refresh_generation: 0,
        }
    }
}

type Shared = Rc<RefCell<State>>;

pub(super) struct Claude {
    target: Entity<Select>,
    focus: Vec<(&'static str, FocusHandle)>,
    state: Shared,
    _subscriptions: Vec<Subscription>,
}

fn target_options() -> Vec<(SharedString, SharedString)> {
    [
        ("vertical", "Split side by side"),
        ("horizontal", "Split above and below"),
        ("tab", "A new tab"),
    ]
    .iter()
    .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
    .collect()
}

/// Whether this build writes Claude's config (the crossover build).
fn writes_shared() -> bool {
    crate::claude::INTEGRATION.can_write_shared()
}

fn row(title: &'static str, description: impl Into<SharedString>, control: AnyElement) -> Row {
    Row {
        title: title.into(),
        description: Some(description.into()),
        code: None,
        control,
    }
}

/// A disabled control is drawn at [`DISABLED_OPACITY`] (the switch draws
/// no dimming of its own).
fn dim(el: impl IntoElement, disabled: bool) -> AnyElement {
    if disabled {
        div()
            .flex_none()
            .opacity(DISABLED_OPACITY)
            .child(el)
            .into_any_element()
    } else {
        el.into_any_element()
    }
}

fn redraw(view: &WeakEntity<SettingsView>, cx: &mut App) {
    let _ = view.update(cx, |_, cx| cx.notify());
}

impl Claude {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let current = settings::current(cx).clone();
        let target = cx.new(|cx| {
            Select::new(
                SPLIT_TARGET,
                target_options(),
                current.prefs.claude_split_target.as_str().into(),
                cx,
            )
        });
        let subscriptions = vec![cx.subscribe(&target, |_, _, event: &SelectEvent, cx| {
            let SelectEvent::Changed(value) = event;
            if let Some(t) = SplitTarget::parse(value) {
                settings::update(cx, |s| s.prefs.claude_split_target = t);
            }
        })];
        let focus = [
            HUD_ENABLED,
            HUD_EXTENDED,
            HUD_PLAN,
            RATE_LIMITS,
            AUTO_SPLIT,
            NOTIFY_STOP,
            NOTIFY_PERMISSION,
            NOTIFY_SOUND,
            HOOKS,
            ACCOUNT,
        ]
        .into_iter()
        .map(|l| (l, cx.focus_handle()))
        .collect();
        let page = Claude {
            target,
            focus,
            state: Rc::default(),
            _subscriptions: subscriptions,
        };
        page.load_hooks(cx);
        page
    }

    fn focus_of(&self, label: &str) -> &FocusHandle {
        &self
            .focus
            .iter()
            .find(|(l, _)| *l == label)
            .expect("a focus handle per control")
            .1
    }

    /// Reads the hooks' state in the background (crossover build).
    fn load_hooks(&self, cx: &mut Context<SettingsView>) {
        #[cfg(feature = "crossover")]
        {
            let Some(installer) = shared::installer(cx) else {
                return;
            };
            let state = self.state.clone();
            cx.spawn(async move |view: WeakEntity<SettingsView>, cx| {
                let (seq, status) = cx
                    .background_spawn(async move { installer.exclusive(|i| i.hooks_status()) })
                    .await;
                let mut s = state.borrow_mut();
                if seq > s.hooks_seq {
                    s.hooks_seq = seq;
                    s.hooks = hooks_of(status);
                }
                drop(s);
                let _ = view.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        #[cfg(not(feature = "crossover"))]
        let _ = cx;
    }

    /// A switch for a plain pref.
    fn pref_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        disabled: bool,
        set: fn(&mut Settings, bool),
    ) -> AnyElement {
        dim(
            switch(id, on, disabled, label)
                .track_focus(self.focus_of(label))
                .on_toggle(move |on, _, cx| settings::update(cx, |s| set(s, on))),
            disabled,
        )
    }

    fn rate_switch(&self, current: &Settings, cx: &mut Context<SettingsView>) -> AnyElement {
        let on = current.prefs.claude_rate_limits_enabled == Tri::On;
        let busy = self.state.borrow().rate_busy;
        let disabled = !writes_shared() || busy;
        let el = switch("claude-rate-limits", on, disabled, RATE_LIMITS)
            .track_focus(self.focus_of(RATE_LIMITS));
        #[cfg(feature = "crossover")]
        let el = {
            let view = cx.entity().downgrade();
            let state = self.state.clone();
            el.on_toggle(move |on, _, cx| set_rate_limits(on, &state, &view, cx))
        };
        #[cfg(not(feature = "crossover"))]
        let _ = cx;
        dim(el, disabled)
    }

    fn notify_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut Settings, Tri),
        cx: &mut Context<SettingsView>,
    ) -> AnyElement {
        let el = switch(id, on, !writes_shared(), label).track_focus(self.focus_of(label));
        #[cfg(feature = "crossover")]
        let el = {
            let view = cx.entity().downgrade();
            let state = self.state.clone();
            el.on_toggle(move |on, _, cx| {
                settings::update(cx, |s| set(s, if on { Tri::On } else { Tri::Off }));
                sync_hooks(&state, &view, cx);
            })
        };
        #[cfg(not(feature = "crossover"))]
        let _ = (set, cx);
        dim(el, !writes_shared())
    }

    /// The hooks row's status text, then its button (crossover only).
    fn hooks_control(&self, cx: &mut Context<SettingsView>) -> AnyElement {
        let look = look::current(cx).clone();
        let status_text: String = if writes_shared() {
            self.state.borrow().hooks.label()
        } else {
            PREVIEW_HOOKS_STATUS.into()
        };
        let status = text::desc(div())
            .id("claude-hooks-status")
            .debug_selector(|| "claude-hooks-status".into())
            .probe("claude-hooks-status")
            .role(Role::Label)
            .aria_label(status_text.clone())
            .text_size(px(12.0))
            .text_color(look.color(TokenKey::Fg2))
            .whitespace_nowrap()
            .child(status_text);
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(STATUS_GAP))
            .child(status);
        if !writes_shared() {
            return row.into_any_element();
        }
        let (label, busy) = {
            let s = self.state.borrow();
            (
                s.hooks_busy.unwrap_or(s.hooks.action()),
                s.hooks_busy.is_some(),
            )
        };
        let el = button(
            "claude-hooks-action",
            label,
            ButtonKind::Ghost,
            BUTTON_HEIGHT,
        )
        .track_focus(self.focus_of(HOOKS))
        .disabled(busy);
        #[cfg(feature = "crossover")]
        let el = {
            let view = cx.entity().downgrade();
            let state = self.state.clone();
            el.on_click(move |_, cx| hooks_action(&state, &view, cx))
        };
        row.child(el).into_any_element()
    }

    fn refresh_label(&self) -> &'static str {
        match self.state.borrow().refresh {
            Refresh::Idle => REFRESH,
            Refresh::Busy => REFRESHING,
            Refresh::Done => REFRESHED,
            Refresh::Failed => FAILED,
        }
    }

    fn refresh_button(&self, cx: &mut Context<SettingsView>) -> AnyElement {
        let idle = self.state.borrow().refresh == Refresh::Idle;
        let view = cx.entity().downgrade();
        let state = self.state.clone();
        button(
            "claude-refresh",
            self.refresh_label(),
            ButtonKind::Ghost,
            BUTTON_HEIGHT,
        )
        .track_focus(self.focus_of(ACCOUNT))
        .disabled(!idle)
        .on_click(move |_, cx| refresh(&state, &view, cx))
        .into_any_element()
    }
}

/// Re-runs `claude auth status` (in the background): `Refreshing…`, then
/// `Refreshed ✓` or `Failed` for [`REFRESH_RESULT_FOR`], then `Refresh`.
fn refresh(state: &Shared, view: &WeakEntity<SettingsView>, cx: &mut App) {
    let generation = {
        let mut s = state.borrow_mut();
        if s.refresh != Refresh::Idle {
            return;
        }
        s.refresh = Refresh::Busy;
        s.refresh_generation += 1;
        s.refresh_generation
    };
    redraw(view, cx);
    let task = ClaudeMonitor::refresh_account(cx, true);
    let state = state.clone();
    let view = view.clone();
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let ok = task.await.is_some();
        {
            let mut s = state.borrow_mut();
            if s.refresh_generation != generation {
                return;
            }
            s.refresh = if ok { Refresh::Done } else { Refresh::Failed };
        }
        cx.update(|cx| redraw(&view, cx));
        cx.background_executor().timer(REFRESH_RESULT_FOR).await;
        {
            let mut s = state.borrow_mut();
            if s.refresh_generation != generation {
                return;
            }
            s.refresh = Refresh::Idle;
        }
        cx.update(|cx| redraw(&view, cx));
    })
    .detach();
}

#[cfg(feature = "crossover")]
fn hooks_of(status: shared::HookStatus) -> Hooks {
    match status {
        shared::HookStatus::Installed => Hooks::Installed,
        shared::HookStatus::Partial(missing) => Hooks::Partial(missing),
        shared::HookStatus::NotInstalled => Hooks::NotInstalled,
        shared::HookStatus::Unknown => Hooks::Unknown,
    }
}

/// The rate-limit switch (crossover): on installs the shim (replacing the
/// user's own statusLine after its backup), off removes it; the pref
/// follows only a write that worked.
#[cfg(feature = "crossover")]
fn set_rate_limits(on: bool, state: &Shared, view: &WeakEntity<SettingsView>, cx: &mut App) {
    use crate::toast::{self, Toast};
    let Some(installer) = shared::installer(cx) else {
        return;
    };
    state.borrow_mut().rate_busy = true;
    redraw(view, cx);
    let state = state.clone();
    let view = view.clone();
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let (_, result) = cx
            .background_spawn(async move {
                installer.exclusive(|i| {
                    if on {
                        i.install_statusline(true).map(Some)
                    } else {
                        i.uninstall_statusline().map(|()| None)
                    }
                })
            })
            .await;
        state.borrow_mut().rate_busy = false;
        cx.update(|cx| {
            match result {
                Ok(action) if on => {
                    settings::update(cx, |s| s.prefs.claude_rate_limits_enabled = Tri::On);
                    let mut t = Toast::success("Rate-limit display enabled");
                    if let Some(shared::StatusLineAction::AskFirst(replaced)) = action {
                        t = t.detail(format!(
                            "Your statusLine ({replaced}) was saved. It comes back when you turn this off."
                        ));
                    }
                    toast::show(cx, t);
                }
                Ok(_) => {
                    settings::update(cx, |s| s.prefs.claude_rate_limits_enabled = Tri::Off);
                    toast::show(cx, Toast::info("Rate-limit display disabled"));
                }
                Err(e) => {
                    let what = if on { "enable" } else { "disable" };
                    toast::show(
                        cx,
                        Toast::error(format!("Couldn't {what} rate-limit display"))
                            .detail(format!("{e:#}")),
                    );
                }
            }
            redraw(&view, cx);
        });
    })
    .detach();
}

/// Today's `syncHookInstall`, in the background: hooks go in when either
/// notification is on and they are not installed, and come out when both
/// are off and they are there. The job queues behind a running one and
/// reads the prefs when it runs, so it acts on the latest switch. Then
/// the row shows the new state.
#[cfg(feature = "crossover")]
fn sync_hooks(state: &Shared, view: &WeakEntity<SettingsView>, cx: &mut App) {
    if let Some(installer) = shared::installer(cx) {
        installer.note_prefs(shared::ClaudePrefs::of(&settings::current(cx).prefs));
    }
    run_hooks(state, view, cx, None, |installer| installer.sync_hooks());
}

/// The hooks row's button: Install, Reinstall or Uninstall.
#[cfg(feature = "crossover")]
fn hooks_action(state: &Shared, view: &WeakEntity<SettingsView>, cx: &mut App) {
    let action = state.borrow().hooks.action();
    let uninstall = action == "Uninstall";
    let busy = if uninstall {
        "Uninstalling\u{2026}"
    } else {
        "Installing\u{2026}"
    };
    let verb = match action {
        "Uninstall" => "uninstall",
        "Reinstall" => "reinstall",
        _ => "install",
    };
    run_hooks(state, view, cx, Some(busy), move |installer| {
        if uninstall {
            installer.uninstall_hooks().map_err(|e| (verb, e))
        } else {
            installer.install_hooks().map(|_| ()).map_err(|e| (verb, e))
        }
    });
}

/// Runs `job` with the installer in the background (the button reading
/// `busy` meanwhile), then shows `Couldn't <verb> Claude hooks` on an
/// error and the hooks' new state.
#[cfg(feature = "crossover")]
fn run_hooks(
    state: &Shared,
    view: &WeakEntity<SettingsView>,
    cx: &mut App,
    busy: Option<&'static str>,
    job: impl FnOnce(&shared::ClaudeInstaller) -> Result<(), (&'static str, anyhow::Error)>
        + Send
        + 'static,
) {
    use crate::toast::{self, Toast};
    let Some(installer) = shared::installer(cx) else {
        return;
    };
    if busy.is_some() {
        // The button again while its job runs: one is enough.
        if state.borrow().hooks_busy.is_some() {
            return;
        }
        state.borrow_mut().hooks_busy = busy;
    }
    redraw(view, cx);
    let state = state.clone();
    let view = view.clone();
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        // One installer job at a time: a switch flipped while another job
        // runs waits for it, then syncs from the prefs as they are then.
        let (seq, (result, status)) = cx
            .background_spawn(async move {
                installer.exclusive(|i| {
                    let result = job(i);
                    (result, i.hooks_status())
                })
            })
            .await;
        {
            let mut s = state.borrow_mut();
            if busy.is_some() {
                s.hooks_busy = None;
            }
            // The state the last job left (jobs may report out of order).
            if seq > s.hooks_seq {
                s.hooks_seq = seq;
                s.hooks = hooks_of(status);
            }
        }
        cx.update(|cx| {
            if let Err((verb, e)) = result {
                toast::show(
                    cx,
                    Toast::error(format!("Couldn't {verb} Claude hooks")).detail(format!("{e:#}")),
                );
            }
            redraw(&view, cx);
        });
    })
    .detach();
}

impl PageBody for Claude {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let p = &current.prefs;
        let both_off = p.notify_on_stop != Tri::On && p.notify_on_permission != Tri::On;
        let rate_desc = if writes_shared() {
            RATE_LIMITS_DESC
        } else {
            PREVIEW_RATE_NOTE
        };
        let hooks_desc = if writes_shared() {
            HOOKS_DESC
        } else {
            PREVIEW_HOOKS_NOTE
        };
        vec![
            Section {
                label: Some("HUD".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        HUD_ENABLED,
                        "Per-pane status strip below the pane head.",
                        self.pref_switch(
                            "claude-hud",
                            HUD_ENABLED,
                            p.claude_hud_enabled,
                            false,
                            |s, on| s.prefs.claude_hud_enabled = on,
                        ),
                    ),
                    row(
                        HUD_EXTENDED,
                        "Append permission mode and message / tool counts.",
                        self.pref_switch(
                            "claude-hud-extended",
                            HUD_EXTENDED,
                            p.claude_hud_extended,
                            false,
                            |s, on| s.prefs.claude_hud_extended = on,
                        ),
                    ),
                    row(
                        HUD_PLAN,
                        "Append the plan tier (e.g. \"max\") after the email.",
                        self.pref_switch(
                            "claude-hud-plan",
                            HUD_PLAN,
                            p.claude_hud_show_plan,
                            false,
                            |s, on| s.prefs.claude_hud_show_plan = on,
                        ),
                    ),
                    row(RATE_LIMITS, rate_desc, self.rate_switch(&current, cx)),
                ],
            },
            Section {
                label: Some("Branches & forks".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        AUTO_SPLIT,
                        "When you run /branch, opens the original conversation beside it. When you run /fork, opens the background session it created.",
                        self.pref_switch(
                            "claude-auto-split",
                            AUTO_SPLIT,
                            p.claude_auto_split_branches,
                            false,
                            |s, on| s.prefs.claude_auto_split_branches = on,
                        ),
                    ),
                    row(
                        SPLIT_TARGET,
                        "A split beside the current pane, or a tab of its own.",
                        self.target.clone().into_any_element(),
                    ),
                ],
            },
            Section {
                label: Some("Notifications".into()),
                body: None,
                footer: None,
                rows: vec![
                    row(
                        NOTIFY_STOP,
                        "macOS notification when Claude finishes a turn.",
                        self.notify_switch(
                            "claude-notify-stop",
                            NOTIFY_STOP,
                            p.notify_on_stop == Tri::On,
                            |s, t| s.prefs.notify_on_stop = t,
                            cx,
                        ),
                    ),
                    row(
                        NOTIFY_PERMISSION,
                        "macOS notification when Claude is waiting for your approval.",
                        self.notify_switch(
                            "claude-notify-permission",
                            NOTIFY_PERMISSION,
                            p.notify_on_permission == Tri::On,
                            |s, t| s.prefs.notify_on_permission = t,
                            cx,
                        ),
                    ),
                    row(
                        NOTIFY_SOUND,
                        "Plays the default macOS alert sound with each notification.",
                        self.pref_switch(
                            "claude-notify-sound",
                            NOTIFY_SOUND,
                            p.notify_sound_enabled,
                            !writes_shared() || both_off,
                            |s, on| s.prefs.notify_sound_enabled = on,
                        ),
                    ),
                    row(HOOKS, hooks_desc, self.hooks_control(cx)),
                ],
            },
            Section {
                label: Some("Account".into()),
                body: None,
                footer: None,
                rows: vec![row(
                    ACCOUNT,
                    "Re-runs claude auth status.",
                    self.refresh_button(cx),
                )],
            },
        ]
    }

    fn sync(&mut self, cx: &mut Context<SettingsView>) {
        let target: SharedString = settings::current(cx)
            .prefs
            .claude_split_target
            .as_str()
            .into();
        self.target.update(cx, |s, cx| s.set_value(target, cx));
    }

    /// Every control's focus handle (a disabled one is never focused: it
    /// is no tab stop).
    fn controls(&self, cx: &App) -> Vec<(SharedString, FocusHandle)> {
        let mut out: Vec<(SharedString, FocusHandle)> = self
            .focus
            .iter()
            .map(|(l, h)| (SharedString::from(*l), h.clone()))
            .collect();
        let at = out
            .iter()
            .position(|(l, _)| l.as_ref() == AUTO_SPLIT)
            .map_or(out.len(), |i| i + 1);
        out.insert(at, (SPLIT_TARGET.into(), self.target.focus_handle(cx)));
        out
    }

    /// `Open it in`: the select's value; `Account info`: the Refresh
    /// button's text; `Hooks install state`: the status and the button.
    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            SPLIT_TARGET => Some(self.target.read(cx).value().to_string()),
            ACCOUNT => Some(self.refresh_label().to_string()),
            HOOKS => {
                let s = self.state.borrow();
                Some(if writes_shared() {
                    format!(
                        "{} | {}",
                        s.hooks.label(),
                        s.hooks_busy.unwrap_or(s.hooks.action())
                    )
                } else {
                    PREVIEW_HOOKS_STATUS.to_string()
                })
            }
            _ => None,
        }
    }
}
