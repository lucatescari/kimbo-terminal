//! The live keymap: today's default chords, the user's overrides from
//! `[keybindings.bindings]`, rebinding while the app runs, and the menu bar
//! rebuilt from it so every menu item shows its live shortcut.
//!
//! One ⌘ key fires once: gpui's window takes a key equivalent through the
//! keymap first and reports it handled, so AppKit never also fires the
//! menu item that shows the same shortcut (`tests/pane_appkit.rs`).

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use gpui::{Action, App, Global, KeyBinding};

use crate::data::DataPaths;
use crate::find_bar::{self, KEY_CONTEXT as FIND_BAR};
use crate::keys::{registry, Chord, ACTIONS, RESERVED};
use crate::palette::field::{self as query_field, KEY_CONTEXT as QUERY_FIELD};
use crate::palette::{self, KEY_CONTEXT as PALETTE};
use crate::term_view::KEY_CONTEXT as TERMINAL;
use crate::{
    Copy, MinimizeWindow, Paste, SelectAll, SelectTab1, SelectTab2, SelectTab3, SelectTab4,
    SelectTab5, SelectTab6, SelectTab7, SelectTab8, SelectTab9, ToggleFullscreen,
};

/// The sanitised overrides (id to canonical chord) and the chord every
/// registry action resolved to, in registry order.
pub struct Keymap {
    overrides: BTreeMap<String, String>,
    resolved: Vec<Option<Chord>>,
}

impl Global for Keymap {}

impl Keymap {
    /// Resolves `raw` against the registry with the Keybindings page's
    /// rule: a key stays with the action that has it, unless that action
    /// is moved too. An override that parses, has ⌘ and is not reserved
    /// is a candidate. Actions without one hold their defaults first;
    /// then each candidate, in registry order, takes its key if no action
    /// holds it, else it drops and its action keeps its default if free.
    ///
    /// So an override never takes the default of an action left alone: a
    /// pre-release config's `close_tab = "cmd-w"` leaves ⌘W on Close pane
    /// (as 1.x's menu did) instead of leaving Close pane with no key.
    fn resolve(raw: &BTreeMap<String, String>) -> Keymap {
        for (id, chord) in raw {
            if registry::find(id).is_none() {
                log::warn!("keybinding {id} = {chord:?} dropped: no such action");
            }
        }
        let candidates: Vec<Option<Chord>> = ACTIONS
            .iter()
            .map(|def| {
                let raw_chord = raw.get(def.id)?;
                match Chord::parse(raw_chord) {
                    Some(c) if !c.is_bindable() => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: needs ⌘", def.id);
                        None
                    }
                    Some(c) if is_reserved(&c) => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: reserved", def.id);
                        None
                    }
                    Some(c) => Some(c),
                    None => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: unreadable", def.id);
                        None
                    }
                }
            })
            .collect();
        let default_of = |def: &registry::ActionDef| {
            Chord::parse(def.default_chord).expect("registry chords parse")
        };
        let mut taken: HashMap<String, &'static str> = HashMap::new();
        let mut resolved: Vec<Option<Chord>> = vec![None; ACTIONS.len()];
        // Actions left alone hold their defaults (unique in the registry).
        for (ix, def) in ACTIONS.iter().enumerate() {
            if candidates[ix].is_none() {
                let default = default_of(def);
                taken.insert(default.canonical(), def.id);
                resolved[ix] = Some(default);
            }
        }
        let mut overrides = BTreeMap::new();
        for (ix, def) in ACTIONS.iter().enumerate() {
            let Some(c) = &candidates[ix] else { continue };
            if let Some(owner) = taken.get(&c.canonical()) {
                log::warn!(
                    "keybinding {} = {:?} dropped: {} has it",
                    def.id,
                    c.canonical(),
                    owner
                );
                let default = default_of(def);
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    taken.entry(default.canonical())
                {
                    slot.insert(def.id);
                    resolved[ix] = Some(default);
                }
                continue;
            }
            overrides.insert(def.id.to_string(), c.canonical());
            taken.insert(c.canonical(), def.id);
            resolved[ix] = Some(c.clone());
        }
        Keymap {
            overrides,
            resolved,
        }
    }
}

fn is_reserved(chord: &Chord) -> bool {
    let canonical = chord.canonical();
    RESERVED.iter().any(|(r, _)| *r == canonical)
}

fn index(id: &str) -> Option<usize> {
    ACTIONS.iter().position(|a| a.id == id)
}

/// Why a rebind was refused. `Display` gives today's settings messages.
#[derive(Debug, PartialEq)]
pub enum RebindError {
    UnknownAction,
    MustIncludeCmd,
    AlreadyBound { chord: Chord, owner: &'static str },
}

impl fmt::Display for RebindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RebindError::UnknownAction => write!(f, "Unknown action"),
            RebindError::MustIncludeCmd => write!(f, "Shortcuts must include ⌘"),
            RebindError::AlreadyBound { chord, owner } => {
                write!(f, "{} is already bound to {owner}", chord.display())
            }
        }
    }
}

