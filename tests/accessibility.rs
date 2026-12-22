//! VoiceOver names for the window controls, the title bar buttons, the
//! terminal and the Kimbo badge.
//!
//! Each test opens real windows through a real gpui `Application` and
//! reads the accessibility tree the way the system does: it asks the
//! window's content view for `accessibilityChildren` and walks down,
//! reading `accessibilityRole` and `accessibilityTitle` of every element
//! (AccessKit maps a node's label to the title, which is the name
//! VoiceOver reads for a button).
//! Nothing here turns VoiceOver on or reads another process: the first
//! query to the view is what makes AccessKit (gpui's accessibility
//! backend) build the tree, exactly as the first query from an assistive
//! client does. A frame is then drawn with the tree active, so the walk
//! retries until the labels have arrived.
//!
//! Pressing uses `accessibilityPerformPress` on the element, the call
//! VoiceOver makes for "activate".
//!
//! `harness = false`: a real gpui `Application` must run on the main
//! thread (see `term_ime.rs`).

mod support;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, AsyncApp, WindowHandle};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSView;
use objc2_foundation::{NSArray, NSString};

use kimbo::{open_main_window, KimboWindow};

const TIMEOUT: Duration = Duration::from_secs(120);
const WAIT: Duration = Duration::from_secs(10);

const TESTS: [&str; 12] = [
    "window_controls_and_terminal_are_labelled",
    "split_button_press_adds_a_divider",
    "palette_is_exposed_to_voiceover",
    "settings_are_exposed_to_voiceover",
    "find_bar_is_exposed_to_voiceover",
    "settings_controls_are_exposed_to_voiceover",
    "toasts_are_status_nodes",
    "themes_are_exposed_to_voiceover",
    "confirm_dialog_is_exposed_to_voiceover",
    "claude_page_is_exposed_to_voiceover",
    "new_surfaces_are_labelled",
    "badges_are_labelled",
];

type TestResult = Result<(), String>;

/// One element of the accessibility tree: what a screen reader reads.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    role: String,
    label: String,
}

fn string(object: &AnyObject, selector_is_role: bool) -> String {
    // SAFETY: both selectors are NSAccessibility getters returning an
    // optional NSString (the role is a constant NSString too).
    let value: Option<Retained<NSString>> = unsafe {
        if selector_is_role {
            msg_send![object, accessibilityRole]
        } else {
            msg_send![object, accessibilityTitle]
        }
    };
    value.map(|s| s.to_string()).unwrap_or_default()
}

fn children(object: &AnyObject) -> Vec<Retained<AnyObject>> {
    // SAFETY: `accessibilityChildren` returns an optional NSArray of
    // accessibility elements.
    let array: Option<Retained<NSArray<AnyObject>>> =
        unsafe { msg_send![object, accessibilityChildren] };
    array.map(|a| a.to_vec()).unwrap_or_default()
}

/// Every element under `root` (not `root` itself), with the object to
/// press it through, depth first.
fn walk(root: &AnyObject) -> Vec<(Node, Retained<AnyObject>)> {
    let mut found = Vec::new();
    let mut stack: Vec<Retained<AnyObject>> = children(root);
    stack.reverse();
    while let Some(element) = stack.pop() {
        found.push((
            Node {
                role: string(&element, true),
                label: string(&element, false),
            },
            element.clone(),
        ));
        let mut below = children(&element);
        below.reverse();
        stack.extend(below);
        if found.len() > 500 {
            break;
        }
    }
    found
}

fn press(element: &AnyObject) -> bool {
    // SAFETY: `accessibilityPerformPress` returns BOOL.
    unsafe { msg_send![element, accessibilityPerformPress] }
}

async fn wait(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn open(cx: &mut AsyncApp) -> Result<(WindowHandle<KimboWindow>, Retained<NSView>), String> {
    let window = cx
        .update(open_main_window)
        .await
        .map_err(|e| format!("main window did not open: {e:#}"))?;
    let view = window
        .update(cx, |_, window, _| {
            support::appkit::ns_window(window)?
                .contentView()
                .ok_or_else(|| "the window has no content view".to_string())
        })
        .map_err(|e| format!("window closed: {e}"))??;
    Ok((window, view))
}

/// Keeps asking the view for its tree, redrawing between asks, until
/// `done` holds for what it returns or [`WAIT`] passes.
async fn tree_when(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
    done: impl Fn(&[(Node, Retained<AnyObject>)]) -> bool,
) -> Vec<(Node, Retained<AnyObject>)> {
    let deadline = Instant::now() + WAIT;
    loop {
        let tree = walk(view);
        if done(&tree) || Instant::now() > deadline {
            return tree;
        }
        window.update(cx, |_, window, _| window.refresh()).ok();
        wait(cx, 100).await;
    }
}

fn has(tree: &[(Node, Retained<AnyObject>)], role: &str, label: &str) -> bool {
    tree.iter().any(|(n, _)| n.role == role && n.label == label)
}

async fn window_controls_and_terminal_are_labelled(cx: &mut AsyncApp) -> TestResult {
    let (_main, _main_view) = open(cx).await?;
    // The window under test is a second one, so closing it through its
    // Close element leaves the app running.
    let (second, view) = open(cx).await?;
    let wanted = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, "AXButton", "Close")
            && has(tree, "AXButton", "Minimize")
            && has(tree, "AXButton", "Zoom")
            && has(tree, "AXButton", "Split pane")
            && has(tree, "AXButton", "Settings")
            && has(tree, "AXTextArea", "Terminal")
            && has(tree, "AXImage", "Kimbo")
    };
    let tree = tree_when(cx, second, &view, wanted).await;
    let seen: Vec<&Node> = tree.iter().map(|(n, _)| n).collect();
    if !wanted(&tree) {
        return Err(format!(
            "the accessibility tree lacks Close/Minimize/Zoom/Split pane/Settings buttons, a Terminal element or the Kimbo image; it holds {seen:?}"
        ));
    }

    // The badge turned off in the settings: its node goes too.
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = false;
        kimbo::look::install(cx, look);
    });
    let no_badge = |tree: &[(Node, Retained<AnyObject>)]| {
        !has(tree, "AXImage", "Kimbo") && has(tree, "AXTextArea", "Terminal")
    };
    let hidden = tree_when(cx, second, &view, no_badge).await;
    if !no_badge(&hidden) {
        let seen: Vec<&Node> = hidden.iter().map(|(n, _)| n).collect();
        return Err(format!(
            "with the mascot disabled the Kimbo image is still in the tree: {seen:?}"
        ));
    }
    let tree = tree_when(cx, second, &view, |tree| has(tree, "AXButton", "Close")).await;

    let (_, close) = tree
        .iter()
        .find(|(n, _)| n.role == "AXButton" && n.label == "Close")
        .expect("checked above");
    if !press(close) {
        return Err("accessibilityPerformPress on Close returned NO".into());
    }
    let deadline = Instant::now() + WAIT;
    loop {
        let open = cx.update(|cx| cx.windows().len());
        if open == 1 {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "pressing Close did not close the window: {open} windows remain"
            ));
        }
        wait(cx, 50).await;
    }
}

