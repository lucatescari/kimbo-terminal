//! About: the app's name, version and tagline, the update controls (the
//! shared [`crate::updater::state`], so every window shows the same check
//! and download) and today's links.

use gpui::prelude::*;
use gpui::{div, px, App, Context, FocusHandle, SharedString, Window};

use super::{PageBody, Row, Section};
use crate::look::widgets::{button, chips, switch, ButtonKind, Probe};
use crate::look::{self, text, TokenKey};
use crate::settings;
use crate::settings_ui::SettingsView;
use crate::updater::download::Progress;
use crate::updater::state::{self as updater, UpdateUi};
use crate::updater::UpdateError;
use crate::version;

const REPO: &str = "https://github.com/lucatescari/kimbo-terminal";
const TAGLINE: &str = "A fast, themeable terminal with a brain.";
const CHANNEL: &str = "Update channel";
const UPDATES: &str = "Updates";
const AUTO_UPDATE: &str = "Auto-update";
const UNSTABLE_NOTE: &str = "Unstable builds are preview releases and may be rough.";
/// The preview's channel row (new copy).
/// The crossover build never shows it.
pub const PREVIEW_CHANNEL_NOTE: &str = if cfg!(feature = "crossover") {
    ""
} else {
    "Kimbo Next previews update from the next channel."
};
const RELEASES: &str = "Releases";
const PROGRESS_WIDTH: f32 = 120.0;
const PROGRESS_HEIGHT: f32 = 4.0;
const CONTROLS_GAP: f32 = 8.0;
const MB: f64 = 1_048_576.0;
const BUTTON_HEIGHT: f32 = 32.0;
const LINKS_GAP: f32 = 8.0;
/// The logo tile, as the welcome's.
const LOGO: f32 = 44.0;
const LOGO_RADIUS: f32 = 12.0;
const IDENTITY_GAP: f32 = 14.0;
const META_GAP: f32 = 2.0;

/// Label, kind and URL of each link button, in order.
const LINKS: [(&str, ButtonKind, &str); 6] = [
    ("GitHub repository", ButtonKind::Secondary, ""),
    (
        "Changelog",
        ButtonKind::Secondary,
        "/blob/main/CHANGELOG.md",
    ),
    (
        "Documentation",
        ButtonKind::Secondary,
        "/blob/main/README.md",
    ),
    ("Report an issue", ButtonKind::Secondary, "/issues/new"),
    ("License (MIT)", ButtonKind::Ghost, "/blob/main/LICENSE"),
    (
        "Font licenses (OFL)",
        ButtonKind::Ghost,
        "/blob/main/kimbo-next/THIRD_PARTY_NOTICES.md",
    ),
];

/// Today's `formatBuildLabel`: the version, with the build id after it
/// in brackets unless it is missing, empty or `unknown`.
pub fn build_label(version: &str, build_id: Option<&str>) -> String {
    match build_id.map(str::trim) {
        Some(id) if !id.is_empty() && id != "unknown" => format!("{version} ({id})"),
        _ => version.to_string(),
    }
}

fn mb(bytes: u64, decimals: usize) -> String {
    format!("{:.*} MB", decimals, bytes as f64 / MB)
}

fn percent(p: &Progress) -> Option<u64> {
    let total = p.total.filter(|t| *t > 0)?;
    Some((p.downloaded.saturating_mul(100) / total).min(100))
}

