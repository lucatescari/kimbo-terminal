//! The bundle files macOS reads before Kimbo's code runs. A program in a
//! terminal borrows the terminal's privacy permissions, so without these
//! keys macOS refuses the microphone to everything run in Kimbo (Claude
//! Code's voice mode) without ever asking the user.

use std::path::Path;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

/// The `<string>` right after `<key>{key}</key>`, if there is one.
fn string_value(plist: &str, key: &str) -> Option<String> {
    let after = plist
        .split_once(&format!("<key>{key}</key>"))?
        .1
        .trim_start();
    let rest = after.strip_prefix("<string>")?;
    Some(rest.split_once("</string>")?.0.to_string())
}

#[test]
fn both_info_plists_explain_the_microphone() {
    for rel in ["packaging/Info.plist", "packaging/kimbo/Info.plist"] {
        let text = string_value(&read(rel), "NSMicrophoneUsageDescription")
            .unwrap_or_else(|| panic!("{rel} has no NSMicrophoneUsageDescription"));
        assert!(!text.trim().is_empty(), "{rel}: empty microphone text");
        assert!(
            !text.contains('\u{2014}'),
            "{rel}: em dash in user-facing text"
        );
        assert!(
            !text.contains("Kimbo Next"),
            "{rel}: the crossover build may not say Next"
        );
    }
}

#[test]
fn hardened_runtime_entitlements_allow_audio_input() {
    let ents = read("packaging/entitlements.plist");
    let after = ents
        .split_once("<key>com.apple.security.device.audio-input</key>")
        .expect("entitlements.plist lacks com.apple.security.device.audio-input")
        .1;
    assert!(
        after.trim_start().starts_with("<true/>"),
        "audio-input is not true"
    );
}