/// Pressing the Split pane button the way VoiceOver does splits the pane:
/// the tree then holds a divider and two terminals.
async fn split_button_press_adds_a_divider(cx: &mut AsyncApp) -> TestResult {
    let (window, view) = open(cx).await?;
    let tree = tree_when(cx, window, &view, |tree| {
        has(tree, "AXButton", "Split pane")
    })
    .await;
    let (_, split) = tree
        .iter()
        .find(|(n, _)| n.role == "AXButton" && n.label == "Split pane")
        .ok_or_else(|| "no Split pane button in the tree".to_string())?;
    if !press(split) {
        return Err("accessibilityPerformPress on Split pane returned NO".into());
    }
    let split_done = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, "AXSplitter", "Pane divider")
            && tree
                .iter()
                .filter(|(n, _)| n.role == "AXTextArea" && n.label == "Terminal")
                .count()
                == 2
    };
    let tree = tree_when(cx, window, &view, split_done).await;
    if split_done(&tree) {
        Ok(())
    } else {
        let seen: Vec<&Node> = tree.iter().map(|(n, _)| n).collect();
        Err(format!(
            "after pressing Split pane the tree lacks a Pane divider splitter and two terminals: {seen:?}"
        ))
    }
}

/// `accessibilityValue` as text (an NSString or an NSNumber's
/// description), empty when there is none.
fn value(object: &AnyObject) -> String {
    // SAFETY: `accessibilityValue` returns an optional object; every
    // object answers `description` with an NSString.
    unsafe {
        let value: Option<Retained<AnyObject>> = msg_send![object, accessibilityValue];
        value
            .map(|v| {
                let d: Retained<NSString> = msg_send![&*v, description];
                d.to_string()
            })
            .unwrap_or_default()
    }
}

/// `isAccessibilitySelected`.
fn selected(object: &AnyObject) -> bool {
    // SAFETY: an NSAccessibility getter returning BOOL.
    unsafe { msg_send![object, isAccessibilitySelected] }
}

fn find<'a>(
    tree: &'a [(Node, Retained<AnyObject>)],
    role: &str,
    label: &str,
) -> Option<&'a Retained<AnyObject>> {
    tree.iter()
        .find(|(n, _)| n.role == role && n.label == label)
        .map(|(_, e)| e)
}

