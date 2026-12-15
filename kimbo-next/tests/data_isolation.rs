//! Kimbo Next starts from today's Kimbo data and never changes it.
//!
//! The real binary runs `--self-test` against a temporary `HOME` holding a
//! full set of today's files: settings, themes, UI prefs, a session with
//! three tabs, the WebKit store, Claude's settings and a live notify socket
//! this test holds. The self-test drives the app through the user's paths
//! (theme switch, a tab opened and closed, a theme import) and quits. Then:
//! every one of today's files is byte for byte unchanged (size, SHA-256,
//! mtime, mode), the socket still accepts, the writes landed in
//! `kimbo-next/`, and the app started with today's tabs, theme and font.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kimbo_config::bridge::{BridgeSession, TabSession, WindowSession};
use kimbo_config::{AppConfig, JsonTheme};
use sha2::{Digest, Sha256};

/// The self-test quits by itself well within this (its own limit is 60 s).
const RUN_TIMEOUT: Duration = Duration::from_secs(90);

/// Today's data, relative to `HOME`.
const TODAYS_ROOTS: [&str; 4] = [
    "Library/Application Support/kimbo",
    ".kimbo",
    ".claude",
    "Library/WebKit/com.kimbo.terminal",
];

/// A temporary `HOME`, removed on drop. Under `/private/tmp` (the real
/// path of `/tmp`): a Unix socket path must stay under 104 bytes, which
/// `std::env::temp_dir()` is too long for, and a path with no symlink in
/// it is already the canonical form the shell's `pwd -P` reports.
struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Dir,
    /// Size and SHA-256 of the content.
    File(u64, [u8; 32]),
    /// No content; identity by inode.
    Socket(u64),
    Symlink(PathBuf),
    Other,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    mtime_ns: i128,
    mode: u32,
}

