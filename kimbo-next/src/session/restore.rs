//! Restoring a saved session at launch: what a restored pane is fed before
//! its shell starts ([`replay_bytes`]), where its shell starts
//! ([`leaf_dir`]), where a restored window goes ([`fit_bounds`]), and the
//! clean up of temp files a cut off save left ([`sweep_stale_tmp`]).
//!
//! A scrollback file is untrusted: anyone who can write own `sessions/`
//! can put anything in it, and the CRC only catches damage. So the bytes
//! are filtered before the engine sees them ([`sanitise_replay`]): only
//! printable text, CR, LF, SGR colours and OSC 8 links pass, which is all
//! the serialiser writes. No query (so no reply), no mode change, no
//! title, no clipboard write, no cursor move. On top of that
//! `Pane::spawn` drops any reply or event the replay still makes.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::{px, size, Bounds, Pixels};

use super::ansi::MAX_URI_BYTES;
use super::model::SavedBounds;
use super::scrollback_file::SESSIONS_DIR;
use crate::data::DataPaths;

/// The most panes one launch restores, all windows together (ruling,
/// 2026-12-15): a damaged or hostile session.json cannot start thousands
/// of shells. Panes past it are not spawned.
pub const MAX_RESTORED_PANES: usize = 256;

/// `tree` with only its first `*left` leaves (tree order), taking them
/// off `*left`: a split that loses one side becomes the side kept. `None`
/// when no leaf is left.
pub fn keep_leaves(tree: &super::ShapeNode, left: &mut usize) -> Option<super::ShapeNode> {
    use super::ShapeNode;
    match tree {
        ShapeNode::Leaf { .. } => {
            if *left == 0 {
                return None;
            }
            *left -= 1;
            Some(tree.clone())
        }
        ShapeNode::Split {
            direction,
            ratio,
            first,
            second,
        } => match (keep_leaves(first, left), keep_leaves(second, left)) {
            (Some(a), Some(b)) => Some(ShapeNode::Split {
                direction: *direction,
                ratio: *ratio,
                first: Box::new(a),
                second: Box::new(b),
            }),
            (Some(one), None) | (None, Some(one)) => Some(one),
            (None, None) => None,
        },
    }
}

/// Logs, once per launch, that the session holds more panes than
/// [`MAX_RESTORED_PANES`] allows.
pub fn note_pane_cap() {
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        log::warn!("restore: the session has more panes than {MAX_RESTORED_PANES}; the rest are not opened");
    });
}

/// Written under a restored pane's scrollback (decision 9).
pub const RESTORED_SEPARATOR: &str =
    "\r\n\x1b[38;5;245m─── restored from last session ───\x1b[0m\r\n";

/// A saved window must show at least this much (each way) on a display
/// to open where it was (decision 10).
pub const MIN_VISIBLE: f32 = 100.0;

/// A temp file in own `sessions/` older than this is left from a save that
/// never finished, and goes at startup.
pub const STALE_TMP_AGE: Duration = Duration::from_secs(60 * 60);

/// The longest SGR parameter list kept; longer ones are dropped.
const MAX_SGR_PARAMS: usize = 128;
/// The longest OSC string read; longer ones are dropped whole.
const MAX_OSC: usize = MAX_URI_BYTES + 512;
/// The longest Claude session id put in a resume hint.
const MAX_RESUME_ID: usize = 64;

/// What a restored pane's engine is fed before its shell starts: the
/// scrollback (filtered by [`sanitise_replay`], then every style and link
/// reset), then `separator`, then the resume hint when `resume_uuid` is a
/// plain id. `None` when there is no scrollback and no hint: a pane that
/// had nothing gets no separator either (decision 9).
pub fn replay_bytes(
    scrollback: Option<Vec<u8>>,
    separator: &str,
    resume_uuid: Option<&str>,
) -> Option<Vec<u8>> {
    let scrollback = scrollback.filter(|s| !s.is_empty());
    let hint = resume_uuid.and_then(resume_hint);
    if scrollback.is_none() && hint.is_none() {
        return None;
    }
    let mut out = Vec::new();
    if let Some(bytes) = scrollback {
        out = sanitise_replay(&bytes);
        out.extend_from_slice(b"\x1b[0m\x1b]8;;\x1b\\");
        out.extend_from_slice(separator.as_bytes());
    }
    if let Some(hint) = hint {
        out.extend_from_slice(hint.as_bytes());
    }
    Some(out)
}

