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
//!
//! `preview_never_writes_claude_or_kimbo_files` runs the self-test's
//! Claude script (a fake `claude` in a pane for three HUD ticks, a
//! `kimbo-next://` link, a quit asked with a busy pane and cancelled)
//! over a full set of Claude's files; `preview_binary_has_no_socket_path`
//! looks for the shared paths in the built binary.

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
const TODAYS_ROOTS: [&str; 5] = [
    "Library/Application Support/kimbo",
    ".kimbo",
    ".claude",
    ".claude.json",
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
    // A theme in today's folder: listed, never uninstalled from here.
    write(&legacy.join("themes/nord.json"), theme("Nord", "#2e3440"));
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
    // The community index the self-test installs from (no network).
    let catalog = h.join("catalog");
    write(
        &catalog.join("index.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "generated": "2026-12-15",
            "themes": [{
                "slug": "gallery-green",
                "name": "Gallery Green",
                "type": "dark",
                "author": "ada",
                "version": "1.0.0",
                "swatches": {
                    "background": "#102010",
                    "foreground": "#e0f0e0",
                    "accent": "#33aa55",
                    "cursor": "#e0f0e0"
                },
                "download_url":
                    "https://raw.githubusercontent.com/lucatescari/kimbo-themes/main/themes/gallery-green.json"
            }]
        }))
        .expect("index json"),
    );
    write(
        &catalog.join("gallery-green.json"),
        theme("Gallery Green", "#00aa00"),
    );
    let out = h.join("out.json");

    let before = snapshot(h);
    assert!(before.len() > 10, "the snapshot sees today's files");

    let mut child = Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
        .arg("--self-test")
        .arg(&out)
        .arg("--self-test-theme")
        .arg(&import)
        .arg("--self-test-catalog")
        .arg(&catalog)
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
    // Install from the gallery, then uninstall: the own file came and went.
    assert_eq!(result["installed_theme"], "gallery-green");
    assert_eq!(result["uninstalled"], "gallery-green");
    assert!(
        !own.join("themes/gallery-green.json").exists(),
        "the uninstalled theme is gone from own themes/"
    );
    assert!(
        !legacy.join("themes/gallery-green.json").exists(),
        "nothing was installed into today's folder"
    );
    assert_eq!(
        result["reopened_tabs"], 1,
        "the closed split tab came back once"
    );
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
    let session_bytes = fs::read(own.join("session.json")).expect("own session.json");
    let raw: serde_json::Value = serde_json::from_slice(&session_bytes).expect("session json");
    assert_eq!(raw["version"], 2, "own session.json is version 2");
    let saved = kimbo_next::session::parse(&session_bytes).expect("own session parses");
    // The quit saved every pane's scrollback, and session.json names only
    // files that exist.
    let names: Vec<String> = saved
        .windows
        .iter()
        .flat_map(|w| w.tabs.iter())
        .flat_map(|t| {
            t.tree
                .scrollback_names()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(!names.is_empty(), "the quit saved scrollback: {raw}");
    for name in &names {
        assert!(
            own.join("sessions").join(name).is_file(),
            "session.json names {name}, which is not in own sessions/"
        );
    }
    assert!(
        result["scrollback_files"].as_u64().is_some_and(|n| n > 0),
        "the self-test saw scrollback files: {}",
        result["scrollback_files"]
    );
    assert!(
        !legacy.join("sessions").exists(),
        "no sessions/ in today's folder"
    );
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

/// Runs the real binary's self-test with `args` against `home` (also
/// `CFFIXED_USER_HOME`), `PATH` set to `path`; fails the test unless it
/// exits 0 within [`RUN_TIMEOUT`].
fn run_self_test(home: &Path, args: &[&std::ffi::OsStr], path: &str) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kimbo-next"))
        .args(args)
        .env("KIMBO_NEXT_SELF_TEST", "1")
        .env("HOME", home)
        .env("CFFIXED_USER_HOME", home)
        .env("SHELL", "/bin/sh")
        .env("ENV", "")
        .env("PATH", path)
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
}

/// The session the fake `claude` reports, with its transcript fixture.
const SESSION: &str = "6523937f-34ba-4eec-b5f8-615d4958802f";

/// A fake `claude`: answers `auth status` and `agents --json` as Claude
/// does; run bare (typed in the pane) it is a session: it writes its
/// `sessions/<pid>.json` as Claude does, keeps a copy and its pid in
/// `$HOME/fake/` (outside today's files, for the test), and runs until
/// killed.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
  "auth status") echo '{"loggedIn":true,"email":"ada@example.com","subscriptionType":"max"}'; exit 0 ;;
  "agents --json") echo '[]'; exit 0 ;;