/// The Updates row's status line: try-kimbo-next's copy in the preview,
/// today's in the crossover build.
pub fn status_line(ui: &UpdateUi, current: &str, preview: bool) -> String {
    match ui {
        UpdateUi::Idle => "Click 'Check for updates' to check.".into(),
        UpdateUi::Checking if preview => "Checking for a preview\u{2026}".into(),
        UpdateUi::Checking => "Checking\u{2026}".into(),
        UpdateUi::UpToDate => "You're up to date.".into(),
        UpdateUi::Available(r) if preview => {
            format!(
                "{} {} is available. You have {current}.",
                crate::APP_NAME,
                r.version
            )
        }
        UpdateUi::Available(r) => format!("v{} is available.", r.version),
        UpdateUi::Downloading(p) => match (percent(p), p.total) {
            (Some(pct), Some(total)) if preview => format!(
                "Downloading {pct}%, {} of {}",
                mb(p.downloaded, 1),
                mb(total, 1)
            ),
            (Some(pct), _) => format!("Downloading {pct}%"),
            (None, _) if preview => format!("Downloading, {}", mb(p.downloaded, 1)),
            (None, _) => "Downloading\u{2026}".into(),
        },
        UpdateUi::Verifying => "Checking the download\u{2026}".into(),
        UpdateUi::Ready(_) if preview => "Checking the download\u{2026}".into(),
        UpdateUi::Ready(_) => "Installed, relaunching".into(),
        UpdateUi::Opened => format!(
            "The installer is open. Drag {} to Applications.",
            crate::APP_NAME
        ),
        UpdateUi::Failed(e) if preview => e.user_text(),
        UpdateUi::Failed(UpdateError::Offline(_) | UpdateError::Manifest(_)) => {
            "Couldn't check (offline?)".into()
        }
        UpdateUi::Failed(e) => format!("Update failed: {}", e.user_text()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Channel {
    Stable,
    Unstable,
}

pub(super) struct About {
    version: String,
    links_focus: Vec<FocusHandle>,
}

impl About {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let info = version::current();
        About {
            version: format!(
                "Version {}",
                build_label(&info.version, info.build_id.as_deref())
            ),
            links_focus: LINKS.iter().map(|_| cx.focus_handle()).collect(),
        }
    }

    fn identity(&self, cx: &App) -> gpui::AnyElement {
        let look = look::current(cx);
        let logo = crate::ui::app_icon(LOGO, LOGO_RADIUS)
            .debug_selector(|| "about-logo".into())
            .probe("about-logo");
        div()
            .flex()
            .items_center()
            .gap(px(IDENTITY_GAP))
            .child(logo)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(META_GAP))
                    .child(
                        text::body_medium(div())
                            .text_color(look.color(TokenKey::Fg))
                            .child(crate::APP_NAME),
                    )
                    .child(
                        text::mono_meta(div())
                            .text_color(look.color(TokenKey::Fg2))
                            .child(self.version.clone()),
                    )
                    .child(
                        text::desc(div())
                            .text_color(look.color(TokenKey::Fg2))
                            .child(TAGLINE),
                    ),
            )
            .into_any_element()
    }

    fn links(&self) -> gpui::AnyElement {
        div()
            .flex()
            .flex_wrap()
            .gap(px(LINKS_GAP))
            .children(LINKS.iter().zip(&self.links_focus).enumerate().map(
                |(n, ((label, kind, path), focus))| {
                    let url = format!("{REPO}{path}");
                    button(
                        SharedString::from(format!("about-link-{n}")),
                        *label,
                        *kind,
                        BUTTON_HEIGHT,
                    )
                    .track_focus(focus)
                    .on_click(move |_, cx| cx.open_url(&url))
                },
            ))
            .into_any_element()
    }
}

fn row(title: &'static str, description: Option<&'static str>, control: gpui::AnyElement) -> Row {
    Row {
        title: title.into(),
        description: description.map(Into::into),
        code: None,
        control,
    }
}

