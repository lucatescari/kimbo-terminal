use kimbo_config::bridge::{
    read_session, read_ui_prefs, write_session_window, write_ui_prefs, MAX_PAYLOAD_BYTES,
};
use std::fs;
use std::sync::Arc;

fn snap(cwd: &str, saved_at: u64) -> String {
    format!(
        r#"{{"tabs":[{{"cwd":"{cwd}","name":"zsh"}},{{"cwd":null,"name":"b","userName":"mine"}}],"activeIndex":1,"savedAt":{saved_at}}}"#
    )
}

#[test]
fn ui_prefs_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read_ui_prefs(dir.path()).unwrap().is_none());
    write_ui_prefs(dir.path(), r#"{"opacity":0.5,"tabs":["a"]}"#).unwrap();
    let v = read_ui_prefs(dir.path()).unwrap().unwrap();
    assert_eq!(v["opacity"], 0.5);
    assert_eq!(v["tabs"][0], "a");
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("ui-prefs.json")).unwrap())
            .unwrap();
    assert_eq!(raw["version"], 1);
    assert_eq!(raw["prefs"]["opacity"], 0.5);
}

#[test]
fn session_windows_merge() {
    let dir = tempfile::tempdir().unwrap();
    write_session_window(dir.path(), "main", &snap("/a", 1)).unwrap();
    write_session_window(dir.path(), "win-2", &snap("/b", 2)).unwrap();
    let s = read_session(dir.path()).unwrap().unwrap();
    assert_eq!(s.version, 1);
    assert_eq!(s.windows.len(), 2);
    let main = &s.windows["main"];
    assert_eq!(main.tabs[0].cwd, "/a");
    assert_eq!(main.tabs[0].user_name, None);
    assert_eq!(main.tabs[1].user_name.as_deref(), Some("mine"));
    assert_eq!(main.active_index, 1);
    assert_eq!(s.windows["win-2"].saved_at, 2);
    // rewriting one window replaces it and keeps the other
    write_session_window(dir.path(), "main", &snap("/c", 3)).unwrap();
    let s = read_session(dir.path()).unwrap().unwrap();
    assert_eq!(s.windows["main"].tabs[0].cwd, "/c");
    assert_eq!(s.windows["win-2"].tabs[0].cwd, "/b");
}

#[test]
fn concurrent_windows_both_kept() {
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let label = if i % 2 == 0 { "main" } else { "win-2" };
                write_session_window(dir.path(), label, &snap("/x", i)).unwrap();
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let s = read_session(dir.path()).unwrap().unwrap();
    assert!(s.windows.contains_key("main"));
    assert!(s.windows.contains_key("win-2"));
}

#[test]
fn oversized_or_invalid_payload_is_rejected_and_file_kept() {
    assert_eq!(MAX_PAYLOAD_BYTES, 1_048_576);
    let dir = tempfile::tempdir().unwrap();
    write_ui_prefs(dir.path(), r#"{"a":1}"#).unwrap();
    write_session_window(dir.path(), "main", &snap("/a", 1)).unwrap();
    let prefs_before = fs::read(dir.path().join("ui-prefs.json")).unwrap();
    let sess_before = fs::read(dir.path().join("session.json")).unwrap();

    let big = format!(r#"{{"k":"{}"}}"#, "x".repeat(MAX_PAYLOAD_BYTES));
    assert!(big.len() > MAX_PAYLOAD_BYTES);
    assert!(write_ui_prefs(dir.path(), &big).is_err());
    assert!(write_ui_prefs(dir.path(), "{not json").is_err());
    assert!(write_session_window(dir.path(), "main", &big).is_err());
    assert!(write_session_window(dir.path(), "main", "{not json").is_err());
    // valid JSON but not a session snapshot
    assert!(write_session_window(dir.path(), "main", r#"{"tabs":"nope"}"#).is_err());
    assert!(write_session_window(dir.path(), "main", "[1]").is_err());

    assert_eq!(
        fs::read(dir.path().join("ui-prefs.json")).unwrap(),
        prefs_before
    );
    assert_eq!(
        fs::read(dir.path().join("session.json")).unwrap(),
        sess_before
    );
}

#[test]
fn payload_of_exactly_the_limit_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let pad = MAX_PAYLOAD_BYTES - r#"{"k":""}"#.len();
    let exact = format!(r#"{{"k":"{}"}}"#, "x".repeat(pad));
    assert_eq!(exact.len(), MAX_PAYLOAD_BYTES);
    write_ui_prefs(dir.path(), &exact).unwrap();
}

#[test]
fn missing_dir_is_created() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("fresh").join("kimbo");
    write_ui_prefs(&dir, r#"{"a":1}"#).unwrap();
    write_session_window(&dir, "main", &snap("/a", 1)).unwrap();
    assert!(dir.join("ui-prefs.json").is_file());
    assert!(dir.join("session.json").is_file());
}

#[cfg(unix)]
#[test]
fn failed_write_leaves_previous_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write_ui_prefs(dir.path(), r#"{"a":1}"#).unwrap();
    write_session_window(dir.path(), "main", &snap("/a", 1)).unwrap();
    let prefs_before = fs::read(dir.path().join("ui-prefs.json")).unwrap();
    let sess_before = fs::read(dir.path().join("session.json")).unwrap();

    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let r1 = write_ui_prefs(dir.path(), r#"{"a":2}"#);
    let r2 = write_session_window(dir.path(), "main", &snap("/z", 9));
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();

    assert!(r1.is_err());
    assert!(r2.is_err());
    assert_eq!(
        fs::read(dir.path().join("ui-prefs.json")).unwrap(),
        prefs_before
    );
    assert_eq!(
        fs::read(dir.path().join("session.json")).unwrap(),
        sess_before
    );
    // no stray temp files
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}