esac
body=$(printf '{"pid":%s,"sessionId":"6523937f-34ba-4eec-b5f8-615d4958802f","cwd":"%s","startedAt":%s000,"status":"busy"}' "$$" "$(pwd -P)" "$(date +%s)")
mkdir -p "$HOME/fake"
printf '%s' "$body" > "$HOME/fake/session.json"
printf '%s' "$body" > "$HOME/.claude/sessions/$$.json"
echo "$$" > "$HOME/fake/claude.pid"
while :; do sleep 1; done
"#;

/// The default (preview) build, driven through Claude's paths, writes
/// nothing of Claude's or today's Kimbo's: `~/.claude`, `~/.claude.json`,
/// `~/.kimbo` and today's folder are byte for byte what they were (but
/// the session file the fake `claude` itself wrote, which Kimbo left as
/// it was written), the test's notify socket still accepts and no other
/// `notify.sock` exists. Its own writes landed in `kimbo-next/`.
///
/// It runs in both builds on purpose. The self-test starts Claude's side
/// through `start_claude`, as `run()` does, but never the crossover
/// writers (notify socket, installer), which `run()` alone starts. So
/// under `--features crossover` it checks that the shared Claude read
/// path writes nothing there either; it does not cover the crossover
/// writers, which tests/crossover.rs covers against temp homes.
#[test]
fn preview_never_writes_claude_or_kimbo_files() {
    let home = Home(PathBuf::from(format!(
        "/private/tmp/kn-cl-{}",
        std::process::id()
    )));
    let _ = fs::remove_dir_all(&home.0);
    let h = &home.0;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;

    // Claude's files.
    write(
        &h.join(".claude/sessions/1.json"),
        r#"{"pid":1,"sessionId":"00000000-0000-0000-0000-000000000001","cwd":"/","startedAt":1,"status":"idle"}"#,
    );
    let encoded = h.display().to_string().replace('/', "-");
    write(
        &h.join(format!(".claude/projects/{encoded}/{SESSION}.jsonl")),
        concat!(
            r#"{"type":"user","message":{"content":"hi"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","usage":{"input_tokens":1200,"output_tokens":3400},"content":[{"type":"text"}]}}"#,
            "\n"
        ),
    );
    write(
        &h.join(".claude/jobs/abc12345/state.json"),
        r#"{"state":"running"}"#,
    );
    write(&h.join(".claude/settings.json"), "{\"hooks\":{}}\n");
    write(
        &h.join(".claude.json"),
        r#"{"projects":{},"oauthAccount":{"emailAddress":"ada@example.com"}}"#,
    );
    // Today's Kimbo: its rate-limit shim's cache, and its socket.
    write(
        &h.join("Library/Application Support/kimbo/claude-rate-limits.json"),
        format!(
            r#"{{"five_hour":{{"used_percentage":47,"resets_at":{}}},"seven_day":null,"captured_at_ms":{now_ms},"version_too_old":false,"account_email":"ada@example.com"}}"#,
            now_ms / 1000 + 7200
        ),
    );
    fs::create_dir_all(h.join(".kimbo")).expect(".kimbo");
    let sock = h.join(".kimbo/notify.sock");
    let listener = UnixListener::bind(&sock).expect("bind the notify socket");
    // The fake claude, first on PATH; the folder the link opens.
    let bin = h.join("bin");
    write(&bin.join("claude"), FAKE_CLAUDE);
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755))
            .expect("chmod claude");
    }
    let linked = h.join("work/linked");
    fs::create_dir_all(&linked).expect("link folder");
    let url = format!(
        "{}://open?path={}",
        kimbo_next::os::URL_SCHEME,
        linked
            .to_str()
            .expect("UTF-8")
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            })
            .collect::<String>()
    );
    let out = h.join("out.json");

    let before = snapshot(h);
    assert!(
        before.len() >= 10,
        "the snapshot sees Claude's files: {before:?}"
    );

    run_self_test(
        h,
        &[
            "--self-test".as_ref(),
            out.as_os_str(),
            "--self-test-claude".as_ref(),
            url.as_ref(),
        ],
        &format!("{}:/usr/bin:/bin", bin.display()),
    );

    // The fake claude's own session file: what it wrote, untouched.
    let pid = fs::read_to_string(h.join("fake/claude.pid")).expect("the fake claude ran");
    let pid = pid.trim();
    let mut after = snapshot(h);
    let own_file = PathBuf::from(format!(".claude/sessions/{pid}.json"));
    let written = after
        .remove(&own_file)
        .expect("the fake claude's session file");
    let body = fs::read(h.join("fake/session.json")).expect("the fake's copy");
    assert_eq!(
        written.kind,
        Kind::File(body.len() as u64, Sha256::digest(&body).into()),
        "the session file is as the fake claude wrote it"
    );
    // Its folder: only the mtime the new file gave it differs.
    let dir = PathBuf::from(".claude/sessions");
    let was = before.get(&dir).expect("sessions folder before");
    let now = after.get_mut(&dir).expect("sessions folder after");
    assert_eq!((&now.kind, now.mode), (&was.kind, was.mode));
    now.mtime_ns = was.mtime_ns;
    assert_eq!(
        after, before,
        "~/.claude, ~/.claude.json, ~/.kimbo and today's folder are unchanged"
    );

    // The test's socket still accepts; no other notify.sock anywhere.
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
    fn sockets(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if entry.file_name() == "notify.sock" {
                out.push(path.clone());
            }
            if ft.is_dir() && !ft.is_symlink() {
                sockets(&path, out);
            }
        }
    }
    let mut found = Vec::new();
    sockets(h, &mut found);
    assert_eq!(
        found,
        vec![sock.clone()],
        "the only notify.sock is the test's"
    );

    // What the user saw.
    let result: serde_json::Value =
        serde_json::from_slice(&fs::read(&out).expect("self-test result")).expect("result json");
    let texts = |key: &str| -> Vec<String> {
        result[key]
            .as_array()
            .unwrap_or_else(|| panic!("{key}: {result}"))
            .iter()
            .map(|t| t.as_str().expect("text").to_string())
            .collect()
    };
    assert_eq!(result["session"], SESSION);
    assert!(
        result["hud_ticks"].as_u64().is_some_and(|n| n >= 3),
        "{result}"
    );
    let hud = texts("hud");
    for want in ["ada@example.com", "6523937f", "opus-5-5", "47%"] {
        assert!(
            hud.iter().any(|t| t == want),
            "the strip shows {want}: {hud:?}"
        );
    }
    let hud_with_plan = texts("hud_with_plan");
    assert!(
        hud_with_plan.iter().any(|t| t == "ada@example.com (max)"),
        "the plan after the email: {hud_with_plan:?}"
    );
    assert_eq!(result["link_question"], "Open a new tab here?");
    assert_eq!(
        result["link_tab_title"],
        canon(&linked).display().to_string(),
        "the link opened a tab in its folder"
    );
    assert_eq!(result["quit_question"], "Quit Kimbo Next?");
    assert!(
        result["quit_body"].as_str().is_some_and(|b| !b.is_empty()),
        "{result}"
    );
    assert_eq!(result["tabs_before_quit"], 2);
    assert_eq!(result["tabs_after_cancel"], 2, "Cancel closed nothing");
    assert_eq!(result["claude_still_runs"], true);
    // The link question and the quit question never brought the app to
    // the front (keys typed in another app must not reach its shells).
    assert_eq!(result["active_after_link"], false, "{result}");
    assert_eq!(result["active_after_quit_question"], false, "{result}");

    // The writes happened, under kimbo-next/.
    let own = h.join("Library/Application Support/kimbo-next");
    let prefs: serde_json::Value =
        serde_json::from_slice(&fs::read(own.join("ui-prefs.json")).expect("own ui-prefs.json"))
            .expect("ui prefs json");
    assert_eq!(prefs["claudeHudShowPlan"], true, "the HUD toggle was saved");
    assert!(own.join("session.json").exists(), "the session was saved");
}

/// The shared paths only the crossover build may touch, as they would
/// appear in the binary's data.
const SHARED_NEEDLES: [&str; 4] = [
    "notify.sock",
    "settings.json",
    "kimbo-notify.sh",
    "kimbo-statusline.sh",
];

/// The binary this test run built (the default, preview build): none of
/// the shared paths is in it. In the crossover build the same search
/// finds them, so the search can fail.
#[test]
fn preview_binary_has_no_socket_path() {
    let bytes = fs::read(env!("CARGO_BIN_EXE_kimbo-next")).expect("the built binary");
    let found: Vec<&str> = SHARED_NEEDLES
        .iter()
        .copied()
        .filter(|needle| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        .collect();
    if cfg!(feature = "crossover") {
        assert!(
            found.contains(&"notify.sock") && found.contains(&"kimbo-notify.sh"),
            "the crossover build names the socket and the hook script: {found:?}"
        );
    } else {
        assert!(found.is_empty(), "the preview binary names {found:?}");
    }
}