/// After ⌘K the tree holds the palette: a dialog with the search field,
/// the mode tabs and the command list, its first option selected; typing
/// filters the list and the field reports the query as its value.
async fn palette_is_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::ToggleCommandPalette), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let labels: Vec<String> = kimbo::palette::model::commands()
        .iter()
        .map(|c| c.label.to_string())
        .collect();
    let dump = |tree: &[(Node, Retained<AnyObject>)]| -> String {
        tree.iter()
            .map(|(n, e)| format!("{}:{:?}={:?}", n.role, n.label, value(e)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // The options inside the list labelled `list`, in order.
    let options = |tree: &[(Node, Retained<AnyObject>)], list: &str| {
        find(tree, LIST_ROLE, list)
            .map(|l| {
                walk(l)
                    .into_iter()
                    .filter(|(n, _)| n.role == OPTION_ROLE)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let opened = |tree: &[(Node, Retained<AnyObject>)]| options(tree, "Commands").len() == 22;
    let tree = tree_when(cx, window, &view, opened).await;
    let dialog = find(&tree, DIALOG_ROLE, "Command palette")
        .ok_or_else(|| format!("no Command palette dialog: {}", dump(&tree)))?;
    let inside = walk(dialog);
    let field = find(&inside, "AXTextField", "Search commands")
        .ok_or_else(|| format!("no Search commands field in the dialog: {}", dump(&inside)))?;
    if !value(field).is_empty() {
        return Err(format!(
            "the field's value is {:?}, not empty",
            value(field)
        ));
    }
    let tabs = find(&inside, "AXTabGroup", "Palette mode")
        .ok_or_else(|| format!("no Palette mode tab group in the dialog: {}", dump(&inside)))?;
    let chips = walk(tabs);
    let chip_names: Vec<&str> = chips.iter().map(|(n, _)| n.label.as_str()).collect();
    if chip_names != ["Commands", "Projects", "Tabs", "Themes"] {
        return Err(format!("the mode tabs are {}", dump(&chips)));
    }
    let chip_selected: Vec<bool> = chips
        .iter()
        .map(|(_, e)| selected(e) || value(e) == "1")
        .collect();
    if chip_selected != [true, false, false, false] {
        return Err(format!(
            "Commands is not the one selected tab: {chip_selected:?}, {}",
            dump(&chips)
        ));
    }
    let opts = options(&inside, "Commands");
    let names: Vec<String> = opts.iter().map(|(n, _)| n.label.clone()).collect();
    if names != labels {
        return Err(format!("the list's options are {names:?}, not {labels:?}"));
    }
    let picked: Vec<usize> = (0..opts.len()).filter(|&i| selected(&opts[i].1)).collect();
    if picked != [0] {
        return Err(format!("selected options {picked:?}, not [0]"));
    }

    let gpui_view = window
        .update(cx, |_, window, _| support::appkit::gpui_view(window))
        .map_err(|e| format!("window closed: {e}"))??;
    support::ime::insert_text(&gpui_view, "tab");
    let filtered = |tree: &[(Node, Retained<AnyObject>)]| {
        options(tree, "Commands").len() == 6
            && find(tree, "AXTextField", "Search commands").is_some_and(|f| value(f) == "tab")
    };
    let tree = tree_when(cx, window, &view, filtered).await;
    if filtered(&tree) {
        Ok(())
    } else {
        Err(format!(
            "after typing tab the field's value and the 6 options are missing: {}",
            dump(&tree)
        ))
    }
}

/// After ⌘, the tree holds the Settings dialog: a navigation "Settings
/// sections" of nine items in `SettingsPage::ALL` order, the current page
/// (Appearance, the first page) selected, and a heading with the
/// page's name.
async fn settings_are_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    use kimbo::settings_ui::SettingsPage;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let dump = |tree: &[(Node, Retained<AnyObject>)]| -> String {
        tree.iter()
            .map(|(n, e)| format!("{}:{:?}={:?}", n.role, n.label, value(e)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let links = |tree: &[(Node, Retained<AnyObject>)]| -> Vec<(Node, Retained<AnyObject>)> {
        find(tree, DIALOG_ROLE, "Settings")
            .and_then(|d| {
                let inside = walk(d);
                inside
                    .iter()
                    .find(|(n, _)| n.role == NAV_ROLE && n.label == "Settings sections")
                    .map(|(_, nav)| walk(nav))
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|(n, _)| n.role == LINK_ROLE)
            .collect()
    };
    let opened = |tree: &[(Node, Retained<AnyObject>)]| {
        links(tree).len() == 9 && has(tree, HEADING_ROLE, "Appearance")
    };
    let tree = tree_when(cx, window, &view, opened).await;
    if !opened(&tree) {
        return Err(format!(
            "no Settings dialog with a Settings sections navigation of nine items and an Appearance heading: {}",
            dump(&tree)
        ));
    }
    let found = links(&tree);
    let names: Vec<&str> = found.iter().map(|(n, _)| n.label.as_str()).collect();
    let wanted: Vec<&str> = SettingsPage::ALL.iter().map(|p| p.label()).collect();
    if names != wanted {
        return Err(format!("the nav items are {names:?}, not {wanted:?}"));
    }
    let picked: Vec<&str> = found
        .iter()
        .filter(|(_, e)| selected(e) || value(e) == "1")
        .map(|(n, _)| n.label.as_str())
        .collect();
    if picked != ["Appearance"] {
        return Err(format!("selected nav items {picked:?}, not [Appearance]"));
    }
    Ok(())
}

/// After ⌘F the tree holds the find bar: a search group "Find in pane"
/// with the text field "Find in pane", the toggles "Match case" (off) and
/// "Regular expression", and the buttons "Previous match", "Next match"
/// and "Close find".
async fn find_bar_is_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::Find), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let dump = |tree: &[(Node, Retained<AnyObject>)]| -> String {
        tree.iter()
            .map(|(n, e)| format!("{}:{:?}={:?}", n.role, n.label, value(e)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let opened = |tree: &[(Node, Retained<AnyObject>)]| {
        find(tree, SEARCH_ROLE, "Find in pane").is_some_and(|bar| {
            walk(bar)
                .iter()
                .any(|(n, _)| n.role == "AXButton" && n.label == "Close find")
        })
    };
    let tree = tree_when(cx, window, &view, opened).await;
    let bar = find(&tree, SEARCH_ROLE, "Find in pane")
        .ok_or_else(|| format!("no Find in pane search group: {}", dump(&tree)))?;
    let inside = walk(bar);
    find(&inside, "AXTextField", "Find in pane")
        .ok_or_else(|| format!("no Find in pane field in the bar: {}", dump(&inside)))?;
    let case = find(&inside, TOGGLE_ROLE, "Match case")
        .ok_or_else(|| format!("no Match case toggle: {}", dump(&inside)))?;
    if value(case) != "0" {
        return Err(format!("Match case is not off: {:?}", value(case)));
    }
    find(&inside, TOGGLE_ROLE, "Regular expression")
        .ok_or_else(|| format!("no Regular expression toggle: {}", dump(&inside)))?;
    for label in ["Previous match", "Next match", "Close find"] {
        find(&inside, "AXButton", label)
            .ok_or_else(|| format!("no {label} button: {}", dump(&inside)))?;
    }
    Ok(())
}

/// A number attribute (`accessibilityMinValue`, `accessibilityMaxValue`)
/// as text, empty when there is none.
fn number(object: &AnyObject, max: bool) -> String {
    // SAFETY: both getters return an optional object; every object
    // answers `description` with an NSString.
    unsafe {
        let value: Option<Retained<AnyObject>> = if max {
            msg_send![object, accessibilityMaxValue]
        } else {
            msg_send![object, accessibilityMinValue]
        };
        value
            .map(|v| {
                let d: Retained<NSString> = msg_send![&*v, description];
                d.to_string()
            })
            .unwrap_or_default()
    }
}

fn dump(tree: &[(Node, Retained<AnyObject>)]) -> String {
    tree.iter()
        .map(|(n, e)| format!("{}:{:?}={:?}", n.role, n.label, value(e)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn show_page(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    page: kimbo::settings_ui::SettingsPage,
) -> TestResult {
    window
        .update(cx, |root, window, cx| {
            if let Some(view) = root.settings_view().cloned() {
                view.update(cx, |v, cx| v.set_page(page, window, cx));
            }
        })
        .map_err(|e| format!("window closed: {e}"))
}

/// The General page, shown: its switches and its two selects.
async fn general_page_is_labelled(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    // The defaults: every switch on but the bell sound and Alt.
    let switches = [
        ("Confirm before quitting with active panes", "1"),
        ("Show welcome on startup", "1"),
        ("Flash on bell", "1"),
        ("Play sound on bell", "0"),
        ("Notifications from programs", "1"),
        ("Let programs copy to the clipboard", "1"),
        ("Option key sends Alt", "0"),
        ("Ask before pasting several lines", "1"),
        ("Read Markdown files in Kimbo", "1"),
    ];
    let general = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, HEADING_ROLE, "General")
            && switches.iter().all(|(l, _)| has(tree, SWITCH_ROLE, l))
    };
    let tree = tree_when(cx, window, view, general).await;
    if !general(&tree) {
        return Err(format!(
            "no General page with its switches: {}",
            dump(&tree)
        ));
    }
    for (label, state) in switches {
        let switch = find(&tree, SWITCH_ROLE, label).expect("checked above");
        if value(switch) != state {
            return Err(format!(
                "the {label} switch reads {:?}, not {state:?}",
                value(switch)
            ));
        }
    }
    for label in ["Open on launch", "Default shell"] {
        find(&tree, COMBO_ROLE, label)
            .ok_or_else(|| format!("no {label} combo box: {}", dump(&tree)))?;
    }
    let launch = find(&tree, COMBO_ROLE, "Open on launch").expect("checked above");
    if value(launch) != "Restore last session" {
        return Err(format!(
            "Open on launch reads {:?}, not \"Restore last session\"",
            value(launch)
        ));
    }
    Ok(())
}

/// The Appearance page, shown: the Window rows, then the theme cards and the
/// density chips.
async fn appearance_page_is_labelled(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    let groups = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, RADIO_GROUP_ROLE, "Theme")
            && has(tree, RADIO_GROUP_ROLE, "Density")
            && has(tree, SWITCH_ROLE, "Transparent black background")
            && has(tree, SLIDER_ROLE, "Background opacity")
    };
    let tree = tree_when(cx, window, view, groups).await;
    // The Window rows (moved here from General): the switch is on by
    // default, and the opacity slider reads 100 % of 0 to 100.
    let transparent = find(&tree, SWITCH_ROLE, "Transparent black background")
        .ok_or_else(|| format!("no transparent black switch: {}", dump(&tree)))?;
    if value(transparent) != "1" {
        return Err(format!(
            "the Transparent black background switch reads {:?}, not \"1\"",
            value(transparent)
        ));
    }
    let slider = find(&tree, SLIDER_ROLE, "Background opacity").expect("checked above");
    // The value is the slider's value text (as the row shows it); the
    // range is numeric.
    let reading = (value(slider), number(slider, false), number(slider, true));
    if reading != ("100%".into(), "0".into(), "100".into()) {
        return Err(format!(
            "the opacity slider reads value, min, max {reading:?}, not (100%, 0, 100)"
        ));
    }
    themes_and_density_are_labelled(&tree)
}

/// The theme cards, their search and filter, and the density chips in `tree`.
fn themes_and_density_are_labelled(tree: &[(Node, Retained<AnyObject>)]) -> TestResult {
    let picked = |label: &str| -> Result<Vec<String>, String> {
        let group = find(tree, RADIO_GROUP_ROLE, label)
            .ok_or_else(|| format!("no {label} radio group: {}", dump(tree)))?;
        let inside = walk(group);
        let buttons: Vec<_> = inside.iter().filter(|(n, _)| n.role == LINK_ROLE).collect();
        if buttons.is_empty() {
            return Err(format!(
                "the {label} group has no radio buttons: {}",
                dump(&inside)
            ));
        }
        Ok(buttons
            .iter()
            .filter(|(_, e)| selected(e) || value(e) == "1")
            .map(|(n, _)| n.label.clone())
            .collect())
    };
    // Each card reads `<name>, <Dark|Light> theme, by <author>`; only the
    // active one is selected.
    let dark = kimbo_config::look::builtin("kimbo-dark").expect("built in");
    let want = if dark.author.is_empty() {
        "Kimbo Dark, Dark theme".to_string()
    } else {
        format!("Kimbo Dark, Dark theme, by {}", dark.author)
    };
    let theme = picked("Theme")?;
    if theme != [want.clone()] {
        return Err(format!("selected theme cards {theme:?}, not [{want}]"));
    }
    let light = kimbo_config::look::builtin("kimbo-light").expect("built in");
    let light_label = if light.author.is_empty() {
        "Kimbo Light, Light theme".to_string()
    } else {
        format!("Kimbo Light, Light theme, by {}", light.author)
    };
    find(tree, LINK_ROLE, &light_label)
        .ok_or_else(|| format!("no {light_label} card: {}", dump(tree)))?;
    find(tree, "AXTextField", "Search themes")
        .ok_or_else(|| format!("no Search themes field: {}", dump(tree)))?;
    let filter = find(tree, COMBO_ROLE, "Filter themes")
        .ok_or_else(|| format!("no Filter themes combo box: {}", dump(tree)))?;
    if value(filter) != "All themes" {
        return Err(format!(
            "Filter themes reads {:?}, not \"All themes\"",
            value(filter)
        ));
    }
    let density = picked("Density")?;
    if density != ["Comfortable"] {
        return Err(format!(
            "selected density chips {density:?}, not [Comfortable]"
        ));
    }
    Ok(())
}

/// The General page exposes its switches (labelled with their row titles,
/// with their on or off state) and the two selects as combo boxes.
/// Appearance exposes the theme cards as the radio group "Theme" with the
/// current theme selected (each card labelled with its name, base and
/// author), the theme search field and the filter combo box, the density
/// chips as the radio group "Density", and the opacity slider with its
/// value and range. After ⌘, closes the dialog, no settings node is
/// left.
async fn settings_controls_are_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    use kimbo::settings_ui::SettingsPage;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    show_page(cx, window, SettingsPage::General)?;
    general_page_is_labelled(cx, window, &view).await?;

    show_page(cx, window, SettingsPage::Appearance)?;
    appearance_page_is_labelled(cx, window, &view).await?;

    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let gone = |tree: &[(Node, Retained<AnyObject>)]| {
        !tree.iter().any(|(n, _)| {
            (n.role == DIALOG_ROLE && n.label == "Settings")
                || n.label == "Settings sections"
                || n.role == RADIO_GROUP_ROLE
                || n.role == SWITCH_ROLE
        })
    };
    let tree = tree_when(cx, window, &view, gone).await;
    if !gone(&tree) {
        return Err(format!("settings nodes remain after ⌘,: {}", dump(&tree)));
    }
    Ok(())
}

/// The Claude Code page: each switch is labelled with its row title and
/// reads its state, "Open it in" is a pop-up button reading the target,
/// Refresh is a button, and the hooks row's status is read by its text
/// ("Unknown" here: no installer runs in this test).
async fn claude_page_is_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    use kimbo::settings_ui::SettingsPage;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    show_page(cx, window, SettingsPage::ClaudeCode)?;
    let switches = [
        ("Show Claude HUD when claude is running", "1"),
        ("Show extended fields", "0"),
        ("Show subscription plan", "0"),
        ("Show Claude rate limits", "0"),
        ("Open branches and forks automatically", "1"),
        ("Notify on turn finished", "0"),
        ("Notify on permission needed", "0"),
        ("Play sound on macOS notification", "0"),
    ];
    let status = "Unknown";
    let page = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, HEADING_ROLE, "Claude Code")
            && switches.iter().all(|(l, _)| has(tree, SWITCH_ROLE, l))
            && has(tree, COMBO_ROLE, "Open it in")
            && has(tree, "AXButton", "Refresh")
            && tree.iter().any(|(n, _)| n.label == status)
    };
    let tree = tree_when(cx, window, &view, page).await;
    if !page(&tree) {
        return Err(format!(
            "no Claude Code page with its controls: {}",
            dump(&tree)
        ));
    }
    for (label, state) in switches {
        let switch = find(&tree, SWITCH_ROLE, label).expect("checked above");
        if value(switch) != state {
            return Err(format!(
                "the {label} switch reads {:?}, not {state:?}",
                value(switch)
            ));
        }
    }
    let target = find(&tree, COMBO_ROLE, "Open it in").expect("checked above");
    if value(target) != "Split side by side" {
        return Err(format!(
            "Open it in reads {:?}, not \"Split side by side\"",
            value(target)
        ));
    }
    Ok(())
}

/// A toast with a detail is a status node VoiceOver reads as
/// `<message>. <detail>`.
async fn toasts_are_status_nodes(cx: &mut AsyncApp) -> TestResult {
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    window
        .update(cx, |root, _, cx| {
            root.show_toast(
                kimbo::toast::Toast::success("Theme applied")
                    .detail("kimbo-dark")
                    .sticky(),
                cx,
            );
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let label = "Theme applied. kimbo-dark";
    let shown = |tree: &[(Node, Retained<AnyObject>)]| has(tree, STATUS_ROLE, label);
    let tree = tree_when(cx, window, &view, shown).await;
    if shown(&tree) {
        Ok(())
    } else {
        Err(format!("no status node {label:?}: {}", dump(&tree)))
    }
}

/// How AccessKit's macOS adapter maps the settings controls' roles.
const SWITCH_ROLE: &str = "AXCheckBox";
const SLIDER_ROLE: &str = "AXSlider";
/// A `Role::ComboBox` that takes no typing: macOS calls it a pop-up
/// button, as it does a native `<select>`.
const COMBO_ROLE: &str = "AXPopUpButton";
const RADIO_GROUP_ROLE: &str = "AXRadioGroup";
const STATUS_ROLE: &str = "AXGroup";

/// How AccessKit's macOS adapter maps the find bar's roles.
const SEARCH_ROLE: &str = "AXGroup";
const TOGGLE_ROLE: &str = "AXCheckBox";

/// How AccessKit's macOS adapter maps the Settings dialog's roles.
const NAV_ROLE: &str = "AXGroup";
/// A nav item is a `Role::Tab`, which macOS exposes as a radio button
/// whose value is 1 when it is the current page.
const LINK_ROLE: &str = "AXRadioButton";
const HEADING_ROLE: &str = "Heading";

/// A community index entry for [`themes_are_exposed_to_voiceover`].
fn gallery_entry(
    slug: &str,
    name: &str,
    kind: &str,
) -> kimbo_config::community::CommunityThemeEntry {
    kimbo_config::community::CommunityThemeEntry {
        slug: slug.into(),
        name: name.into(),
        theme_type: kind.into(),
        author: "@ada".into(),
        version: "1.0.0".into(),
        swatches: kimbo_config::community::ManifestSwatches {
            background: "#101010".into(),
            foreground: "#f0f0f0".into(),
            accent: "#33aa55".into(),
            cursor: "#f0f0f0".into(),
        },
        download_url: format!("https://raw.githubusercontent.com/x/y/main/{slug}.json"),
    }
}

/// The theme surfaces in the AX tree. Appearance: the radio
/// group "Theme" holds one radio button per installed theme, labelled
/// `<name>, <Dark|Light> theme[, by <author>]`; the group "Community
/// gallery" holds a group per community theme (a fake index, no network)
/// labelled the same way, each with its button `Install <name>`. The
/// palette's Themes tab (pressed as VoiceOver presses it) lists every
/// installed theme by name, the active one selected.
async fn themes_are_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    use kimbo::settings_ui::SettingsPage;
    use kimbo::themes::catalog::{self, FakeCatalog};
    let index = kimbo_config::community::CommunityIndex {
        generated: "2026-12-15".into(),
        themes: vec![
            gallery_entry("gallery-green", "Gallery Green", "dark"),
            gallery_entry("gallery-paper", "Gallery Paper", "light"),
        ],
    };
    cx.update(|cx| {
        catalog::init(
            cx,
            std::sync::Arc::new(FakeCatalog {
                index: Some(index),
                ..FakeCatalog::default()
            }),
        )
    });
    let result = themes_tree(cx, SettingsPage::Appearance).await;
    // The next tests see no community index, as before.
    cx.update(catalog::init_offline);
    result
}

/// The palette's Themes tab lists `names`, the active theme selected.
async fn palette_lists_themes(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
    names: Vec<String>,
) -> TestResult {
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::ToggleCommandPalette), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let tree = tree_when(cx, window, view, |tree| {
        has(tree, "AXRadioButton", "Themes")
    })
    .await;
    let chip = find(&tree, "AXRadioButton", "Themes")
        .ok_or_else(|| format!("no Themes tab in the palette: {}", dump(&tree)))?;
    if !press(chip) {
        return Err("the Themes tab refused the press".into());
    }
    let options = |tree: &[(Node, Retained<AnyObject>)]| {
        find(tree, LIST_ROLE, "Themes")
            .map(|l| {
                walk(l)
                    .into_iter()
                    .filter(|(n, _)| n.role == OPTION_ROLE)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let listed = |tree: &[(Node, Retained<AnyObject>)]| {
        options(tree)
            .iter()
            .map(|(n, _)| n.label.clone())
            .collect::<Vec<_>>()
            == names
    };
    let tree = tree_when(cx, window, view, listed).await;
    if !listed(&tree) {
        return Err(format!(
            "the palette's Themes list is not {names:?}: {}",
            dump(&tree)
        ));
    }
    let active = cx.update(|cx| kimbo::look::current(cx).theme.name.clone());
    let picked: Vec<String> = options(&tree)
        .into_iter()
        .filter(|(_, e)| selected(e))
        .map(|(n, _)| n.label)
        .collect();
    if picked != [active.clone()] {
        return Err(format!("selected theme rows {picked:?}, not [{active}]"));
    }
    Ok(())
}

async fn themes_tree(
    cx: &mut AsyncApp,
    appearance: kimbo::settings_ui::SettingsPage,
) -> TestResult {
    use kimbo::themes::library::ThemeLibrary;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    let installed: Vec<(String, String)> = cx.update(|cx| {
        ThemeLibrary::installed(cx)
            .iter()
            .map(|t| {
                let base = match t.base {
                    kimbo_config::look::Base::Light => "Light",
                    _ => "Dark",
                };
                let label = match t.author.as_deref().filter(|a| !a.is_empty()) {
                    Some(author) => format!("{}, {base} theme, by {author}", t.name),
                    None => format!("{}, {base} theme", t.name),
                };
                (t.name.clone(), label)
            })
            .collect()
    });
    if installed.len() < 2 {
        return Err(format!("setup: installed themes {installed:?}"));
    }

    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    show_page(cx, window, appearance)?;
    let gallery = [
        ("Gallery Green, Dark theme, by ada", "Install Gallery Green"),
        (
            "Gallery Paper, Light theme, by ada",
            "Install Gallery Paper",
        ),
    ];
    let shown = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, RADIO_GROUP_ROLE, "Theme")
            && has(tree, GROUP_ROLE, "Community gallery")
            && gallery.iter().all(|(_, b)| has(tree, "AXButton", b))
    };
    let tree = tree_when(cx, window, &view, shown).await;
    if !shown(&tree) {
        return Err(format!(
            "no Theme grid with the gallery's Install buttons: {}",
            dump(&tree)
        ));
    }
    let grid = find(&tree, RADIO_GROUP_ROLE, "Theme").expect("checked above");
    let cards: Vec<String> = walk(grid)
        .into_iter()
        .filter(|(n, _)| n.role == LINK_ROLE)
        .map(|(n, _)| n.label)
        .collect();
    let want: Vec<String> = installed.iter().map(|(_, l)| l.clone()).collect();
    if cards != want {
        return Err(format!(
            "the Theme grid's radio buttons are {cards:?}, not {want:?}"
        ));
    }
    let section = find(&tree, GROUP_ROLE, "Community gallery").expect("checked above");
    let inside = walk(section);
    for (card, button) in gallery {
        let card_el = find(&inside, GROUP_ROLE, card)
            .ok_or_else(|| format!("no gallery card {card:?}: {}", dump(&inside)))?;
        if !has(&walk(card_el), "AXButton", button) {
            return Err(format!(
                "the {card:?} card has no {button:?} button: {}",
                dump(&walk(card_el))
            ));
        }
    }
    window
        .update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(kimbo::OpenSettings), cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let _ = tree_when(cx, window, &view, |tree| {
        !has(tree, RADIO_GROUP_ROLE, "Theme")
    })
    .await;

    let names = installed.into_iter().map(|(n, _)| n).collect();
    palette_lists_themes(cx, window, &view, names).await?;
    Ok(())
}

const GROUP_ROLE: &str = "AXGroup";

/// How AccessKit's macOS adapter maps the palette's roles.
const DIALOG_ROLE: &str = "AXWindow";
const LIST_ROLE: &str = "AXList";
const OPTION_ROLE: &str = "AXStaticText";

/// The close question is a dialog named by its title, holding its body,
/// the `Don't ask again` checkbox and its two buttons; pressing the
/// checkbox the way VoiceOver does ticks it. A second window shows none.
async fn confirm_dialog_is_exposed_to_voiceover(cx: &mut AsyncApp) -> TestResult {
    let (other, other_view) = open(cx).await?;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    let copy = kimbo::confirm::copy_for(kimbo::confirm::ConfirmKind::ClosePane, &[]);
    let asked = window
        .update(cx, |root, win, cx| {
            root.confirm_close(copy, |_, _, _, _| {}, win, cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    if !asked {
        return Err("the dialog did not open".into());
    }
    let title = "Close pane?";
    let dialog_of = |tree: &[(Node, Retained<AnyObject>)]| {
        tree.iter()
            .find(|(n, _)| n.label == title)
            .map(|(_, e)| e.clone())
    };
    let complete = |tree: &[(Node, Retained<AnyObject>)]| {
        dialog_of(tree).is_some_and(|d| {
            let inner = walk(&d);
            has(&inner, "AXButton", "Cancel")
                && has(&inner, "AXButton", "Close")
                && has(&inner, SWITCH_ROLE, "Don't ask again")
        })
    };
    let tree = tree_when(cx, window, &view, complete).await;
    let Some(dialog) = dialog_of(&tree).filter(|_| complete(&tree)) else {
        return Err(format!("no complete dialog {title:?}: {}", dump(&tree)));
    };
    // AccessKit's macOS adapter maps `Role::Dialog` to a window with the
    // dialog subrole, which VoiceOver announces as a dialog.
    let role = string(&dialog, true);
    // SAFETY: `accessibilitySubrole` returns an optional NSString.
    let subrole: Option<Retained<NSString>> = unsafe { msg_send![&*dialog, accessibilitySubrole] };
    let subrole = subrole.map(|s| s.to_string()).unwrap_or_default();
    if (role.as_str(), subrole.as_str()) != ("AXWindow", "AXDialog") {
        return Err(format!("the dialog's role is {role} / {subrole}"));
    }
    let inner = walk(&dialog);
    let body = "A process is still running in this pane. Close it and terminate the process?";
    if !inner
        .iter()
        .any(|(n, e)| n.label == body || value(e) == body)
    {
        return Err(format!("no body in the dialog: {}", dump(&inner)));
    }
    let checkbox = inner
        .iter()
        .find(|(n, _)| n.role == SWITCH_ROLE && n.label == "Don't ask again")
        .map(|(_, e)| e.clone())
        .ok_or("no checkbox")?;
    if !press(&checkbox) {
        return Err("the checkbox refused the press".into());
    }
    let deadline = Instant::now() + WAIT;
    loop {
        let ticked = window
            .update(cx, |root, _, cx| {
                root.confirm().map(|c| c.read(cx).dont_ask_again())
            })
            .map_err(|e| format!("window closed: {e}"))?;
        if ticked == Some(true) {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("pressing the checkbox left it at {ticked:?}"));
        }
        window.update(cx, |_, window, _| window.refresh()).ok();
        wait(cx, 50).await;
    }
    let other_tree = walk(&other_view);
    if other_tree.iter().any(|(n, _)| n.label == title) {
        return Err("the other window shows the dialog".into());
    }
    let _ = other;
    Ok(())
}

/// The HUD strip, in this window's pane only.
async fn hud_strip_is_labelled(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
    other_view: &NSView,
) -> TestResult {
    use kimbo::claude::account::AccountInfo;
    use kimbo::claude::hud::{hud_segments, ClaudeStatus, HudPrefs};
    use kimbo::claude::monitor::{ClaudeMonitor, PaneClaude};

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let status = ClaudeStatus {
        session_id: "6523937f-34ba-4eec-b5f8-615d4958802f".into(),
        model: Some("claude-opus-5-5".into()),
        started_at_ms: now - 5 * 60_000,
        input_tokens: 1_000,
        output_tokens: 2_000,
        permission_mode: None,
        message_count: 1,
        tool_count: 0,
    };
    let account = AccountInfo {
        logged_in: true,
        email: Some("ada@example.com".into()),
        subscription_type: Some("max".into()),
    };
    let prefs = HudPrefs {
        enabled: true,
        extended: false,
        show_plan: false,
    };
    let segments = hud_segments(Some(&status), Some(&account), None, prefs, now)
        .ok_or("the fixture gives no strip")?;
    let pane = window
        .update(cx, |root, _, _| {
            let tabs = root.tabs();
            tabs.panes(tabs.active()).active()
        })
        .map_err(|e| format!("window closed: {e}"))?;
    cx.update(|cx| {
        ClaudeMonitor::show_for_test(
            cx,
            pane,
            Some(PaneClaude {
                status,
                segments: Some(segments),
            }),
        )
    });
    let hud = "Claude Code session";
    let strip_of = |tree: &[(Node, Retained<AnyObject>)]| {
        tree.iter()
            .find(|(n, _)| n.role == "AXGroup" && n.label == hud)
            .map(|(_, e)| e.clone())
    };
    let strip_complete = |tree: &[(Node, Retained<AnyObject>)]| {
        strip_of(tree).is_some_and(|s| {
            let inner = walk(&s);
            has(&inner, "AXButton", "Copy email") && has(&inner, "AXButton", "Copy resume command")
        })
    };
    let tree = tree_when(cx, window, view, strip_complete).await;
    if !strip_complete(&tree) {
        return Err(format!("no labelled HUD strip: {}", dump(&tree)));
    }
    if walk(other_view).iter().any(|(n, _)| n.label == hud) {
        return Err("the other window shows a HUD strip".into());
    }
    Ok(())
}

/// The mascot and its menu (a right click on the badge, through gpui's
/// input path).
async fn mascot_menu_is_labelled(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    let size = window
        .update(cx, |_, window, _| window.viewport_size())
        .map_err(|e| format!("window closed: {e}"))?;
    let corner = cx.update(|cx| kimbo::look::current(cx).mascot.corner);
    let origin = kimbo::look::badge::badge_origin(corner, size);
    let at = gpui::point(
        origin.x + gpui::px(kimbo::look::metrics::BADGE_WIDTH / 2.0),
        origin.y + gpui::px(kimbo::look::metrics::BADGE_HEIGHT / 2.0),
    );
    for input in [
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: gpui::MouseButton::Right,
            position: at,
            modifiers: gpui::Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: gpui::MouseButton::Right,
            position: at,
            modifiers: gpui::Modifiers::none(),
            click_count: 1,
        }),
    ] {
        // Not through the root view's update: the handlers update it.
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(input, cx);
        })
        .map_err(|e| format!("window closed: {e}"))?;
    }
    let mascot = |tree: &[(Node, Retained<AnyObject>)]| {
        has(tree, "AXImage", "Kimbo")
            && has(tree, "AXMenu", "Kimbo menu")
            && has(tree, "AXMenuItem", "Hide for this session")
            && has(tree, "AXMenuItem", "Kimbo settings\u{2026}")
    };
    let tree = tree_when(cx, window, view, mascot).await;
    if !mascot(&tree) {
        return Err(format!("no labelled mascot and menu: {}", dump(&tree)));
    }
    // Escape closes the menu (its own key, through the window).
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("a key"), cx);
    })
    .map_err(|e| format!("window closed: {e}"))?;
    Ok(())
}