impl PageBody for About {
    fn sections(&mut self, cx: &mut Context<SettingsView>) -> Vec<Section> {
        let current = settings::current(cx).clone();
        let preview = !cfg!(feature = "crossover");
        let channel = if current.config.updates.channel == "unstable" {
            Channel::Unstable
        } else {
            Channel::Stable
        };
        let chips = chips(
            "about-channel",
            &[(Channel::Stable, "Stable"), (Channel::Unstable, "Unstable")],
            channel,
        )
        .aria_label(CHANNEL)
        .disabled(preview)
        .on_select(|picked, _, cx| {
            let value = if picked == Channel::Unstable {
                "unstable"
            } else {
                "stable"
            };
            settings::update(cx, |s| s.config.updates.channel = value.into());
        });
        let channel_control = crate::ui::dimmed(chips, preview);
        let channel_note = if preview {
            Some(PREVIEW_CHANNEL_NOTE)
        } else {
            (channel == Channel::Unstable).then_some(UNSTABLE_NOTE)
        };
        let auto = switch(
            "about-auto-update",
            current.config.updates.auto_check,
            false,
            AUTO_UPDATE,
        )
        .on_toggle(|on, _, cx| settings::update(cx, |s| s.config.updates.auto_check = on));
        let ui = updater::status(cx);
        let status = status_line(&ui, &updater::current_version(cx), preview);
        let page = crate::updater::channel(cx).page_url();
        let mut releases = div().flex().items_center().gap(px(CONTROLS_GAP)).child(
            button(
                "about-release-page",
                "Release page",
                ButtonKind::Ghost,
                BUTTON_HEIGHT,
            )
            .on_click(move |_, cx| cx.open_url(page)),
        );
        if crate::whats_new::available(cx) {
            releases = releases.child(
                button(
                    "about-whats-new",
                    "What's new",
                    ButtonKind::Ghost,
                    BUTTON_HEIGHT,
                )
                .on_click(|window, cx| crate::whats_new::open_latest(window.window_handle(), cx)),
            );
        }
        if !preview {
            releases = releases.child(
                button(
                    "about-reinstall",
                    "Reinstall latest stable",
                    ButtonKind::Ghost,
                    BUTTON_HEIGHT,
                )
                .disabled(ui.busy())
                .on_click(|_, cx| updater::reinstall_stable(cx)),
            );
        }
        vec![
            Section {
                label: None,
                body: Some(self.identity(cx)),
                rows: Vec::new(),
                footer: None,
            },
            Section {
                label: Some("Updates".into()),
                body: None,
                rows: vec![
                    row(CHANNEL, channel_note, channel_control),
                    Row {
                        title: UPDATES.into(),
                        description: Some(status.into()),
                        code: None,
                        control: update_controls(&ui, preview, cx),
                    },
                    row(AUTO_UPDATE, None, auto.into_any_element()),
                    row(RELEASES, None, releases.into_any_element()),
                ],
                footer: None,
            },
            Section {
                label: Some("Links".into()),
                body: Some(self.links()),
                rows: Vec::new(),
                footer: None,
            },
        ]
    }

    fn controls(&self, _cx: &App) -> Vec<(SharedString, FocusHandle)> {
        LINKS
            .iter()
            .zip(&self.links_focus)
            .map(|((label, _, _), focus)| (SharedString::from(*label), focus.clone()))
            .collect()
    }

    /// `about-name`, `about-version`: the identity's name and version.
    fn value_shown(&self, label: &str, cx: &App) -> Option<String> {
        match label {
            "about-update-status" => Some(status_line(
                &updater::status(cx),
                &updater::current_version(cx),
                !cfg!(feature = "crossover"),
            )),
            "about-name" => Some(crate::APP_NAME.to_string()),
            "about-version" => Some(self.version.clone()),
            _ => None,
        }
    }
}

/// The progress bar: `fraction` of it filled (`None`: unknown size, an
/// empty track).
fn progress_bar(fraction: Option<f32>, cx: &App) -> gpui::AnyElement {
    let look = look::current(cx);
    let fill = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
    div()
        .debug_selector(|| "about-update-progress".into())
        .flex_none()
        .w(px(PROGRESS_WIDTH))
        .h(px(PROGRESS_HEIGHT))
        .rounded(px(PROGRESS_HEIGHT / 2.0))
        .bg(look.color(TokenKey::Active))
        .child(
            div()
                .h_full()
                .w(px(PROGRESS_WIDTH * fill))
                .rounded(px(PROGRESS_HEIGHT / 2.0))
                .bg(look.color(TokenKey::Accent)),
        )
        .into_any_element()
}

