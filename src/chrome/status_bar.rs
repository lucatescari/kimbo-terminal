//! The status bar at the bottom of the window (spec 9): 28 px of `chrome`
//! under a 1 px `line`, Geist Mono 11 in `fg-3`. Left, the shell's name;
//! right, `pid <pid> · <cwd>` of the focused pane, real values only (parity
//! A8). The cwd is cut from the left so the right text never takes more
//! than half the bar.

use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Pixels};

use super::hairline;
use crate::look::metrics::{STATUS_BAR_HEIGHT, STATUS_PAD_X};
use crate::look::{text, Look, TokenKey};
use crate::tabs::PaneInfo;

/// The advance of one Geist Mono character at 11 px (0.6 em), what the cut
/// counts with. `tests/look_pixels.rs` checks it against the shaped font.
pub const MONO_META_ADVANCE: f32 = 6.6;

/// The separator between the pid and the cwd (and in the pane head).
pub const SEPARATOR: &str = "·";

/// The ellipsis a cut text starts with.
const ELLIPSIS: char = '…';

/// The HOME of this process, which `~` stands for.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `path` with `home` written as `~`; only a whole leading component
/// counts (`/Users/ab` is not under `/Users/a`).
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    if let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) {
        if rest.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// `text` cut from the left to at most `max_chars` characters, the cut
/// marked by a leading `…` (counted). Text that fits is unchanged.
pub fn cut_left(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let keep = max_chars - 1;
    let mut out = String::with_capacity(keep * 4 + 3);
    out.push(ELLIPSIS);
    out.extend(text.chars().skip(count - keep));
    out
}

/// The left and right text for `info`, uncut: the shell's name, and
/// `pid <pid> · <cwd with ~>` (only the pid while the cwd is unknown).
pub fn status_text(info: &PaneInfo, home: Option<&Path>) -> (String, String) {
    let pid = format!("pid {}", info.pid);
    let right = match &info.cwd {
        Some(cwd) => format!("{pid} {SEPARATOR} {}", tilde(cwd, home)),
        None => pid,
    };
    (info.shell.clone(), right)
}

/// How many characters the right text may have in a bar `width` wide:
/// half the bar, less the padding, in Geist Mono 11 advances.
pub fn right_max_chars(width: Pixels) -> usize {
    let room = f32::from(width) / 2.0 - STATUS_PAD_X;
    if room <= 0.0 {
        return 0;
    }
    (room / MONO_META_ADVANCE).floor() as usize
}

/// [`status_text`] as drawn in a bar `width` wide: the cwd is cut from the
/// left so the right text fits [`right_max_chars`]. With no room for even
/// the ellipsis, only the pid.
pub fn status_strings(info: &PaneInfo, width: Pixels, home: Option<&Path>) -> (String, String) {
    let (left, right) = status_text(info, home);
    let max = right_max_chars(width);
    if right.chars().count() <= max {
        return (left, right);
    }
    let pid = format!("pid {}", info.pid);
    let Some(cwd) = &info.cwd else {
        return (left, pid);
    };
    let prefix = format!("{pid} {SEPARATOR} ");
    let room = max.saturating_sub(prefix.chars().count());
    if room == 0 {
        return (left, pid);
    }
    (
        left,
        format!("{prefix}{}", cut_left(&tilde(cwd, home), room)),
    )
}

/// The bar (with its line above) showing `strings` (from
/// [`status_strings`]); an empty bar for `None` (no terminal).
pub fn status_bar_with(strings: Option<&(String, String)>, look: &Look) -> AnyElement {
    let fg3 = look.color(TokenKey::Fg3);
    let bar = text::mono_meta(div())
        .debug_selector(|| "status-bar".into())
        .flex_none()
        .w_full()
        .h(px(STATUS_BAR_HEIGHT))
        .px(px(STATUS_PAD_X))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(look.color(TokenKey::Chrome))
        .text_color(fg3);
    let bar = match strings {
        Some((left, right)) => bar
            .child(
                div()
                    .debug_selector(|| "status-left".into())
                    .flex_none()
                    .child(left.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "status-right".into())
                    .flex_none()
                    .whitespace_nowrap()
                    .child(right.clone()),
            ),
        None => bar,
    };
    div()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .child(hairline(look))
        .child(bar)
        .into_any_element()
}

/// The status bar for `info` in a window `width` wide.
pub fn status_bar(info: &PaneInfo, width: Pixels, look: &Look) -> AnyElement {
    let strings = status_strings(info, width, home().as_deref());
    status_bar_with(Some(&strings), look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn tilde_replaces_home_prefix_only() {
        let home = Some(Path::new("/Users/a"));
        assert_eq!(tilde(Path::new("/Users/a/demo-app"), home), "~/demo-app");
        assert_eq!(tilde(Path::new("/Users/ab/x"), home), "/Users/ab/x");
        assert_eq!(tilde(Path::new("/Users/a"), home), "~");
        assert_eq!(
            tilde(Path::new("/Users/a/demo-app"), None),
            "/Users/a/demo-app"
        );
    }

    #[test]
    fn cut_left_keeps_the_end() {
        let cut = cut_left("~/a/very/long/path", 10);
        assert_eq!(cut, "…long/path");
        assert_eq!(
            cut.chars().count(),
            10,
            "10 characters, the ellipsis included"
        );
        assert_eq!(cut_left("~/demo", 10), "~/demo");
        assert_eq!(
            cut_left("~/demo-app", 10),
            "~/demo-app",
            "exactly the limit"
        );
        assert_eq!(cut_left("~/demo-app", 1), "…");
    }

    #[test]
    fn status_text_uses_real_values() {
        let home = Path::new("/Users/a");
        let mut info = PaneInfo {
            number: 1,
            shell: "zsh".into(),
            pid: 4242,
            cwd: Some(PathBuf::from("/Users/a/demo-app")),
        };
        assert_eq!(
            status_text(&info, Some(home)),
            ("zsh".to_string(), "pid 4242 · ~/demo-app".to_string())
        );
        info.cwd = None;
        assert_eq!(
            status_text(&info, Some(home)),
            ("zsh".to_string(), "pid 4242".to_string())
        );
    }

    /// The right text never exceeds half the bar: the cwd is cut from the
    /// left, the pid always stays whole.
    #[test]
    fn right_text_fits_half_the_bar() {
        let home = Path::new("/Users/a");
        let info = PaneInfo {
            number: 1,
            shell: "zsh".into(),
            pid: 4242,
            cwd: Some(PathBuf::from(
                "/Users/a/projects/some/deeply/nested/demo-app",
            )),
        };
        // (300 / 2 - 14) / 6.6 = 20.6: 20 characters.
        assert_eq!(right_max_chars(px(300.0)), 20);
        let (_, right) = status_strings(&info, px(300.0), Some(home));
        assert_eq!(right, "pid 4242 · …demo-app");
        assert_eq!(right.chars().count(), 20);
        // Wide enough: unchanged.
        let (_, right) = status_strings(&info, px(1280.0), Some(home));
        assert_eq!(right, "pid 4242 · ~/projects/some/deeply/nested/demo-app");
        // No room for the cwd: the pid alone.
        let (_, right) = status_strings(&info, px(100.0), Some(home));
        assert_eq!(right, "pid 4242");
    }
}