/// Today's resume hint line, for an id of `[0-9A-Za-z-]` only.
fn resume_hint(uuid: &str) -> Option<String> {
    let ok = !uuid.is_empty()
        && uuid.len() <= MAX_RESUME_ID
        && uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| {
        format!(
            "\x1b[38;5;245m   ↳ claude was running here · resume: claude --resume {uuid}\x1b[0m\r\n"
        )
    })
}

enum State {
    Text,
    Esc,
    Csi { params: String, ok: bool },
    Osc { body: String, ok: bool },
    OscEsc { body: String, ok: bool },
}

/// The bytes of a saved scrollback that are safe to replay: printable
/// text (invalid UTF-8 becomes U+FFFD), CR and LF, `CSI <digits ; :> m`
/// (colours and styles) and OSC 8 links whose URI is at most
/// [`MAX_URI_BYTES`] without control characters (written back with ST).
/// Every other control character, escape or control sequence is dropped
/// whole, an unfinished one at the end included.
pub fn sanitise_replay(bytes: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut state = State::Text;
    for c in text.chars() {
        state = match state {
            State::Text => match c {
                '\x1b' => State::Esc,
                '\r' | '\n' => {
                    out.push(c);
                    State::Text
                }
                c if c.is_control() => State::Text,
                c => {
                    out.push(c);
                    State::Text
                }
            },
            State::Esc => match c {
                '[' => State::Csi {
                    params: String::new(),
                    ok: true,
                },
                ']' => State::Osc {
                    body: String::new(),
                    ok: true,
                },
                '\x1b' => State::Esc,
                // Any other escape (charset, keypad, reset, DCS start...)
                // is dropped with its one following character.
                _ => State::Text,
            },
            State::Csi { mut params, ok } => match c {
                '0'..='9' | ';' | ':' => {
                    params.push(c);
                    let ok = ok && params.len() <= MAX_SGR_PARAMS;
                    State::Csi { params, ok }
                }
                // Private markers and intermediates: not an SGR.
                '\x20'..='\x3f' => State::Csi { params, ok: false },
                '\x1b' => State::Esc,
                '\x40'..='\x7e' => {
                    if ok && c == 'm' {
                        out.push_str("\x1b[");
                        out.push_str(&params);
                        out.push('m');
                    }
                    State::Text
                }
                // A control or non-ASCII character ends it, dropped.
                _ => State::Text,
            },
            State::Osc { mut body, ok } => match c {
                '\x07' => {
                    push_link(&mut out, &body, ok);
                    State::Text
                }
                '\x1b' => State::OscEsc { body, ok },
                c => {
                    let ok = ok && !c.is_control() && body.len() < MAX_OSC;
                    if ok {
                        body.push(c);
                    }
                    State::Osc { body, ok }
                }
            },
            State::OscEsc { body, ok } => match c {
                '\\' => {
                    push_link(&mut out, &body, ok);
                    State::Text
                }
                // An escape that is not ST ends the string unread and
                // starts a sequence of its own.
                '[' => State::Csi {
                    params: String::new(),
                    ok: true,
                },
                ']' => State::Osc {
                    body: String::new(),
                    ok: true,
                },
                '\x1b' => State::Esc,
                _ => State::Text,
            },
        };
    }
    out.into_bytes()
}

/// Writes OSC `body` back when it is a link (`8;<params>;<uri>`) that is
/// safe to keep.
fn push_link(out: &mut String, body: &str, ok: bool) {
    if !ok {
        return;
    }
    let Some(rest) = body.strip_prefix("8;") else {
        return;
    };
    let Some((params, uri)) = rest.split_once(';') else {
        return;
    };
    if uri.len() > MAX_URI_BYTES || uri.chars().any(char::is_control) {
        return;
    }
    out.push_str("\x1b]8;");
    out.push_str(params);
    out.push(';');
    out.push_str(uri);
    out.push_str("\x1b\\");
}

/// Where a restored leaf's shell starts: its saved folder (`~/` is
/// `home`) while that is an existing folder, else `home`, as today.
pub fn leaf_dir(cwd: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    let saved = cwd.and_then(|c| match c.strip_prefix("~/") {
        Some(rest) => home.map(|h| h.join(rest)),
        None => Some(PathBuf::from(c)),
    });
    saved
        .filter(|p| p.is_absolute() && p.is_dir())
        .or_else(|| home.map(Path::to_path_buf))
}