fn snapshot(home: &Path) -> BTreeMap<PathBuf, Entry> {
    fn walk(path: &Path, home: &Path, out: &mut BTreeMap<PathBuf, Entry>) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        let ft = meta.file_type();
        let kind = if ft.is_dir() {
            Kind::Dir
        } else if ft.is_file() {
            let bytes = fs::read(path).expect("read today's file");
            Kind::File(meta.len(), Sha256::digest(&bytes).into())
        } else if ft.is_socket() {
            Kind::Socket(meta.ino())
        } else if ft.is_symlink() {
            Kind::Symlink(fs::read_link(path).expect("read link"))
        } else {
            Kind::Other
        };
        out.insert(
            path.strip_prefix(home).expect("under home").to_path_buf(),
            Entry {
                kind,
                mtime_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
                mode: meta.mode(),
            },
        );
        if ft.is_dir() {
            let mut children: Vec<PathBuf> = fs::read_dir(path)
                .expect("read dir")
                .map(|e| e.expect("dir entry").path())
                .collect();
            children.sort();
            for child in children {
                walk(&child, home, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    for root in TODAYS_ROOTS {
        walk(&home.join(root), home, &mut out);
    }
    out
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    fs::write(path, bytes).expect("write fixture");
}

fn theme(name: &str, titlebar: &str) -> Vec<u8> {
    let mut t = JsonTheme::builtin("kimbo-dark").expect("builtin theme");
    t.name = name.into();
    t.theme_type = "dark".into();
    t.colors
        .insert("titleBar.background".into(), titlebar.into());
    serde_json::to_vec_pretty(&t).expect("theme json")
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).expect("canonical path")
}

/// Without `KIMBO_NEXT_SELF_TEST=1`, `--self-test` is refused: the binary
/// exits with a message, opens no window, writes no result and creates no
/// data folder.
#[test]
fn self_test_flag_is_refused_without_the_env_var() {
    let home = Home(PathBuf::from(format!(
        "/private/tmp/kn-st-{}",
        std::process::id()
    )));
    let _ = fs::remove_dir_all(&home.0);
    let h = &home.0;
    fs::create_dir_all(h).expect("home");
    let out = h.join("out.json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
        .arg("--self-test")
        .arg(&out)
        .env_remove("KIMBO_NEXT_SELF_TEST")
        .env("HOME", h)
        .env("CFFIXED_USER_HOME", h)
        .env("SHELL", "/bin/sh")
        .env("ENV", "")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kimbo-next starts");
    let start = Instant::now();
    while child.try_wait().expect("child status").is_none() {
        if start.elapsed() > RUN_TIMEOUT {
            let _ = child.kill();
            panic!("kimbo-next was still running after {RUN_TIMEOUT:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().expect("child output");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "refused\nstderr: {stderr}");
    assert!(
        stderr.contains("KIMBO_NEXT_SELF_TEST=1"),
        "the message names the env var\nstderr: {stderr}"
    );
    assert!(!out.exists(), "no self-test result was written");
    assert!(
        !h.join("Library/Application Support/kimbo-next").exists(),
        "no data folder was created"
    );
}

#[test]
fn preview_session_leaves_todays_files_untouched() {
    let home = Home(PathBuf::from(format!(
        "/private/tmp/kn-iso-{}",
        std::process::id()
    )));
    let _ = fs::remove_dir_all(&home.0);
    let h = &home.0;
    let legacy = h.join("Library/Application Support/kimbo");

    write(
        &legacy.join("config.toml"),
        "[theme]\nname = \"fixture-red\"\n\n[font]\nsize = 17.0\n\n[scrollback]\nlines = 20000\n",
    );
    write(
        &legacy.join("themes/fixture-red.json"),
        theme("Fixture Red", "#aa2233"),
    );
    write(&legacy.join("themes/other.json"), theme("Other", "#123456"));
    write(&legacy.join("ui-prefs.json"), "{\"sidebar\":true}\n");
    let work: Vec<PathBuf> = ["a", "b", "c"]
        .iter()
        .map(|n| h.join("work").join(n))
        .collect();
    for dir in &work {
        fs::create_dir_all(dir).expect("tab dir");
    }
    let session = BridgeSession {
        version: 1,
        windows: [(
            "main".to_string(),
            WindowSession {
                // The fourth tab has no folder: it opens in HOME.
                tabs: work
                    .iter()
                    .map(|d| d.display().to_string())
                    .chain([String::new()])
                    .map(|cwd| TabSession {
                        cwd,
                        name: "sh".into(),
                        user_name: None,
                    })
                    .collect(),
                active_index: 1,
                saved_at: 1,
            },
        )]
        .into_iter()
        .collect(),
    };
    write(
        &legacy.join("session.json"),
        serde_json::to_vec_pretty(&session).expect("session json"),
    );
    write(
        &h.join("Library/WebKit/com.kimbo.terminal/marker"),
        "webkit",
    );
    write(&h.join(".claude/settings.json"), "{\"hooks\":{}}\n");
    fs::create_dir_all(h.join(".kimbo")).expect(".kimbo");
    let sock = h.join(".kimbo/notify.sock");
    let listener = UnixListener::bind(&sock).expect("bind the notify socket");
    let import = h.join("import/imported.json");
    write(&import, theme("Imported", "#00ff00"));
    let out = h.join("out.json");

    let before = snapshot(h);
    assert!(before.len() > 10, "the snapshot sees today's files");

    let mut child = Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
        .arg("--self-test")
        .arg(&out)
        .arg("--self-test-theme")
        .arg(&import)
        .env("KIMBO_NEXT_SELF_TEST", "1")
        .env("HOME", h)
        .env("CFFIXED_USER_HOME", h)
        .env("SHELL", "/bin/sh")
        .env("ENV", "")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kimbo-next starts");
    let start = Instant::now();
    while child.try_wait().expect("child status").is_none() {
        if start.elapsed() > RUN_TIMEOUT {
            let _ = child.kill();
            let output = child.wait_with_output().expect("child output");
            panic!(
                "the self-test was still running after {RUN_TIMEOUT:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().expect("child output");
    assert_eq!(
        output.status.code(),
        Some(0),
        "self-test failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    // Today's files, the socket and Claude's settings are unchanged.
    let after = snapshot(h);
    assert_eq!(
        after, before,
        "today's files, socket and Claude settings are unchanged"
    );
    let _client = UnixStream::connect(&sock).expect("the test's socket still accepts");
    listener.set_nonblocking(true).expect("nonblocking");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match listener.accept() {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("the test's listener did not get the connection: {e}"),
        }
    }

    let result: serde_json::Value =
        serde_json::from_slice(&fs::read(&out).expect("self-test result")).expect("result json");

    let canon_work: Vec<PathBuf> = work.iter().map(|d| canon(d)).collect();
    let canon_home = canon(h);

    // It starts the same way today's Kimbo would: one tab per saved tab,
    // in its folder, and the tab with no folder in HOME.
    let titles: Vec<PathBuf> = result["tab_titles"]
        .as_array()
        .expect("tab_titles")
        .iter()
        .map(|t| PathBuf::from(t.as_str().expect("title")))
        .collect();
    let mut expected_titles = canon_work.clone();
    expected_titles.push(canon_home.clone());
    assert_eq!(
        titles, expected_titles,
        "one tab per saved tab, in its folder"
    );
    assert_eq!(result["startup_titlebar_bg"], "#aa2233");
    assert_eq!(result["font_size"], 17.0);
    // Run from `target/`, with no bundle: the dev fallback.
    assert_eq!(result["version"], "0.0.0-dev");

    // The writes happened, under kimbo-next/.
    let own = h.join("Library/Application Support/kimbo-next");
    let theme_after = result["theme_after"].as_str().expect("theme_after");
    let config: AppConfig =
        toml::from_str(&fs::read_to_string(own.join("config.toml")).expect("own config.toml"))
            .expect("own config parses");
    // The theme switch was saved; the outside edit (step 13) replaced it
    // later, so the self-test read the file back right after the switch.
    assert_eq!(
        result["saved_theme_after_switch"], theme_after,
        "the theme switch was saved"
    );
    assert_ne!(
        theme_after, "kimbo-light",
        "the reload must change the theme"
    );
    assert_eq!(
        config.scrollback.lines, 20000,
        "the rest of today's settings came along"
    );
    assert!(
        own.join("themes/imported.json").exists(),
        "the theme was imported"
    );
    assert_eq!(result["imported_theme"], "imported");
    assert_eq!(result["tabs_after"], 4);
    assert_eq!(result["tabs_final"], 3);
    assert_eq!(
        result["exited_tab_stayed"], true,
        "a tab whose shell exited stays open until closed (ruling P1-6)"
    );
    let moved = canon(&h.join("work"));
    assert_eq!(result["moved_title"], moved.display().to_string());
    assert_eq!(
        result["new_tab_title"],
        moved.display().to_string(),
        "⌘T opens in the front tab's live folder"
    );

    // Settings (steps 8 to 13): every change is in the own config.toml,
    // and the outside edit was applied live by the hot reload.
    assert_eq!(result["settings_font_size"], 15.0, "font size applied live");
    assert_eq!(result["settings_toast_position"], "top");
    assert_eq!(
        result["settings_theme_after_reload"], "kimbo-light",
        "the hot reload applied the outside edit"
    );
    assert_eq!(config.font.size, 15.0, "the font size was saved");
    assert_eq!(config.toast.position, "top", "the toast position was saved");
    assert_eq!(
        config
            .keybindings
            .bindings
            .get("new_tab")
            .map(String::as_str),
        Some("cmd-alt-t"),
        "the rebind was saved"
    );
    assert!(
        config.kimbo.shell_integration,
        "shell integration was saved"
    );
    assert_eq!(
        config.workspace.scan_dirs,
        vec![
            "~/Projects".to_string(),
            h.join("work").display().to_string()
        ],
        "the scan directory was added"
    );
    assert_eq!(config.theme.name, "kimbo-light", "the outside edit stays");
    assert!(
        !own.join("ui-prefs.json").exists(),
        "no UI pref changed, so no own ui-prefs.json"
    );
    assert!(
        own.join("shell/kimbo-init.zsh").exists(),
        "the shell integration scripts were written"
    );
    assert_eq!(
        result["settings_shell_dir"],
        own.join("shell").display().to_string()
    );
    assert!(
        !legacy.join("shell").exists(),
        "no shell/ in today's folder"
    );
    assert!(
        !legacy.join("config.toml.bak").exists(),
        "no config.toml.bak in today's folder"
    );

    // The saved session: the third tab (its shell exited) was closed, the first
    // tab was brought to the front (active 0, not the saved 1), the first
    // tab's live folder is where it moved to, and the HOME tab kept HOME.
    let saved =
        kimbo_next::session::parse(&fs::read(own.join("session.json")).expect("own session.json"))
            .expect("own session parses");
    let main = &saved.windows[0];
    assert_eq!(main.key, "main");
    let cwds: Vec<PathBuf> = main
        .tabs
        .iter()
        .map(|t| match t.tree.leaves()[0] {
            kimbo_next::session::ShapeNode::Leaf { cwd, .. } => {
                PathBuf::from(cwd.as_deref().unwrap_or_default())
            }
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        cwds.len(),
        3,
        "the closed tab is gone from the saved session: {cwds:?}"
    );
    assert_eq!(main.active_tab, 0, "the tab switch was saved");
    assert_eq!(cwds[0], moved, "the first tab's live folder was saved");
    assert_eq!(
        cwds[1..],
        [canon_work[1].clone(), canon_home],
        "the other tabs' folders were saved"
    );
}
