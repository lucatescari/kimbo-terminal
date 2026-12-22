//! Session format v2, which still reads Kimbo 1's v1 (`BridgeSession`).
//!
//! Everything read from disk is untrusted: [`parse`] bounds sizes, depths
//! and counts, and drops what is not safe (relative or oversized folders,
//! scrollback names that are not plain file names).

use kimbo_config::bridge::BridgeSession;
use serde::{Deserialize, Serialize};

use crate::panes::SplitDirection;

/// The most raw scrollback one save keeps, all panes together.
pub const MAX_SESSION_BYTES: usize = 32 * 1024 * 1024;

pub const SESSION_VERSION: u32 = 2;
/// The largest session file read, as Kimbo 1 caps it.
pub const MAX_SESSION_JSON: usize = 1024 * 1024;
pub const MAX_DEPTH: usize = 16;
pub const MAX_LEAVES_PER_TAB: usize = 32;
pub const MAX_TABS_PER_WINDOW: usize = 64;
pub const MAX_WINDOWS: usize = 16;
/// The range a saved split ratio is clamped to.
pub const MIN_RATIO: f32 = 0.05;
pub const MAX_RATIO: f32 = 0.95;
const MAX_NAME_CHARS: usize = 64;
const MAX_CWD_BYTES: usize = 4096;
const MAX_SCROLLBACK_STEM: usize = 80;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile {
    pub version: u32,
    pub windows: Vec<WindowEntry>,
    pub saved_at: u64,
    /// The key of the window that was in front last (restored in front).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowEntry {
    pub key: String,
    #[serde(default, deserialize_with = "bounds_or_none")]
    pub bounds: Option<SavedBounds>,
    pub active_tab: usize,
    pub tabs: Vec<TabEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub fullscreen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabEntry {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub title_override: Option<String>,
    #[serde(default)]
    pub focused_leaf: usize,
    pub tree: ShapeNode,
}

/// A tab's layout. `scrollback` is a file name in own `sessions/`, never a
/// path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShapeNode {
    Leaf {
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        scrollback: Option<String>,
        /// The id of the Claude Code session that ran in the pane.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claude: Option<String>,
    },
    Split {
        direction: SplitDirection,
        #[serde(default = "nan", deserialize_with = "ratio_or_nan")]
        ratio: f32,
        first: Box<ShapeNode>,
        second: Box<ShapeNode>,
    },
}

/// Bounds that do not read (a non-finite number saves as `null`) are none.
fn bounds_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SavedBounds>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

fn nan() -> f32 {
    f32::NAN
}

/// A missing or `null` ratio (what a non-finite one saves as) reads as NaN,
/// which sanitising turns into 0.5.
fn ratio_or_nan<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?.unwrap_or(f32::NAN))
}

impl ShapeNode {
    pub fn leaf(cwd: Option<String>) -> ShapeNode {
        ShapeNode::Leaf {
            cwd,
            scrollback: None,
            claude: None,
        }
    }

