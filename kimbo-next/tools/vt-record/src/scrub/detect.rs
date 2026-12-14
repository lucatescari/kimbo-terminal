//! The literals of the person running the scrub, read from the environment
//! at scrub time. Only the CLI calls this; tests build [`Secrets`] by hand.

use super::{Category, Secrets};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn detect(extra: &[String]) -> Secrets {
    let mut s = Secrets::new();
    for var in ["USER", "LOGNAME"] {
        if let Ok(v) = std::env::var(var) {
            s.add(Category::User, &v);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(home) = &home {
        s.add(Category::Home, &home.to_string_lossy());
        if let Ok(real) = home.canonicalize() {
            s.add(Category::Home, &real.to_string_lossy());
        }
    }
    let node = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    add_host(&mut s, &node);
    if cfg!(target_os = "macos") {
        for key in ["LocalHostName", "ComputerName", "HostName"] {
            if let Some(v) = run("scutil", &["--get", key]) {
                add_host(&mut s, &v);
            }
        }
        if let Some(full) = run("id", &["-F"]) {
            add_name(&mut s, &full);
        }
    }
    if let Some(name) = run("git", &["config", "--global", "--get", "user.name"]) {
        add_name(&mut s, &name);
    }
    if let Some(mail) = run("git", &["config", "--global", "--get", "user.email"]) {
        s.add(Category::Email, &mail);
    }
    for var in [
        "CLOUDSDK_CORE_PROJECT",
        "GOOGLE_CLOUD_PROJECT",
        "GCLOUD_PROJECT",
    ] {
        if let Ok(v) = std::env::var(var) {
            s.add(Category::Project, &v);
        }
    }
    if let Some(home) = &home {
        gcloud(&mut s, home);
        firebase(&mut s, home);
    }
    for e in extra {
        s.add(Category::Extra, e);
    }
    s
}

/// A host name and its first label (`name.local` and `name`).
fn add_host(s: &mut Secrets, host: &str) {
    s.add(Category::Host, host);
    if let Some((short, _)) = host.split_once('.') {
        s.add(Category::Host, short);
    }
}

/// A full name and each of its words of three or more characters.
fn add_name(s: &mut Secrets, name: &str) {
    s.add(Category::Name, name);
    for word in name.split_whitespace() {
        if word.chars().count() >= 3 {
            s.add(Category::Name, word);
        }
    }
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// gcloud's configurations: the project and the account of each.
fn gcloud(s: &mut Secrets, home: &Path) {
    let dir = std::env::var_os("CLOUDSDK_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/gcloud"))
        .join("configurations");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let line = Regex::new(r"(?m)^\s*(project|account)\s*=\s*(\S+)\s*$").expect("gcloud pattern");
    for e in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        for c in line.captures_iter(&text) {
            let cat = if &c[1] == "project" {
                Category::Project
            } else {
                Category::Email
            };
            s.add(cat, &c[2]);
        }
    }
}

/// firebase-tools: the active project of each folder and the signed-in email.
fn firebase(s: &mut Secrets, home: &Path) {
    let Ok(text) = std::fs::read_to_string(home.join(".config/configstore/firebase-tools.json"))
    else {
        return;
    };
    let email = Regex::new(r#""email"\s*:\s*"([^"]+)""#).expect("email pattern");
    for c in email.captures_iter(&text) {
        s.add(Category::Email, &c[1]);
    }
    let active = Regex::new(r#""activeProjects"\s*:\s*\{([^}]*)\}"#).expect("projects pattern");
    let value = Regex::new(r#":\s*"([^"]+)""#).expect("value pattern");
    for block in active.captures_iter(&text) {
        for v in value.captures_iter(&block[1]) {
            s.add(Category::Project, &v[1]);
        }
    }
}
