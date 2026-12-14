//! `vt-record record`: run a command in a PTY, pass the terminal's input
//! and output through, and record the output and every resize.
//!
//! The child sees the environment of the recorder with Kimbo's terminal
//! identity on top (`TERM=xterm-256color`, `TERM_PROGRAM=kimbo`, as Kimbo's
//! own PTY sets them), so programs write what they would write in Kimbo.
//! The terminal the recorder runs in answers the program's queries.

use crate::format::Writer;
use crate::paths::{check_out_path, repo_root};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What to record.
pub struct Options {
    pub out: PathBuf,
    /// The PTY size; by default the size of the terminal on stdout, or
    /// 80x24 when stdout is not a terminal.
    pub size: Option<(u16, u16)>,
    pub command: Vec<String>,
}

enum Event {
    Output(Vec<u8>),
    Resize(u16, u16),
    Eof,
}

/// Puts the terminal back as it was, also when recording fails.
struct RawMode {
    saved: Option<rustix::termios::Termios>,
}

impl RawMode {
    fn enter() -> Self {
        let stdin = std::io::stdin();
        if !rustix::termios::isatty(&stdin) {
            return Self { saved: None };
        }
        let Ok(saved) = rustix::termios::tcgetattr(&stdin) else {
            return Self { saved: None };
        };
        let mut raw = saved.clone();
        raw.make_raw();
        let _ = rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &raw);
        Self { saved: Some(saved) }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            let _ = rustix::termios::tcsetattr(
                std::io::stdin(),
                rustix::termios::OptionalActions::Now,
                saved,
            );
        }
    }
}

fn terminal_size() -> Option<(u16, u16)> {
    let ws = rustix::termios::tcgetwinsize(std::io::stdout()).ok()?;
    (ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col, ws.ws_row))
}

fn pty_size((cols, rows): (u16, u16)) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Record a session. Returns the command's exit code.
pub fn record(opts: &Options) -> Result<i32, String> {
    if opts.command.is_empty() {
        return Err("no command to record (give it after `--`)".into());
    }
    let path = check_out_path(&opts.out, &repo_root())?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| {
            format!(
                "cannot create {}: {e} (recordings are never overwritten)",
                path.display()
            )
        })?;
    let size = opts.size.or_else(terminal_size).unwrap_or((80, 24));
    let mut rec = Writer::new(BufWriter::new(file), size.0, size.1).map_err(|e| e.to_string())?;

    let pair = native_pty_system()
        .openpty(pty_size(size))
        .map_err(|e| format!("cannot open a PTY: {e}"))?;
    let mut cmd = CommandBuilder::new(&opts.command[0]);
    cmd.args(&opts.command[1..]);
    if let Ok(dir) = std::env::current_dir() {
        cmd.cwd(dir);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("TERM_PROGRAM", "kimbo");
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("cannot start {:?}: {e}", opts.command[0]))?;
    // Only the child holds the slave now, so its exit ends the output.
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let master: Arc<Mutex<Box<dyn MasterPty + Send>>> = Arc::new(Mutex::new(pair.master));

    let raw = RawMode::enter();
    let (tx, rx) = mpsc::channel();

    // Output: to the terminal and to the recording.
    let out_tx = tx.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        let mut stdout = std::io::stdout();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let _ = stdout.write_all(&buf[..n]);
                    let _ = stdout.flush();
                    if out_tx.send(Event::Output(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = out_tx.send(Event::Eof);
    });

    // Input: from the terminal to the program.
    std::thread::spawn(move || {
        let mut writer = writer;
        let mut buf = [0u8; 4096];
        let mut stdin = std::io::stdin();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if writer.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        // Dropping portable-pty's writer types a newline and EOF into the
        // program; when our stdin ends, the program's input just stays open.
        std::mem::forget(writer);
    });

    // Resizes: follow the terminal's size when no size was given.
    if opts.size.is_none() {
        let resize_tx = tx.clone();
        let master = Arc::clone(&master);
        let mut signals = signal_hook::iterator::Signals::new([signal_hook::consts::SIGWINCH])
            .map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let mut last = size;
            for _ in signals.forever() {
                let Some(now) = terminal_size() else { continue };
                if now == last {
                    continue;
                }
                last = now;
                if let Ok(m) = master.lock() {
                    let _ = m.resize(pty_size(now));
                }
                if resize_tx.send(Event::Resize(now.0, now.1)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    let write_err = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let mut exited_at = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Output(mut bytes)) => {
                // Merge what is already waiting into one frame.
                let mut pending = None;
                while let Ok(e) = rx.try_recv() {
                    match e {
                        Event::Output(more) if bytes.len() < 1 << 20 => bytes.extend(more),
                        other => {
                            pending = Some(other);
                            break;
                        }
                    }
                }
                rec.output(&bytes).map_err(write_err)?;
                match pending {
                    Some(Event::Resize(c, r)) => rec.resize(c, r).map_err(write_err)?,
                    Some(Event::Output(b)) => rec.output(&b).map_err(write_err)?,
                    Some(Event::Eof) => break,
                    None => {}
                }
                rec.flush().map_err(write_err)?;
            }
            Ok(Event::Resize(c, r)) => {
                rec.resize(c, r).map_err(write_err)?;
                rec.flush().map_err(write_err)?;
            }
            Ok(Event::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // A program that left a background process holding the PTY
                // open: stop a short while after the command itself exited.
                match exited_at {
                    None => {
                        if let Ok(Some(_)) = child.try_wait() {
                            exited_at = Some(std::time::Instant::now());
                        }
                    }
                    Some(t) if t.elapsed() > Duration::from_millis(500) => break,
                    Some(_) => {}
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    rec.finish().map_err(write_err)?;
    drop(raw);
    eprintln!(
        "\nvt-record: recorded to {}\nvt-record: this file holds whatever the session showed; scrub it before you share it:\n  vt-record scrub {} --out {}",
        path.display(),
        path.display(),
        scrubbed_name(&path).display()
    );
    Ok(status.exit_code() as i32)
}

/// `name.kvtrec` -> `name.scrubbed.kvtrec`, next to it.
pub fn scrubbed_name(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{stem}.scrubbed.kvtrec"))
}