    /// The leaves, depth first, first child before second.
    pub fn leaves(&self) -> Vec<&ShapeNode> {
        fn walk<'a>(n: &'a ShapeNode, out: &mut Vec<&'a ShapeNode>) {
            match n {
                ShapeNode::Leaf { .. } => out.push(n),
                ShapeNode::Split { first, second, .. } => {
                    walk(first, out);
                    walk(second, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &mut out);
        out
    }

    /// Gives every leaf without a folder `cwd`.
    pub fn fill_missing_cwd(&mut self, dir: &str) {
        match self {
            ShapeNode::Leaf { cwd, .. } => {
                if cwd.is_none() {
                    *cwd = Some(dir.to_string());
                }
            }
            ShapeNode::Split { first, second, .. } => {
                first.fill_missing_cwd(dir);
                second.fill_missing_cwd(dir);
            }
        }
    }

    /// Sets the leaves' scrollback names, in leaf order.
    pub fn set_scrollback(&mut self, names: &mut impl Iterator<Item = Option<String>>) {
        match self {
            ShapeNode::Leaf { scrollback, .. } => *scrollback = names.next().flatten(),
            ShapeNode::Split { first, second, .. } => {
                first.set_scrollback(names);
                second.set_scrollback(names);
            }
        }
    }

    /// The scrollback file names the leaves refer to.
    pub fn scrollback_names(&self) -> impl Iterator<Item = &str> {
        self.leaves().into_iter().filter_map(|l| match l {
            ShapeNode::Leaf { scrollback, .. } => scrollback.as_deref(),
            _ => None,
        })
    }

    fn first_cwd(&self) -> Option<String> {
        match self.leaves().first() {
            Some(ShapeNode::Leaf { cwd, .. }) => cwd.clone(),
            _ => None,
        }
    }

    /// Splits on the longest path to a leaf.
    fn depth(&self) -> usize {
        match self {
            ShapeNode::Leaf { .. } => 0,
            ShapeNode::Split { first, second, .. } => 1 + first.depth().max(second.depth()),
        }
    }

    fn clear_scrollback(&mut self) {
        match self {
            ShapeNode::Leaf { scrollback, .. } => *scrollback = None,
            ShapeNode::Split { first, second, .. } => {
                first.clear_scrollback();
                second.clear_scrollback();
            }
        }
    }
}

/// A saved folder is safe when absolute or `~/`, at most 4096 bytes, no NUL.
fn safe_cwd(cwd: String) -> Option<String> {
    let ok = !cwd.is_empty()
        && cwd.len() <= MAX_CWD_BYTES
        && !cwd.contains('\0')
        && (cwd.starts_with('/') || cwd.starts_with("~/"));
    ok.then_some(cwd)
}

fn cut(s: String) -> String {
    match s.char_indices().nth(MAX_NAME_CHARS) {
        Some((i, _)) => s[..i].to_string(),
        None => s,
    }
}

/// `^[a-z0-9-]{1,80}\.ksb$`
fn safe_scrollback(name: String) -> Option<String> {
    let stem = name.strip_suffix(".ksb")?;
    let ok = (1..=MAX_SCROLLBACK_STEM).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(name)
}

/// Whether `id` is 8-4-4-4-12 hex digits and nothing else.
fn is_uuid(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|g| g.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn sanitise_node(node: ShapeNode) -> ShapeNode {
    match node {
        ShapeNode::Leaf {
            cwd,
            scrollback,
            claude,
        } => ShapeNode::Leaf {
            cwd: cwd.and_then(safe_cwd),
            scrollback: scrollback.and_then(safe_scrollback),
            claude: claude.filter(|id| is_uuid(id)),
        },
        ShapeNode::Split {
            direction,
            ratio,
            first,
            second,
        } => ShapeNode::Split {
            direction,
            ratio: if ratio.is_finite() {
                ratio.clamp(MIN_RATIO, MAX_RATIO)
            } else {
                0.5
            },
            first: Box::new(sanitise_node(*first)),
            second: Box::new(sanitise_node(*second)),
        },
    }
}

fn sanitise_tree(tree: ShapeNode) -> ShapeNode {
    if tree.depth() > MAX_DEPTH || tree.leaves().len() > MAX_LEAVES_PER_TAB {
        return ShapeNode::leaf(tree.first_cwd().and_then(safe_cwd));
    }
    sanitise_node(tree)
}

/// A tab name from the file: control and bidi characters dropped (as
/// `window_title` in the app does), then [`cut`].
fn clean_name(s: String) -> String {
    cut(s.chars().filter(|c| crate::names::is_shown(*c)).collect())
}

fn sanitise_tab(tab: TabEntry) -> TabEntry {
    let tree = sanitise_tree(tab.tree);
    let last = tree.leaves().len() - 1;
    TabEntry {
        name: tab.name.map(clean_name),
        // As a rename: trimmed, capped, nothing left is no name.
        user_name: tab.user_name.and_then(|n| crate::names::clean_title(&n)),
        title_override: tab.title_override.map(clean_name),
        focused_leaf: tab.focused_leaf.min(last),
        tree,
    }
}

fn sanitise_bounds(b: SavedBounds) -> Option<SavedBounds> {
    let finite = [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite());
    (finite && b.width > 0.0 && b.height > 0.0).then_some(b)
}

fn sanitise(mut file: SessionFile) -> SessionFile {
    file.version = SESSION_VERSION;
    file.focused = file.focused.map(cut);
    file.windows = file
        .windows
        .into_iter()
        .filter(|w| !w.tabs.is_empty())
        .take(MAX_WINDOWS)
        .map(|w| {
            let tabs: Vec<TabEntry> = w
                .tabs
                .into_iter()
                .take(MAX_TABS_PER_WINDOW)
                .map(sanitise_tab)
                .collect();
            WindowEntry {
                key: cut(w.key),
                bounds: w.bounds.and_then(sanitise_bounds),
                active_tab: w.active_tab.min(tabs.len() - 1),
                tabs,
            }
        })
        .collect();
    file
}

fn from_v1(v1: BridgeSession) -> SessionFile {
    let saved_at = v1.windows.values().map(|w| w.saved_at).max().unwrap_or(0);
    let mut windows: Vec<WindowEntry> = v1
        .windows
        .into_iter()
        .map(|(key, w)| WindowEntry {
            key,
            bounds: None,
            active_tab: w.active_index,
            tabs: w
                .tabs
                .into_iter()
                .map(|t| TabEntry {
                    name: Some(t.name),
                    user_name: t.user_name,
                    title_override: None,
                    focused_leaf: 0,
                    tree: ShapeNode::leaf((!t.cwd.is_empty()).then_some(t.cwd)),
                })
                .collect(),
        })
        .collect();
    // The main window first, as Kimbo 1's restore picks it.
    windows.sort_by_key(|w| w.key != "main");
    SessionFile {
        version: SESSION_VERSION,
        windows,
        saved_at,
        focused: None,
    }
}

/// A session from file bytes: v2, or Kimbo 1's v1. `None` when the bytes are
/// over [`MAX_SESSION_JSON`], not JSON, or from a newer version.
pub fn parse(bytes: &[u8]) -> Option<SessionFile> {
    if bytes.len() > MAX_SESSION_JSON {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let file = match value.get("version")?.as_u64()? {
        1 => from_v1(serde_json::from_value(value).ok()?),
        2 => serde_json::from_value(value).ok()?,
        _ => return None,
    };
    Some(sanitise(file))
}

/// Pretty JSON for `file`, within [`MAX_SESSION_JSON`]. Too big: the later
/// windows lose their scrollback names first, then whole windows go (never
/// the first), then the first window's last tabs.
pub fn to_bytes(file: &SessionFile) -> Vec<u8> {
    let encode = |f: &SessionFile| serde_json::to_vec_pretty(f).unwrap_or_default();
    let mut out = encode(file);
    if out.len() <= MAX_SESSION_JSON {
        return out;
    }
    let mut f = file.clone();
    for i in (0..f.windows.len()).rev() {
        for t in &mut f.windows[i].tabs {
            t.tree.clear_scrollback();
        }
        out = encode(&f);
        if out.len() <= MAX_SESSION_JSON {
            return out;
        }
    }
    while f.windows.len() > 1 {
        f.windows.pop();
        out = encode(&f);
        if out.len() <= MAX_SESSION_JSON {
            return out;
        }
    }
    while out.len() > MAX_SESSION_JSON && f.windows.first().is_some_and(|w| w.tabs.len() > 1) {
        let w = &mut f.windows[0];
        w.tabs.pop();
        w.active_tab = w.active_tab.min(w.tabs.len() - 1);
        out = encode(&f);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(cwd: &str) -> ShapeNode {
        ShapeNode::Leaf {
            cwd: Some(cwd.into()),
            scrollback: None,
            claude: None,
        }
    }
    fn tab(tree: ShapeNode) -> TabEntry {
        TabEntry {
            name: Some("t".into()),
            user_name: None,
            title_override: None,
            focused_leaf: 0,
            tree,
        }
    }
    fn window(key: &str, tabs: Vec<TabEntry>) -> WindowEntry {
        WindowEntry {
            key: key.into(),
            bounds: None,
            active_tab: 0,
            tabs,
        }
    }
    fn file(windows: Vec<WindowEntry>) -> SessionFile {
        SessionFile {
            version: SESSION_VERSION,
            windows,
            saved_at: 7,
            focused: None,
        }
    }
    fn split(d: SplitDirection, ratio: f32, a: ShapeNode, b: ShapeNode) -> ShapeNode {
        ShapeNode::Split {
            direction: d,
            ratio,
            first: Box::new(a),
            second: Box::new(b),
        }
    }

    /// Names come from programs and the file: control and bidi characters
    /// are dropped before they reach the tab row, as for window titles.
    #[test]
    fn names_lose_control_and_bidi_characters() {
        let mut t = tab(leaf("/a"));
        t.name = Some("a\u{202E}b\x1b[31mc\u{2066}\n".into());
        t.user_name = Some("\u{200F}mine\t".into());
        t.title_override = Some("x\u{061C}y\u{7}".into());
        let raw = file(vec![window("main", vec![t])]);
        let s = parse(&serde_json::to_vec(&raw).unwrap()).expect("parses");
        let t = &s.windows[0].tabs[0];
        assert_eq!(t.name.as_deref(), Some("ab[31mc"));
        assert_eq!(t.user_name.as_deref(), Some("mine"));
        assert_eq!(t.title_override.as_deref(), Some("xy"));
    }

    /// A restored user name is cleaned as a rename is (trimmed, capped,
    /// controls and bidi dropped); nothing left means no name, so the tab
    /// shows its own label instead of a blank one.
    #[test]
    fn restored_user_names_clean_like_renames() {
        let named = |n: &str| {
            let mut t = tab(leaf("/a"));
            t.user_name = Some(n.into());
            t
        };
        let long = "y".repeat(100);
        let raw = file(vec![window(
            "main",
            vec![
                named("   "),
                named("\u{202E}\t \u{2066}"),
                named("  padded name  "),
                named(&long),
            ],
        )]);
        let s = parse(&serde_json::to_vec(&raw).unwrap()).expect("parses");
        let names: Vec<Option<&str>> = s.windows[0]
            .tabs
            .iter()
            .map(|t| t.user_name.as_deref())
            .collect();
        assert_eq!(names[0], None, "whitespace only");
        assert_eq!(names[1], None, "only controls and spaces");
        assert_eq!(names[2], Some("padded name"));
        assert_eq!(
            names[3].map(|n| n.chars().count()),
            Some(crate::names::TITLE_MAX_CHARS)
        );
    }

    #[test]
    fn reads_todays_v1() {
        let json = r#"{"version":1,"windows":{
          "win-2":{"tabs":[{"cwd":"/w","name":"w"}],"activeIndex":0,"savedAt":5},
          "main":{"tabs":[{"cwd":"/a","name":"a","userName":"Mine"},
                          {"cwd":null,"name":"b"},
                          {"cwd":"~/c","name":"c"}],"activeIndex":1,"savedAt":9}}}"#;
        let s = parse(json.as_bytes()).expect("v1 parses");
        assert_eq!(s.version, 2);
        assert_eq!(s.windows.len(), 2);
        let main = &s.windows[0];
        assert_eq!(main.key, "main");
        assert_eq!(main.active_tab, 1);
        assert_eq!(main.tabs.len(), 3);
        assert_eq!(main.tabs[0].name.as_deref(), Some("a"));
        assert_eq!(main.tabs[0].user_name.as_deref(), Some("Mine"));
        assert_eq!(main.tabs[0].tree, leaf("/a"));
        assert_eq!(main.tabs[1].tree, ShapeNode::leaf(None));
        assert_eq!(main.tabs[2].tree, leaf("~/c"));
        let w2 = &s.windows[1];
        assert_eq!(
            (w2.key.as_str(), w2.tabs.len(), w2.active_tab),
            ("win-2", 1, 0)
        );
        assert_eq!(w2.tabs[0].tree, leaf("/w"));
    }

    #[test]
    fn round_trips_v2() {
        let tree = split(
            SplitDirection::Right,
            0.3,
            ShapeNode::Leaf {
                cwd: Some("/a".into()),
                scrollback: Some("p-1.ksb".into()),
                claude: None,
            },
            split(
                SplitDirection::Down,
                0.7,
                leaf("/b"),
                ShapeNode::Leaf {
                    cwd: None,
                    scrollback: Some("p-3.ksb".into()),
                    claude: None,
                },
            ),
        );
        let mut t = tab(tree);
        t.focused_leaf = 2;
        t.user_name = Some("Build".into());
        t.title_override = Some("x".into());
        let mut w = window("main", vec![tab(leaf("/z")), t]);
        w.active_tab = 1;
        w.bounds = Some(SavedBounds {
            x: 10.0,
            y: 20.0,
            width: 900.0,
            height: 600.0,
            fullscreen: false,
        });
        let x = file(vec![w, window("win-2", vec![tab(leaf("~/q"))])]);
        assert_eq!(parse(&to_bytes(&x)), Some(x.clone()));
        let names: Vec<&str> = x.windows[0].tabs[1].tree.scrollback_names().collect();
        assert_eq!(names, ["p-1.ksb", "p-3.ksb"]);
        assert_eq!(x.windows[0].tabs[1].tree.leaves().len(), 3);
    }

    #[test]
    fn sanitises_hostile_input() {
        let mut deep = leaf("/deep");
        for _ in 0..40 {
            deep = split(SplitDirection::Right, 0.5, deep, leaf("/x"));
        }
        let wide = (0..40).fold(leaf("/wide"), |acc, _| {
            split(SplitDirection::Down, 0.5, acc, leaf("/y"))
        });
        let nan = split(SplitDirection::Right, f32::NAN, leaf("/a"), leaf("/b"));
        let hi = split(SplitDirection::Right, 4.0, leaf("/a"), leaf("/b"));
        let bad_leaves = split(
            SplitDirection::Right,
            0.5,
            ShapeNode::Leaf {
                cwd: Some("relative/dir".into()),
                scrollback: Some("../../x".into()),
                claude: None,
            },
            split(
                SplitDirection::Down,
                0.5,
                ShapeNode::Leaf {
                    cwd: Some("/a\0b".into()),
                    scrollback: Some("UPPER.ksb".into()),
                    claude: None,
                },
                ShapeNode::Leaf {
                    cwd: Some(format!("/{}", "a".repeat(5000))),
                    scrollback: Some("ok-1.ksb".into()),
                    claude: None,
                },
            ),
        );
        let mut tabs = vec![tab(deep), tab(wide), tab(nan), tab(hi), tab(bad_leaves)];
        tabs[4].focused_leaf = 99;
        tabs[4].name = Some("n".repeat(100));
        let mut w = window("main", tabs);
        w.active_tab = 99;
        w.bounds = Some(SavedBounds {
            x: 0.0,
            y: 0.0,
            width: f32::NAN,
            height: 10.0,
            fullscreen: false,
        });
        let raw = file(vec![w, window("win-2", vec![])]);
        let s = parse(&serde_json::to_vec(&raw).unwrap()).expect("parses");
        assert_eq!(s.windows.len(), 1, "the zero-tab window is dropped");
        let w = &s.windows[0];
        assert_eq!(w.active_tab, 4, "clamped to the last tab");
        assert_eq!(w.bounds, None);
        assert_eq!(w.tabs[0].tree, leaf("/deep"), "too deep: one leaf");
        assert_eq!(w.tabs[1].tree, leaf("/wide"), "too many leaves: one leaf");
        match &w.tabs[2].tree {
            ShapeNode::Split { ratio, .. } => assert_eq!(*ratio, 0.5),
            n => panic!("{n:?}"),
        }
        match &w.tabs[3].tree {
            ShapeNode::Split { ratio, .. } => assert_eq!(*ratio, MAX_RATIO),
            n => panic!("{n:?}"),
        }
        let t = &w.tabs[4];
        assert_eq!(t.focused_leaf, 2);
        assert_eq!(t.name.as_ref().unwrap().chars().count(), 64);
        let leaves: Vec<(Option<&str>, Option<&str>)> = t
            .tree
            .leaves()
            .into_iter()
            .map(|l| match l {
                ShapeNode::Leaf {
                    cwd, scrollback, ..
                } => (cwd.as_deref(), scrollback.as_deref()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            leaves,
            [(None, None), (None, None), (None, Some("ok-1.ksb"))]
        );
    }

    #[test]
    fn only_a_bare_uuid_survives_as_a_claude_session() {
        let id = "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d";
        let read = |saved: &str| {
            let json = serde_json::json!({
                "version": 2, "savedAt": 1,
                "windows": [{"key": "main", "activeTab": 0, "tabs": [
                    {"tree": {"kind": "leaf", "cwd": "/a", "claude": saved}}
                ]}],
            });
            let file = parse(json.to_string().as_bytes()).expect("a session");
            match &file.windows[0].tabs[0].tree {
                ShapeNode::Leaf { claude, .. } => claude.clone(),
                _ => unreachable!(),
            }
        };
        assert_eq!(read(id).as_deref(), Some(id));
        for bad in [
            "",
            "x'; true; '",
            "$(x)",
            "--continue",
            "-c",
            "../x",
            "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d\n",
            "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d; true",
            "d2c1d5a47f3a-4b8b-9bb3-1e5c6f9a3b2d-0000",
            "zzzzzzzz-7f3a-4b8b-9bb3-1e5c6f9a3b2d",
            &"a".repeat(200),
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn refuses_big_or_bad_files() {
        assert!(parse(&vec![b' '; MAX_SESSION_JSON + 1]).is_none());
        assert!(parse(b"{").is_none());
        assert!(parse(br#"{"version":3,"windows":[],"savedAt":0}"#).is_none());
        assert!(parse(br#"{"windows":[]}"#).is_none());
    }

    #[test]
    fn to_bytes_stays_under_the_cap() {
        let name = "n".repeat(64);
        let mk_tab = |w: usize, t: usize| {
            let l = |i: usize| ShapeNode::Leaf {
                cwd: Some(format!("/{}", "d".repeat(400))),
                scrollback: Some(format!("w{w}-t{t}-l{i}-{}.ksb", "s".repeat(50))),
                claude: None,
            };
            let mut tab = tab(split(
                SplitDirection::Right,
                0.5,
                split(SplitDirection::Down, 0.5, l(0), l(1)),
                split(SplitDirection::Down, 0.5, l(2), l(3)),
            ));
            tab.name = Some(name.clone());
            tab.user_name = Some(name.clone());
            tab.title_override = Some(name.clone());
            tab
        };
        let windows = (0..16)
            .map(|w| window(&format!("win-{w}"), (0..64).map(|t| mk_tab(w, t)).collect()))
            .collect();
        let x = file(windows);
        assert!(
            serde_json::to_vec_pretty(&x).unwrap().len() > MAX_SESSION_JSON,
            "the fixture is over the cap"
        );
        let bytes = to_bytes(&x);
        assert!(bytes.len() <= MAX_SESSION_JSON);
        let back = parse(&bytes).expect("still parses");
        assert_eq!(back.windows[0].key, "win-0", "the first window stays");
    }
}