/// The Updates row's buttons for the state shown, then Check for updates.
fn update_controls(ui: &UpdateUi, preview: bool, cx: &App) -> gpui::AnyElement {
    let mut row = div().flex().items_center().gap(px(CONTROLS_GAP));
    match ui {
        UpdateUi::Available(_) => {
            let label = if preview {
                "Download update"
            } else {
                "Download & install"
            };
            row = row.child(
                button("about-install", label, ButtonKind::Primary, BUTTON_HEIGHT)
                    .on_click(|_, cx| updater::start_install(cx)),
            );
        }
        UpdateUi::Downloading(p) => {
            row = row.child(progress_bar(percent(p).map(|n| n as f32 / 100.0), cx));
            row = row.child(
                button(
                    "about-cancel",
                    "Cancel",
                    ButtonKind::Secondary,
                    BUTTON_HEIGHT,
                )
                .on_click(|_, cx| updater::cancel(cx)),
            );
        }
        UpdateUi::Verifying | UpdateUi::Ready(_) => {
            row = row.child(progress_bar(Some(1.0), cx));
        }
        UpdateUi::Opened => {
            row = row.child(
                button(
                    "about-reveal",
                    "Show in Finder",
                    ButtonKind::Ghost,
                    BUTTON_HEIGHT,
                )
                .on_click(|_, cx| {
                    if let Some(path) = updater::opened_path(cx) {
                        cx.reveal_path(&path);
                    }
                }),
            );
        }
        UpdateUi::Failed(_) => {
            row = row.child(
                button(
                    "about-try-again",
                    "Try again",
                    ButtonKind::Secondary,
                    BUTTON_HEIGHT,
                )
                .on_click(|_, cx| updater::check(cx, true)),
            );
        }
        UpdateUi::Idle | UpdateUi::Checking | UpdateUi::UpToDate => {}
    }
    row.child(
        button(
            "about-check-updates",
            "Check for updates",
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .disabled(ui.busy())
        .on_click(|_, cx| updater::check(cx, true)),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines_follow_the_tables() {
        let p = |downloaded, total| UpdateUi::Downloading(Progress { downloaded, total });
        assert_eq!(
            status_line(&p(15_938_355, Some(42_991_616)), "0.1.4", true),
            "Downloading 37%, 15.2 MB of 41.0 MB"
        );
        assert_eq!(
            status_line(&p(15_938_355, None), "0.1.4", true),
            "Downloading, 15.2 MB"
        );
        assert_eq!(
            status_line(&p(15_938_355, Some(42_991_616)), "1.2.0", false),
            "Downloading 37%"
        );
        assert_eq!(
            status_line(&UpdateUi::Checking, "0.1.4", true),
            "Checking for a preview\u{2026}"
        );
        assert_eq!(
            status_line(&UpdateUi::Verifying, "0.1.4", true),
            "Checking the download\u{2026}"
        );
        assert_eq!(
            status_line(&UpdateUi::Opened, "0.1.4", true),
            format!(
                "The installer is open. Drag {} to Applications.",
                crate::APP_NAME
            )
        );
        let offline = UpdateUi::Failed(UpdateError::Offline("x".into()));
        assert_eq!(
            status_line(&offline, "0.1.4", true),
            "Couldn't check for the preview (offline?)"
        );
        assert_eq!(
            status_line(&offline, "1.2.0", false),
            "Couldn't check (offline?)"
        );
    }

    #[test]
    fn build_label_follows_todays_rule() {
        assert_eq!(build_label("0.1.4", None), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("")), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("unknown")), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("a2fnd4f")), "0.1.4 (a2fnd4f)");
    }
}