/// Where a window saved at `saved` opens: on the first of `displays`
/// (display, usable area; the primary first) that shows at least
/// [`MIN_VISIBLE`] of it each way, cut to that area's size and moved
/// inside it. `None` when no display does (a display that is gone, a
/// smaller one): the caller opens the default size, centred.
pub fn fit_bounds<T: Copy>(
    saved: &SavedBounds,
    displays: &[(T, Bounds<Pixels>)],
) -> Option<(T, Bounds<Pixels>)> {
    let wanted = Bounds::new(
        gpui::point(px(saved.x), px(saved.y)),
        size(px(saved.width), px(saved.height)),
    );
    for (id, visible) in displays {
        let shown = wanted.intersect(visible);
        if f32::from(shown.size.width) < MIN_VISIBLE || f32::from(shown.size.height) < MIN_VISIBLE {
            continue;
        }
        let size = size(
            wanted.size.width.min(visible.size.width),
            wanted.size.height.min(visible.size.height),
        );
        let x = wanted
            .origin
            .x
            .max(visible.origin.x)
            .min(visible.right() - size.width);
        let y = wanted
            .origin
            .y
            .max(visible.origin.y)
            .min(visible.bottom() - size.height);
        return Some((*id, Bounds::new(gpui::point(x, y), size)));
    }
    None
}

/// Removes the regular `*.tmp` files in own `sessions/` last changed more
/// than [`STALE_TMP_AGE`] before `now` (a save cut off by a crash or a
/// kill). Own folder only, through [`DataPaths::list_own`] and
/// [`DataPaths::remove_own`]: no folder, no symlink (neither listed nor
/// followed). Returns how many went.
pub fn sweep_stale_tmp(data: &DataPaths, now: SystemTime) -> usize {
    let names = match data.list_own(SESSIONS_DIR) {
        Ok(n) => n,
        Err(e) => {
            log::warn!("could not list {SESSIONS_DIR}: {e}");
            return 0;
        }
    };
    let mut removed = 0;
    for name in names.iter().filter(|n| n.ends_with(".tmp")) {
        let rel = format!("{SESSIONS_DIR}/{name}");
        let Some(path) = data.own_path(&rel) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > STALE_TMP_AGE);
        if !old {
            continue;
        }
        match data.remove_own(&rel) {
            Ok(()) => removed += 1,
            Err(e) => log::warn!("could not remove {name}: {e}"),
        }
    }
    removed
}

