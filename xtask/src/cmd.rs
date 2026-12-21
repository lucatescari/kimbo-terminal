//! Running a child process with a deadline, its output collected in a file
//! (a pipe that nobody drains while we wait would fill and stall the child).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Outcome {
    pub success: bool,
    pub timed_out: bool,
    pub output: String,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

pub fn run(
    argv: &[String],
    cwd: &Path,
    env: &[(&str, &str)],
    deadline: Option<Instant>,
) -> io::Result<Outcome> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let name = format!(
        "xtask-{}-{}.out",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let mut file = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?);
    for (key, value) in env {
        command.env(key, value);
    }
    let result = wait(command.spawn()?, deadline);
    let mut output = String::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_string(&mut output)?;
    drop(file);
    if let Err(err) = std::fs::remove_file(&path) {
        eprintln!("xtask: could not remove {}: {err}", path.display());
    }
    let (success, timed_out) = result?;
    Ok(Outcome {
        success,
        timed_out,
        output,
    })
}

fn wait(mut child: std::process::Child, deadline: Option<Instant>) -> io::Result<(bool, bool)> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status.success(), false));
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            child.kill()?;
            child.wait()?;
            return Ok((false, true));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The last `n` lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

pub fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_output_and_status() {
        let out = run(
            &strings(&["sh", "-c", "echo out; echo err >&2; exit 3"]),
            Path::new("."),
            &[],
            None,
        )
        .expect("sh runs");
        assert!(!out.success);
        assert!(!out.timed_out);
        assert!(out.output.contains("out"));
        assert!(out.output.contains("err"));
    }

    #[test]
    fn kills_at_the_deadline() {
        let start = Instant::now();
        let out = run(
            &strings(&["sleep", "5"]),
            Path::new("."),
            &[],
            Some(Instant::now() + Duration::from_millis(200)),
        )
        .expect("sleep runs");
        assert!(out.timed_out);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn passes_env() {
        let out = run(
            &strings(&["sh", "-c", "printf %s \"$XTASK_PROBE\""]),
            Path::new("."),
            &[("XTASK_PROBE", "seen")],
            None,
        )
        .expect("sh runs");
        assert_eq!(out.output, "seen");
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail("a\nb\nc\nd", 2), "c\nd");
        assert_eq!(tail("a", 5), "a");
    }
}