impl std::error::Error for RebindError {}

/// The user's overrides from the config (`own` whole if it exists, else
/// today's, through [`DataPaths::load_config`]).
pub fn load_overrides(paths: &DataPaths) -> HashMap<String, String> {
    paths.load_config().keybindings.bindings
}

/// Sanitises `overrides`, makes them the keymap and applies it.
pub fn install(cx: &mut App, overrides: &HashMap<String, String>) {
    let raw: BTreeMap<String, String> = overrides
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    cx.set_global(Keymap::resolve(&raw));
    apply(cx);
}

/// Installs the defaults unless a keymap is set already, then applies.
pub fn init(cx: &mut App) {
    if !cx.has_global::<Keymap>() {
        cx.set_global(Keymap::resolve(&BTreeMap::new()));
    }
    apply(cx);
}

/// The keys no user setting changes, bound after the registry's.
pub(crate) fn fixed_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new("cmd-1", SelectTab1, None),
        KeyBinding::new("cmd-2", SelectTab2, None),
        KeyBinding::new("cmd-3", SelectTab3, None),
        KeyBinding::new("cmd-4", SelectTab4, None),
        KeyBinding::new("cmd-5", SelectTab5, None),
        KeyBinding::new("cmd-6", SelectTab6, None),
        KeyBinding::new("cmd-7", SelectTab7, None),
        KeyBinding::new("cmd-8", SelectTab8, None),
        KeyBinding::new("cmd-9", SelectTab9, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        // The palette's query field. With a context these beat the
        // context-free pane focus on cmd-left and cmd-right while the
        // field has focus.
        KeyBinding::new("backspace", query_field::Backspace, Some(QUERY_FIELD)),
        KeyBinding::new("delete", query_field::Delete, Some(QUERY_FIELD)),
        KeyBinding::new("left", query_field::Left, Some(QUERY_FIELD)),
        KeyBinding::new("right", query_field::Right, Some(QUERY_FIELD)),
        KeyBinding::new("home", query_field::Home, Some(QUERY_FIELD)),
        KeyBinding::new("cmd-left", query_field::Home, Some(QUERY_FIELD)),
        KeyBinding::new("end", query_field::End, Some(QUERY_FIELD)),
        KeyBinding::new("cmd-right", query_field::End, Some(QUERY_FIELD)),
        KeyBinding::new(
            "cmd-backspace",
            query_field::DeleteToStart,
            Some(QUERY_FIELD),
        ),
        // The command palette, while its field has focus.
        KeyBinding::new("up", palette::SelectPrev, Some(PALETTE)),
        KeyBinding::new("down", palette::SelectNext, Some(PALETTE)),
        KeyBinding::new("enter", palette::Confirm, Some(PALETTE)),
        KeyBinding::new("escape", palette::Dismiss, Some(PALETTE)),
        KeyBinding::new("tab", palette::NextMode, Some(PALETTE)),
        KeyBinding::new("shift-tab", palette::PrevMode, Some(PALETTE)),
        // The find bar, while its field has focus.
        KeyBinding::new("enter", find_bar::FindNext, Some(FIND_BAR)),
        KeyBinding::new("shift-enter", find_bar::FindPrev, Some(FIND_BAR)),
        KeyBinding::new("escape", find_bar::CloseFind, Some(FIND_BAR)),
        // Escape in the terminal closes an open find bar. The window
        // handles `CloseFind` only while the bar is open; otherwise the
        // binding has no handler and Escape reaches the program.
        KeyBinding::new("escape", find_bar::CloseFind, Some(TERMINAL)),
    ];
    // The tab rename field (enter, escape).
    bindings.extend(crate::chrome::tab_rename::key_bindings());
    // The settings widgets, while one has focus.
    bindings.extend(crate::look::widgets::key_bindings());
    // The Settings dialog (escape, tab, shift-tab), shallower than the
    // widgets' contexts, so an open listbox or a number field takes its
    // own Escape first.
    bindings.extend(crate::settings_ui::key_bindings());
    // The welcome popup (enter, escape, tab, shift-tab); a focused
    // button's Enter is deeper and presses that button.
    bindings.extend(crate::welcome::key_bindings());
    bindings.extend(crate::whats_new::view::key_bindings());
    // The confirm dialog (escape, tab, shift-tab); a focused button's
    // Enter is deeper and presses that button.
    bindings.extend(crate::confirm::key_bindings());
    bindings
}

/// How many key captures hold the keymap suspended ([`suspend`]).
#[derive(Default)]
struct Suspended(usize);

