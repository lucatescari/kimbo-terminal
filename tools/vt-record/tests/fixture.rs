//! The committed synthetic recording
//! `crates/kimbo-vt/tests/recordings/synthetic-shell.kvtrec`, which the
//! replay test in tools/vt-reference runs through both engines.
//!
//! It is generated here, not recorded: a made-up zsh session (user `jdoe`
//! on `demo-host`) with a coloured prompt, shell integration marks, a cwd
//! report, a title, `ls` and `git status` output, a full-screen editor on
//! the alternate screen and two resizes. To regenerate it after changing
//! this file, run with `KVTREC_WRITE_FIXTURE=1`.

use std::path::PathBuf;
use vt_record::format::{self, Frame, Recording};

fn prompt(cwd: &str) -> String {
    format!(
        "\x1b]7;file://demo-host/home/jdoe{cwd}\x1b\\\x1b]0;jdoe@demo-host: ~{cwd}\x07\
\x1b]133;A\x07\x1b[1;32mjdoe@demo-host\x1b[0m \x1b[1;34m~{cwd}\x1b[0m \
\x1b[33m(main)\x1b[0m %\x1b]133;B\x07 "
    )
}

fn command(typed: &str) -> String {
    // Typed one key at a time, then Enter, then the output starts.
    let mut s: String = typed.chars().map(String::from).collect();
    s.push_str("\r\n\x1b]133;C\x07");
    s
}

fn done() -> &'static str {
    "\x1b]133;D;0\x07"
}

fn editor_screen(cols: usize, rows: usize) -> String {
    let mut s = String::from("\x1b[?1049h\x1b[22;0;0t\x1b[?1h\x1b=\x1b[H\x1b[2J");
    s.push_str("\x1b[1;1H\x1b[38;5;244m  1 \x1b[0m# Notes");
    s.push_str("\x1b[2;1H\x1b[38;5;244m  2 \x1b[0m");
    s.push_str("\x1b[3;1H\x1b[38;5;244m  3 \x1b[0m- \x1b[1mbold\x1b[0m and \x1b[3mitalic\x1b[0m, 日本語 wide text");
    for row in 4..rows {
        s.push_str(&format!("\x1b[{row};1H\x1b[94m~\x1b[0m"));
    }
    let status = format!("notes.md{:>width$}", "3,1  All", width = cols - 8);
    s.push_str(&format!("\x1b[{rows};1H\x1b[7m{status}\x1b[0m"));
    s.push_str("\x1b[3;13H");
    s
}

fn synthetic_shell() -> Recording {
    let mut f = Vec::new();
    let out = |f: &mut Vec<Frame>, s: &str| f.push(Frame::Output(s.as_bytes().to_vec()));
    out(&mut f, &prompt("/src"));
    out(&mut f, &command("ls"));
    out(
        &mut f,
        "\x1b[1;34mapp\x1b[0m  \x1b[1;34mdocs\x1b[0m  Cargo.toml  README.md  \x1b[32mrun.sh\x1b[0m\r\n",
    );
    out(&mut f, done());
    out(&mut f, &prompt("/src"));
    out(&mut f, &command("git status"));
    out(
        &mut f,
        "On branch main\r\nChanges not staged for commit:\r\n  (use \"git add <file>...\" to update what will be committed)\r\n\r\n\t\x1b[31mmodified:   README.md\x1b[0m\r\n\r\nno changes added to commit\r\n",
    );
    out(&mut f, done());
    out(&mut f, &prompt("/src"));
    f.push(Frame::Resize(100, 30));
    out(&mut f, &command("vim notes.md"));
    out(&mut f, &editor_screen(100, 30));
    out(&mut f, "\x1b[?1049l\x1b[23;0;0t\x1b[?1l\x1b>");
    out(&mut f, done());
    out(&mut f, &prompt("/src"));
    let long = "a long line that will wrap when the window gets narrow, with 中文 in it";
    out(&mut f, &command(&format!("printf '{long}\\n'")));
    out(&mut f, &format!("{long}\r\n"));
    out(&mut f, done());
    out(&mut f, &prompt("/src"));
    // The shell redraws its prompt after the window shrinks.
    f.push(Frame::Resize(60, 20));
    out(&mut f, "\r\x1b[K");
    out(&mut f, &prompt("/src"));
    out(&mut f, "exit");
    Recording {
        cols: 80,
        rows: 24,
        frames: f,
    }
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/kimbo-vt/tests/recordings/synthetic-shell.kvtrec")
}

#[test]
fn synthetic_shell_fixture_is_current() {
    let want = format::encode(&synthetic_shell());
    let path = fixture_path();
    if std::env::var_os("KVTREC_WRITE_FIXTURE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; regenerate with KVTREC_WRITE_FIXTURE=1",
            path.display()
        )
    });
    assert!(
        have == want,
        "{} is out of date; regenerate with KVTREC_WRITE_FIXTURE=1",
        path.display()
    );
    // It decodes to the generated session.
    assert_eq!(format::decode(&have).unwrap(), synthetic_shell());
}