/// The bounds a window saves: where it is (or, in full screen, where it
/// goes back to), relative to its display as gpui gives them.
pub fn saved_bounds(bounds: gpui::WindowBounds) -> Option<SavedBounds> {
    let (b, fullscreen) = match bounds {
        gpui::WindowBounds::Windowed(b) | gpui::WindowBounds::Maximized(b) => (b, false),
        gpui::WindowBounds::Fullscreen(b) => (b, true),
    };
    let s = SavedBounds {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
        fullscreen,
    };
    let finite = [s.x, s.y, s.width, s.height].iter().all(|v| v.is_finite());
    (finite && s.width > 0.0 && s.height > 0.0).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_leaves_cuts_the_tree_to_its_first_leaves() {
        use crate::panes::SplitDirection;
        use crate::session::ShapeNode;
        let l = |c: &str| ShapeNode::leaf(Some(c.into()));
        let tree = ShapeNode::Split {
            direction: SplitDirection::Right,
            ratio: 0.3,
            first: Box::new(l("/a")),
            second: Box::new(ShapeNode::Split {
                direction: SplitDirection::Down,
                ratio: 0.6,
                first: Box::new(l("/b")),
                second: Box::new(l("/c")),
            }),
        };
        let mut left = 5;
        assert_eq!(keep_leaves(&tree, &mut left), Some(tree.clone()));
        assert_eq!(left, 2);
        let mut left = 2;
        let cut = keep_leaves(&tree, &mut left).unwrap();
        assert_eq!(left, 0);
        assert_eq!(
            cut,
            ShapeNode::Split {
                direction: SplitDirection::Right,
                ratio: 0.3,
                first: Box::new(l("/a")),
                second: Box::new(l("/b")),
            }
        );
        let mut left = 1;
        assert_eq!(keep_leaves(&tree, &mut left), Some(l("/a")));
        let mut left = 0;
        assert_eq!(keep_leaves(&tree, &mut left), None);
    }
    use crate::engine::conformance::row_text;
    use crate::engine::{EngineEvent, EngineKind};

    fn text(b: &[u8]) -> String {
        String::from_utf8_lossy(b).into_owned()
    }

    #[test]
    fn replay_is_scrollback_then_separator_then_hint() {
        let out = replay_bytes(Some(b"old\r\n".to_vec()), RESTORED_SEPARATOR, None).unwrap();
        assert_eq!(
            text(&out),
            format!("old\r\n\x1b[0m\x1b]8;;\x1b\\{RESTORED_SEPARATOR}")
        );
        let hint = replay_bytes(Some(b"x".to_vec()), RESTORED_SEPARATOR, Some("ab-12")).unwrap();
        assert!(text(&hint).ends_with(
            "\x1b[38;5;245m   ↳ claude was running here · resume: claude --resume ab-12\x1b[0m\r\n"
        ));
        assert_eq!(replay_bytes(None, RESTORED_SEPARATOR, None), None);
        assert_eq!(
            replay_bytes(Some(Vec::new()), RESTORED_SEPARATOR, None),
            None
        );
        // A hostile id gives no hint.
        assert_eq!(
            replay_bytes(None, RESTORED_SEPARATOR, Some("x\x1b]52;c;aGk=\x07")),
            None
        );
        let only_hint = replay_bytes(None, RESTORED_SEPARATOR, Some("u-1")).unwrap();
        assert!(!text(&only_hint).contains("restored from last session"));
    }

    #[test]
    fn sanitiser_keeps_text_colours_and_links_only() {
        let input = concat!(
            "plain \x1b[0;38;5;1mred\x1b[0m\r\n",
            "\x1b]8;id=1;https://example.com/a\x1b\\LINK\x1b]8;;\x07\r\n",
            "\x1b[6n\x1b[c\x1b]10;?\x07\x1b]52;c;cHduZWQ=\x07\x1b]0;title\x07",
            "\x1b[?1049h\x1b[?1000h\x1b[2J\x1b[H\x1bP+q544e\x1b\\\x1b(0\x07\x08\t",
            "\u{9b}6n\x1b]8;;javascript:\x01x\x07end",
        );
        let out = text(&sanitise_replay(input.as_bytes()));
        assert_eq!(
            out,
            concat!(
                "plain \x1b[0;38;5;1mred\x1b[0m\r\n",
                "\x1b]8;id=1;https://example.com/a\x1b\\LINK\x1b]8;;\x1b\\\r\n",
                // The DCS body and the charset designator's argument
                // stay as plain text once their escapes are dropped.
                "+q544e06nend",
            )
        );
        // An unfinished sequence at the end is dropped.
        assert_eq!(text(&sanitise_replay(b"ok\x1b]8;;https://x")), "ok");
        assert_eq!(text(&sanitise_replay(b"ok\x1b[31")), "ok");
    }

    /// The replay through a real engine: hostile bytes leave no reply, no
    /// event, no mode, and the text is there.
    #[test]
    fn hostile_replay_has_no_effect_beyond_text() {
        let hostile = b"before\r\n\x1b[6n\x1b[c\x1b]10;?\x07\x1b]52;c;cHduZWQ=\x07\x1b]2;owned\x07\x1b[?1049h\x1b[?1000h\x1b[?2004h\x07after";
        let bytes = replay_bytes(Some(hostile.to_vec()), RESTORED_SEPARATOR, None).unwrap();
        let mut engine = EngineKind::from_env().create(80, 24, 1000);
        engine.feed(&bytes);
        assert!(engine.take_pty_output().is_empty(), "no reply");
        let mut events: Vec<EngineEvent> = Vec::new();
        engine.drain_events(&mut events);
        assert!(events.is_empty(), "no event: {events:?}");
        assert!(!engine.alt_screen());
        let rows: Vec<String> = (0..24)
            .filter_map(|y| row_text(&*engine, y))
            .map(|r| r.trim_end().to_string())
            .collect();
        assert_eq!(rows[0], "before");
        assert_eq!(rows[1], "after");
        assert_eq!(rows[2], "─── restored from last session ───");
    }

    #[test]
    fn leaf_dir_falls_back_to_home() {
        let tmp = std::env::temp_dir();
        let home = Some(tmp.as_path());
        assert_eq!(leaf_dir(Some("/no/such/dir"), home), Some(tmp.clone()));
        assert_eq!(leaf_dir(None, home), Some(tmp.clone()));
        assert_eq!(leaf_dir(Some("relative/x"), home), Some(tmp.clone()));
        assert_eq!(leaf_dir(Some("/"), home), Some(PathBuf::from("/")));
        assert_eq!(leaf_dir(Some("~/"), home), Some(tmp.join("")));
        assert_eq!(leaf_dir(Some("/no/such"), None), None);
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(x), px(y)), size(px(w), px(h)))
    }
    fn saved(x: f32, y: f32, w: f32, h: f32) -> SavedBounds {
        SavedBounds {
            x,
            y,
            width: w,
            height: h,
            fullscreen: false,
        }
    }

    #[test]
    fn bounds_on_a_display_are_kept() {
        let d = [(1u8, rect(0.0, 25.0, 1440.0, 875.0))];
        assert_eq!(
            fit_bounds(&saved(100.0, 80.0, 900.0, 600.0), &d),
            Some((1, rect(100.0, 80.0, 900.0, 600.0)))
        );
    }

    #[test]
    fn bounds_from_a_display_that_is_gone_do_not_fit() {
        // Saved on a display right of this one; nothing of it is visible.
        let d = [(1u8, rect(0.0, 25.0, 1440.0, 875.0))];
        assert_eq!(fit_bounds(&saved(2000.0, 100.0, 900.0, 600.0), &d), None);
        // Only 50 px show: not enough.
        assert_eq!(fit_bounds(&saved(1390.0, 100.0, 900.0, 600.0), &d), None);
        // No display at all.
        assert_eq!(fit_bounds::<u8>(&saved(0.0, 0.0, 900.0, 600.0), &[]), None);
    }

    #[test]
    fn bounds_partly_off_are_moved_and_cut_onto_the_display() {
        let d = [(1u8, rect(0.0, 25.0, 1440.0, 875.0))];
        // 200 px show on the right: moved left inside.
        assert_eq!(
            fit_bounds(&saved(1240.0, 100.0, 900.0, 600.0), &d),
            Some((1, rect(540.0, 100.0, 900.0, 600.0)))
        );
        // Larger than the display: cut to it.
        assert_eq!(
            fit_bounds(&saved(-50.0, 0.0, 3000.0, 2000.0), &d),
            Some((1, rect(0.0, 25.0, 1440.0, 875.0)))
        );
        // The second display takes it when the first does not show it.
        let two = [
            (1u8, rect(0.0, 25.0, 800.0, 600.0)),
            (2u8, rect(0.0, 0.0, 2560.0, 1440.0)),
        ];
        assert_eq!(
            fit_bounds(&saved(1500.0, 900.0, 900.0, 400.0), &two),
            Some((2, rect(1500.0, 900.0, 900.0, 400.0)))
        );
    }

    #[test]
    fn stale_tmp_files_go_and_nothing_else() {
        let root =
            std::env::temp_dir().join(format!("kimbo-next-restore-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = DataPaths::from_home(&root);
        let dir = data.own_path(SESSIONS_DIR).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = root.join("Library/Application Support/kimbo");
        std::fs::create_dir_all(legacy.join(SESSIONS_DIR)).unwrap();
        let legacy_tmp = legacy.join(SESSIONS_DIR).join(".x.tmp");
        std::fs::write(&legacy_tmp, "legacy").unwrap();
        for n in [".a.ksb.1.tmp", "b.tmp", "fresh.tmp", "keep.ksb"] {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        std::fs::create_dir_all(dir.join("folder.tmp")).unwrap();
        std::os::unix::fs::symlink(&legacy_tmp, dir.join("link.tmp")).unwrap();
        // "Now" is two hours on, except for fresh.tmp, touched then.
        let now = SystemTime::now() + Duration::from_secs(2 * 3600);
        let fresh = std::fs::File::options()
            .write(true)
            .open(dir.join("fresh.tmp"))
            .unwrap();
        fresh.set_modified(now - Duration::from_secs(60)).unwrap();
        drop(fresh);

        assert_eq!(sweep_stale_tmp(&data, now), 2);
        assert!(!dir.join(".a.ksb.1.tmp").exists());
        assert!(!dir.join("b.tmp").exists());
        assert!(dir.join("fresh.tmp").exists(), "under an hour old");
        assert!(dir.join("keep.ksb").exists());
        assert!(dir.join("folder.tmp").is_dir());
        assert!(std::fs::symlink_metadata(dir.join("link.tmp")).is_ok());
        assert_eq!(std::fs::read_to_string(&legacy_tmp).unwrap(), "legacy");
        let _ = std::fs::remove_dir_all(&root);
    }
}