impl Global for Suspended {}

fn suspended(cx: &App) -> bool {
    cx.try_global::<Suspended>().is_some_and(|s| s.0 > 0)
}

/// Takes every binding out of gpui's keymap, so every key reaches the
/// focused element (a shortcut capture). The menus keep their items and
/// shortcuts (no `set_menus`); the capture reports each key handled, so
/// AppKit never fires a menu item for it either. Nested calls are safe:
/// the keymap comes back at the last [`resume`]. A rebind or a reload
/// while suspended applies at that [`resume`].
pub fn suspend(cx: &mut App) {
    let count = &mut cx.default_global::<Suspended>().0;
    *count += 1;
    if *count == 1 {
        cx.clear_key_bindings();
    }
}

/// Ends one [`suspend`]; the last one re-applies the live keymap.
pub fn resume(cx: &mut App) {
    let count = &mut cx.default_global::<Suspended>().0;
    if *count == 0 {
        return;
    }
    *count -= 1;
    if *count == 0 {
        apply(cx);
    }
}

/// Rebuilds gpui's keymap from the [`Keymap`] global, then the menu bar
/// (gpui reads the keymap when it builds each `NSMenuItem`). Waits for
/// [`resume`] while suspended.
fn apply(cx: &mut App) {
    if suspended(cx) {
        return;
    }
    let mut bindings = Vec::new();
    for (def, chord) in ACTIONS.iter().zip(&cx.global::<Keymap>().resolved) {
        let Some(chord) = chord else { continue };
        match KeyBinding::load(&chord.canonical(), (def.action)(), None, false, None, cx) {
            Ok(b) => bindings.push(b),
            Err(e) => log::warn!(
                "keybinding {} = {} not bound: {e}",
                def.id,
                chord.canonical()
            ),
        }
    }
    bindings.extend(fixed_bindings());
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    cx.set_menus(crate::app_menus());
}

/// The chord registry action `id` has now.
pub fn active_chord(cx: &App, id: &str) -> Option<Chord> {
    let ix = index(id)?;
    cx.try_global::<Keymap>()?.resolved[ix].clone()
}

/// The chord `action` has now: registry actions, and `cmd-N` for
/// `SelectTabN`.
pub fn chord_for_action(cx: &App, action: &dyn Action) -> Option<Chord> {
    if let Some(def) = registry::for_action(action) {
        return active_chord(cx, def.id);
    }
    let n = action.name().strip_prefix("kimbo::SelectTab")?;
    match n.parse::<u8>() {
        Ok(1..=9) => Chord::parse(&format!("cmd-{n}")),
        _ => None,
    }
}

/// `base` with the live chord of `action`: `"<base> (<chord display>)"`,
/// or `base` alone when the action has no chord. Built when a tooltip is
/// shown, so a rebind appears at the next hover.
pub fn with_chord(cx: &App, base: &str, action: &dyn Action) -> String {
    match chord_for_action(cx, action) {
        Some(chord) => format!("{base} ({})", chord.display()),
        None => base.to_string(),
    }
}

/// Who holds `chord`: a registry action's label, else a reserved key's.
pub fn owner_label(cx: &App, chord: &Chord) -> Option<&'static str> {
    if let Some(keymap) = cx.try_global::<Keymap>() {
        for (def, held) in ACTIONS.iter().zip(&keymap.resolved) {
            if held.as_ref() == Some(chord) {
                return Some(def.label);
            }
        }
    }
    let canonical = chord.canonical();
    RESERVED
        .iter()
        .find(|(r, _)| *r == canonical)
        .map(|(_, label)| *label)
}

/// Moves action `id` to `chord`, live in every window and menu. Rebinding
/// to its own current chord changes nothing.
pub fn rebind(cx: &mut App, id: &str, chord: &Chord) -> Result<(), RebindError> {
    let def = registry::find(id).ok_or(RebindError::UnknownAction)?;
    if !chord.is_bindable() {
        return Err(RebindError::MustIncludeCmd);
    }
    if active_chord(cx, id).as_ref() == Some(chord) {
        return Ok(());
    }
    if let Some(owner) = owner_label(cx, chord) {
        return Err(RebindError::AlreadyBound {
            chord: chord.clone(),
            owner,
        });
    }
    let mut raw = overrides(cx);
    if Chord::parse(def.default_chord).as_ref() == Some(chord) {
        raw.remove(id);
    } else {
        raw.insert(id.to_string(), chord.canonical());
    }
    cx.set_global(Keymap::resolve(&raw));
    apply(cx);
    Ok(())
}

/// Drops every override: today's defaults, live.
pub fn reset(cx: &mut App) {
    cx.set_global(Keymap::resolve(&BTreeMap::new()));
    apply(cx);
}

