//! Claude Code: one row marked "Coming soon". The Claude block (plan 6)
//! adds today's rows; `UiPrefs` already keeps their values.

use gpui::prelude::*;
use gpui::{div, Context};

use super::{PageBody, Row, Section};
use crate::look::widgets::coming_soon_for;
use crate::settings_ui::SettingsView;

const INTEGRATION: &str = "Claude Code integration";

pub(super) struct Claude;

impl PageBody for Claude {
    fn sections(&mut self, _cx: &mut Context<SettingsView>) -> Vec<Section> {
        vec![Section {
            label: None,
            body: None,
            rows: vec![Row {
                title: INTEGRATION.into(),
                description: Some("HUD, notifications and branch handling.".into()),
                code: None,
                // The tag only: nothing to show or press yet.
                control: coming_soon_for(INTEGRATION, div()).into_any_element(),
            }],
            footer: None,
        }]
    }
}