/// The tab rename field reads the tab's name.
async fn rename_field_is_labelled(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    let name = window
        .update(cx, |root, window, cx| {
            root.start_rename(0, window, cx);
            root.tabs().label(0)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    let field = |tree: &[(Node, Retained<AnyObject>)]| {
        find(tree, "AXTextField", "Tab name").is_some_and(|f| value(f) == name)
    };
    let tree = tree_when(cx, window, view, field).await;
    if !field(&tree) {
        return Err(format!(
            "no text field \"Tab name\" reading {name:?}: {}",
            dump(&tree)
        ));
    }
    window
        .update(cx, |root, window, cx| root.cancel_rename(window, cx))
        .map_err(|e| format!("window closed: {e}"))?;
    Ok(())
}

/// No node for the scrollbar: history, a scroll back, a frame that draws the
/// thumb.
async fn scrollbar_is_decorative(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    let term = window
        .update(cx, |root, _, _| root.terminal().cloned())
        .map_err(|e| format!("window closed: {e}"))?
        .ok_or("no terminal")?;
    term.update(cx, |v, cx| {
        v.send_input(
            b"i=0; while [ $i -lt 200 ]; do echo line $i; i=$((i+1)); done\n",
            cx,
        )
    });
    let deadline = Instant::now() + WAIT;
    loop {
        let history = term.read_with(cx, |v, _| v.pane().engine().history_len());
        if history > 50 {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("only {history} rows of history"));
        }
        wait(cx, 50).await;
    }
    term.update(cx, |v, cx| {
        v.scroll_lines(20);
        cx.notify();
    });
    let deadline = Instant::now() + WAIT;
    while term.read_with(cx, |v, _| v.drawn_scrollbar().is_none()) {
        if Instant::now() > deadline {
            return Err("the scrollbar was never drawn".into());
        }
        window.update(cx, |_, window, _| window.refresh()).ok();
        wait(cx, 20).await;
    }
    let tree = walk(view);
    if let Some((n, _)) = tree
        .iter()
        .find(|(n, _)| n.role == "AXScrollBar" || n.label.to_lowercase().contains("scroll"))
    {
        return Err(format!("the scrollbar is exposed as {n:?}"));
    }
    Ok(())
}

/// The quit question is a dialog with its checkbox and its two buttons.
async fn quit_question_is_a_dialog(
    cx: &mut AsyncApp,
    window: WindowHandle<KimboWindow>,
    view: &NSView,
) -> TestResult {
    let copy = kimbo::confirm::copy_for(kimbo::confirm::ConfirmKind::Quit, &[]);
    let title = copy.title.clone();
    let asked = window
        .update(cx, |root, win, cx| {
            root.confirm_close(copy, |_, _, _, _| {}, win, cx)
        })
        .map_err(|e| format!("window closed: {e}"))?;
    if !asked {
        return Err("the quit dialog did not open".into());
    }
    let dialog_of = |tree: &[(Node, Retained<AnyObject>)]| {
        tree.iter()
            .find(|(n, _)| n.label == title)
            .map(|(_, e)| e.clone())
    };
    let complete = |tree: &[(Node, Retained<AnyObject>)]| {
        dialog_of(tree).is_some_and(|d| {
            let inner = walk(&d);
            has(&inner, "AXButton", "Cancel")
                && has(&inner, "AXButton", "Quit")
                && has(&inner, SWITCH_ROLE, "Don't ask again")
        })
    };
    let tree = tree_when(cx, window, view, complete).await;
    let Some(dialog) = dialog_of(&tree).filter(|_| complete(&tree)) else {
        return Err(format!("no complete dialog {title:?}: {}", dump(&tree)));
    };
    let role = string(&dialog, true);
    // SAFETY: `accessibilitySubrole` returns an optional NSString.
    let subrole: Option<Retained<NSString>> = unsafe { msg_send![&*dialog, accessibilitySubrole] };
    let subrole = subrole.map(|s| s.to_string()).unwrap_or_default();
    if (role.as_str(), subrole.as_str()) != (DIALOG_ROLE, "AXDialog") {
        return Err(format!("the quit dialog's role is {role} / {subrole}"));
    }
    if title != "Quit Kimbo?" {
        return Err(format!("the quit title is {title:?}"));
    }
    Ok(())
}

/// Newer surfaces as VoiceOver reads them, in the real window:
/// - the Claude HUD strip is a group "Claude Code session" whose copyable
///   spans are buttons "Copy email" and "Copy resume command" (a second
///   window, whose pane runs no Claude, shows no strip);
/// - the mascot is an image "Kimbo"; its right click menu is a menu
///   "Kimbo menu" with its two items;
/// - the tab rename field is a text field "Tab name" reading the name;
/// - the scrollbar, drawn after a scroll, is decorative: no scroll bar or
///   other node for it;
/// - the quit question is a dialog (window, dialog subrole) named by its
///   title, with the "Don't ask again" checkbox and its two buttons.
async fn new_surfaces_are_labelled(cx: &mut AsyncApp) -> TestResult {
    // The mascot on (the first test of this app turns it off in the
    // shared look).
    cx.update(|cx| {
        let mut look = kimbo::look::current(cx).clone();
        look.mascot.enabled = true;
        kimbo::look::install(cx, look);
    });
    let (other, other_view) = open(cx).await?;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;

    hud_strip_is_labelled(cx, window, &view, &other_view).await?;
    mascot_menu_is_labelled(cx, window, &view).await?;
    rename_field_is_labelled(cx, window, &view).await?;
    scrollbar_is_decorative(cx, window, &view).await?;
    quit_question_is_a_dialog(cx, window, &view).await?;
    let _ = other;
    Ok(())
}

/// The tab's dot and the pane head's badge dot read as what they say;
/// the other window (no badges) reads neither.
async fn badges_are_labelled(cx: &mut AsyncApp) -> TestResult {
    use kimbo::tabs::Badge;
    let (_other, other_view) = open(cx).await?;
    let (window, view) = open(cx).await?;
    let _ = tree_when(cx, window, &view, |tree| {
        has(tree, "AXTextArea", "Terminal")
    })
    .await;
    let set = |cx: &mut AsyncApp, badge: Badge| {
        window
            .update(cx, |root, _, cx| {
                let pane = root.tabs().panes(0).active();
                root.set_tab_badge(0, badge, cx);
                root.set_pane_badge(0, pane, Some(badge), cx);
            })
            .map_err(|e| format!("window closed: {e}"))
    };
    set(cx, Badge::Stop)?;
    let stop = |tree: &[(Node, Retained<AnyObject>)]| {
        tree.iter()
            .filter(|(n, _)| n.role == "AXImage" && n.label == "Finished")
            .count()
            == 2
    };
    let tree = tree_when(cx, window, &view, stop).await;
    if !stop(&tree) {
        return Err(format!(
            "no tab dot and pane badge read \"Claude finished\": {}",
            dump(&tree)
        ));
    }
    set(cx, Badge::Perm)?;
    let perm = |tree: &[(Node, Retained<AnyObject>)]| {
        tree.iter()
            .filter(|(n, _)| n.role == "AXImage" && n.label == "Needs you")
            .count()
            == 2
    };
    let tree = tree_when(cx, window, &view, perm).await;
    if !perm(&tree) {
        return Err(format!(
            "no tab dot and pane badge read \"Claude needs permission\": {}",
            dump(&tree)
        ));
    }
    let other = walk(&other_view);
    if other
        .iter()
        .any(|(n, _)| n.label.starts_with("Claude ") && n.role == "AXImage")
    {
        return Err(format!("the other window reads a badge: {}", dump(&other)));
    }
    Ok(())
}

async fn run(name: &str, cx: &mut AsyncApp) -> TestResult {
    match name {
        "palette_is_exposed_to_voiceover" => palette_is_exposed_to_voiceover(cx).await,
        "window_controls_and_terminal_are_labelled" => {
            window_controls_and_terminal_are_labelled(cx).await
        }
        "split_button_press_adds_a_divider" => split_button_press_adds_a_divider(cx).await,
        "settings_are_exposed_to_voiceover" => settings_are_exposed_to_voiceover(cx).await,
        "find_bar_is_exposed_to_voiceover" => find_bar_is_exposed_to_voiceover(cx).await,
        "settings_controls_are_exposed_to_voiceover" => {
            settings_controls_are_exposed_to_voiceover(cx).await
        }
        "toasts_are_status_nodes" => toasts_are_status_nodes(cx).await,
        "themes_are_exposed_to_voiceover" => themes_are_exposed_to_voiceover(cx).await,
        "confirm_dialog_is_exposed_to_voiceover" => {
            confirm_dialog_is_exposed_to_voiceover(cx).await
        }
        "claude_page_is_exposed_to_voiceover" => claude_page_is_exposed_to_voiceover(cx).await,
        "new_surfaces_are_labelled" => new_surfaces_are_labelled(cx).await,
        "badges_are_labelled" => badges_are_labelled(cx).await,
        other => Err(format!("unknown test {other}")),
    }
}

fn main() -> ExitCode {
    let selected = support::runner::Selection::from_args().select(&TESTS);
    if selected.is_empty() {
        return ExitCode::SUCCESS;
    }
    std::thread::spawn(|| {
        std::thread::sleep(TIMEOUT);
        eprintln!("accessibility tests ... FAILED (timed out after {TIMEOUT:?})");
        support::exit(101);
    });
    gpui_platform::application().run(move |cx| {
        kimbo::init(cx);
        support::isolate_shell(cx, "accessibility");
        cx.activate(true);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut failed = false;
            for name in selected {
                match run(name, cx).await {
                    Ok(()) => println!("test {name} ... ok"),
                    Err(message) => {
                        println!("test {name} ... FAILED\n  {message}");
                        failed = true;
                    }
                }
                let windows = cx.update(|cx| cx.windows());
                for window in windows {
                    window
                        .update(cx, |_, window, _| window.remove_window())
                        .ok();
                }
                wait(cx, 200).await;
            }
            support::exit(if failed { 101 } else { 0 });
        })
        .detach();
    });
    unreachable!("gpui Application::run returned");
}
