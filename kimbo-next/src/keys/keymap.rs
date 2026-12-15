//! The live keymap: today's default chords, the user's overrides from
//! `[keybindings.bindings]`, rebinding while the app runs, and the menu bar
//! rebuilt from it so every menu item shows its live shortcut.
//!
//! One ⌘ key fires once: gpui's window takes a key equivalent through the
//! keymap first and reports it handled, so AppKit never also fires the
//! menu item that shows the same shortcut (`tests/pane_appkit.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// Resolves `raw` against the registry, in registry order: an
    /// override that parses, has ⌘, is not reserved and is not taken by an
    /// earlier action wins; else the default if it is free; else no chord.
    fn resolve(raw: &BTreeMap<String, String>) -> Keymap {
        for (id, chord) in raw {
            if registry::find(id).is_none() {
                log::warn!("keybinding {id} = {chord:?} dropped: no such action");
            }
        }
        let mut taken: HashSet<String> = HashSet::new();
        let mut overrides = BTreeMap::new();
        let mut resolved = Vec::with_capacity(ACTIONS.len());
        for def in ACTIONS {
            let mut pick = None;
            if let Some(raw_chord) = raw.get(def.id) {
                match Chord::parse(raw_chord) {
                    Some(c) if !c.is_bindable() => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: needs ⌘", def.id)
                    }
                    Some(c) if is_reserved(&c) => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: reserved", def.id)
                    }
                    Some(c) if taken.contains(&c.canonical()) => log::warn!(
                        "keybinding {} = {raw_chord:?} dropped: taken by an earlier action",
                        def.id
                    ),
                    Some(c) => {
                        overrides.insert(def.id.to_string(), c.canonical());
                        pick = Some(c);
                    }
                    None => {
                        log::warn!("keybinding {} = {raw_chord:?} dropped: unreadable", def.id)
                    }
                }
            }
            if pick.is_none() {
                let default = Chord::parse(def.default_chord).expect("registry chords parse");
                if !taken.contains(&default.canonical()) {
                    pick = Some(default);
                }
            }
            if let Some(c) = &pick {
                taken.insert(c.canonical());
            }
            resolved.push(pick);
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
    vec![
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
    ]
}

/// Rebuilds gpui's keymap from the [`Keymap`] global, then the menu bar
/// (gpui reads the keymap when it builds each `NSMenuItem`).
fn apply(cx: &mut App) {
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
    fn first_owner_wins_and_bad_overrides_drop() {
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
        let k = Keymap::resolve(&raw(&[("new_tab", "cmd-d")]));
        assert_eq!(at(&k, "split_vertical"), None);
        let k = Keymap::resolve(&raw(&[("new_tab", "shift-CMD-K")]));
        assert_eq!(k.overrides, raw(&[("new_tab", "cmd-shift-k")]));
    }
}
