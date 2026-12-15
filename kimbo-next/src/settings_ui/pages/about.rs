//! About: the app's name, version and tagline, the update controls
//! ("Coming soon": the updates block adds them) and today's links.

use gpui::prelude::*;
use gpui::{div, px, App, Context, FocusHandle, FontWeight, SharedString, Window};

use super::{PageBody, Row, Section};
use crate::look::widgets::{button, chips, coming_soon_for, switch, ButtonKind};
use crate::look::{self, text, TokenKey};
use crate::settings;
use crate::settings_ui::SettingsView;
use crate::version;

const REPO: &str = "https://github.com/lucatescari/kimbo-terminal";
const TAGLINE: &str = "A fast, themeable terminal with a brain.";
const CHANNEL: &str = "Update channel";
const UPDATES: &str = "Updates";
const AUTO_UPDATE: &str = "Auto-update";
const UNSTABLE_NOTE: &str = "Unstable builds are preview releases and may be rough.";
const BUTTON_HEIGHT: f32 = 32.0;
const LINKS_GAP: f32 = 8.0;
/// The logo tile, as the welcome's.
const LOGO: f32 = 44.0;
const LOGO_RADIUS: f32 = 12.0;
const LOGO_TEXT: f32 = 14.0;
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
        let logo = text::mono(div())
            .debug_selector(|| "about-logo".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(LOGO))
            .rounded(px(LOGO_RADIUS))
            .bg(look.color(TokenKey::Accent))
            .text_size(px(LOGO_TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(look.color(TokenKey::OnAccent))
            .child(">_<");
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
        .disabled(true);
        let check = button(
            "about-check-updates",
            "Check for updates",
            ButtonKind::Secondary,
            BUTTON_HEIGHT,
        )
        .disabled(true);
        let auto = switch(
            "about-auto-update",
            current.config.updates.auto_check,
            true,
            AUTO_UPDATE,
        );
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
                    row(
                        CHANNEL,
                        (channel == Channel::Unstable).then_some(UNSTABLE_NOTE),
                        coming_soon_for(CHANNEL, chips).into_any_element(),
                    ),
                    row(
                        UPDATES,
                        Some("Last checked when you opened this panel."),
                        coming_soon_for(UPDATES, check).into_any_element(),
                    ),
                    row(
                        AUTO_UPDATE,
                        None,
                        coming_soon_for(AUTO_UPDATE, auto).into_any_element(),
                    ),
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
    fn value_shown(&self, label: &str, _cx: &App) -> Option<String> {
        match label {
            "about-name" => Some(crate::APP_NAME.to_string()),
            "about-version" => Some(self.version.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_label_follows_todays_rule() {
        assert_eq!(build_label("0.1.4", None), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("")), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("unknown")), "0.1.4");
        assert_eq!(build_label("0.1.4", Some("a2fnd4f")), "0.1.4 (a2fnd4f)");
    }
}