/// The overrides in effect (what settings persist).
pub fn overrides(cx: &App) -> BTreeMap<String, String> {
    cx.try_global::<Keymap>()
        .map(|k| k.overrides.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn at(k: &Keymap, id: &str) -> Option<String> {
        k.resolved[index(id).unwrap()]
            .as_ref()
            .map(Chord::canonical)
    }

    #[test]
    fn defaults_resolve_to_registry() {
        let k = Keymap::resolve(&BTreeMap::new());
        for (def, c) in ACTIONS.iter().zip(&k.resolved) {
            assert_eq!(c.as_ref().unwrap().canonical(), def.default_chord);
        }
        assert!(k.overrides.is_empty());
    }

    #[test]
    fn taken_and_bad_overrides_drop() {
        let k = Keymap::resolve(&raw(&[
            ("new_tab", "cmd-x"),
            ("close_tab", "cmd-x"),
            ("bogus", "cmd-j"),
            ("split_vertical", "ctrl-d"),
            ("find", "cmd-1"),
            ("quit", "garbage"),
            ("projects", "cmd-d"),
        ]));
        assert_eq!(k.overrides, raw(&[("new_tab", "cmd-x")]));
        assert_eq!(at(&k, "close_tab").as_deref(), Some("cmd-shift-w"));
        assert_eq!(at(&k, "split_vertical").as_deref(), Some("cmd-d"));
        assert_eq!(at(&k, "projects").as_deref(), Some("cmd-o"));
        // An override never takes the default of an action left alone
        // (the Keybindings page refuses it too): Split right keeps ⌘D,
        // New tab keeps ⌘T and the override drops.
        let k = Keymap::resolve(&raw(&[("new_tab", "cmd-d")]));
        assert_eq!(at(&k, "split_vertical").as_deref(), Some("cmd-d"));
        assert_eq!(at(&k, "new_tab").as_deref(), Some("cmd-t"));
        assert!(k.overrides.is_empty(), "{:?}", k.overrides);
        // Once Split right moves, New tab may take ⌘D.
        let k = Keymap::resolve(&raw(&[("new_tab", "cmd-d"), ("split_vertical", "cmd-e")]));
        assert_eq!(at(&k, "new_tab").as_deref(), Some("cmd-d"));
        assert_eq!(at(&k, "split_vertical").as_deref(), Some("cmd-e"));
        let k = Keymap::resolve(&raw(&[("new_tab", "shift-CMD-K")]));
        assert_eq!(k.overrides, raw(&[("new_tab", "cmd-shift-k")]));
    }

    /// The keybinding block a pre-release Kimbo wrote into config.toml,
    /// found in a real one (1.x and Kimbo 2 both read it). Nobody chose
    /// `close_tab = "cmd-w"`; in 1.x the menu gave ⌘W to Close Pane anyway.
    /// ⌘W must stay Close pane, and ⌘⇧W Close tab.
    #[test]
    fn a_stale_close_tab_on_cmd_w_leaves_cmd_w_closing_the_pane() {
        let k = Keymap::resolve(&raw(&[
            ("close_tab", "cmd-w"),
            ("find", "cmd+f"),
            ("new_tab", "cmd+t"),
            ("next_tab", "cmd-shift-]"),
            ("prev_tab", "cmd-shift-["),
            ("quit", "cmd-q"),
            ("split_horizontal", "cmd+shift+d"),
            ("split_vertical", "cmd-d"),
        ]));
        assert_eq!(at(&k, "close_pane").as_deref(), Some("cmd-w"));
        assert_eq!(at(&k, "close_tab").as_deref(), Some("cmd-shift-w"));
        assert!(!k.overrides.contains_key("close_tab"), "{:?}", k.overrides);
    }

    #[gpui::test]
    fn suspend_nests_and_resume_applies_what_changed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            init(cx);
            let chord_of_new_tab = |cx: &App| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&crate::NewTab)
                    .next()
                    .map(|b| b.keystrokes()[0].unparse(gpui::OperatingSystem::Mac))
            };
            let cmd_t = chord_of_new_tab(cx);
            assert!(cmd_t.is_some());
            suspend(cx);
            suspend(cx);
            assert_eq!(chord_of_new_tab(cx), None, "suspended: no bindings");
            resume(cx);
            assert_eq!(chord_of_new_tab(cx), None, "one capture still holds it");
            install(cx, &HashMap::from([("new_tab".into(), "cmd-alt-t".into())]));
            assert_eq!(chord_of_new_tab(cx), None, "a reload waits for the resume");
            resume(cx);
            let moved = chord_of_new_tab(cx);
            assert!(moved.is_some() && moved != cmd_t, "{moved:?}");
            resume(cx);
            assert_eq!(chord_of_new_tab(cx), moved, "an extra resume is harmless");
        });
    }
}
