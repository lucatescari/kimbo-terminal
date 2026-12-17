//! `vt-record`: record a terminal session for kimbo-vt's replay tests, and
//! scrub it before it is shared. See docs/recording-sessions.md.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;
use vt_record::format::{self, Frame};
use vt_record::paths::{check_out_path, repo_root};
use vt_record::record::{self, Options};
use vt_record::scrub::{self, mask, Category, Secrets};

const USAGE: &str = "usage:
  vt-record record [--size COLSxROWS] --out recordings/local/NAME.kvtrec -- COMMAND [ARGS...]
  vt-record scrub IN.kvtrec --out OUT.kvtrec [--extra TEXT]...
      [--user TEXT] [--home PATH] [--host TEXT] [--name TEXT]   more literals of that kind
      [--no-detect]   read nothing from the environment (for tests only)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("record") => record_cmd(&args[1..]),
        Some("scrub") => scrub_cmd(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("vt-record: {msg}");
            ExitCode::from(2)
        }
    }
}

fn record_cmd(args: &[String]) -> Result<ExitCode, String> {
    let mut out = None;
    let mut size = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                out = Some(PathBuf::from(value(args, i)?));
                i += 2;
            }
            "--size" => {
                let v = value(args, i)?;
                let parsed = v
                    .split_once('x')
                    .and_then(|(c, r)| Some((c.parse::<u16>().ok()?, r.parse::<u16>().ok()?)))
                    .filter(|&(c, r)| c > 0 && r > 0)
                    .ok_or_else(|| format!("bad --size {v:?}, expected COLSxROWS"))?;
                size = Some(parsed);
                i += 2;
            }
            "--" => {
                i += 1;
                break;
            }
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let out = out.ok_or_else(|| format!("--out is required\n{USAGE}"))?;
    let code = record::record(&Options {
        out,
        size,
        command: args[i..].to_vec(),
    })?;
    Ok(ExitCode::from(code.clamp(0, 255) as u8))
}

fn value(args: &[String], i: usize) -> Result<&str, String> {
    args.get(i + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("{} needs a value\n{USAGE}", args[i]))
}

fn scrub_cmd(args: &[String]) -> Result<ExitCode, String> {
    let mut input = None;
    let mut out = None;
    let mut extra = Vec::new();
    let mut named = Vec::new();
    let mut detect = true;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                out = Some(PathBuf::from(value(args, i)?));
                i += 2;
            }
            "--extra" => {
                extra.push(value(args, i)?.to_string());
                i += 2;
            }
            "--user" | "--home" | "--host" | "--name" => {
                let category = match args[i].as_str() {
                    "--user" => Category::User,
                    "--home" => Category::Home,
                    "--host" => Category::Host,
                    _ => Category::Name,
                };
                named.push((category, value(args, i)?.to_string()));
                i += 2;
            }
            "--no-detect" => {
                detect = false;
                i += 1;
            }
            a if !a.starts_with("--") && input.is_none() => {
                input = Some(PathBuf::from(a));
                i += 1;
            }
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let input = input.ok_or_else(|| format!("no input recording\n{USAGE}"))?;
    let out = out.ok_or_else(|| format!("--out is required\n{USAGE}"))?;

    let rec = format::read(&input).map_err(|e| format!("cannot read {}: {e}", input.display()))?;
    let out = check_out_path(&out, &repo_root())?;
    if same_file(&input, &out) {
        return Err(format!(
            "refusing to write {}: it is the input; write the scrubbed copy to another file",
            out.display()
        ));
    }

    let mut secrets = if detect {
        Secrets::detect(&[])
    } else {
        Secrets::new()
    };
    for (category, literal) in &named {
        secrets.add(*category, literal);
    }
    for e in &extra {
        secrets.add(Category::Extra, e);
    }
    let has = |c: Category| secrets.literals().iter().any(|(k, _)| *k == c);
    if !has(Category::User) && !has(Category::Home) {
        return Err("no user name or home folder to look for (USER and HOME are unset; name them with --user and --home); refusing to scrub without them".into());
    }

    let (scrubbed, report) = scrub::scrub_recording(&rec, &secrets);
    let all: Vec<u8> = scrubbed
        .frames
        .iter()
        .filter_map(|f| match f {
            Frame::Output(b) => Some(b.as_slice()),
            Frame::Resize(..) => None,
        })
        .flatten()
        .copied()
        .collect();
    // The accounts the scrub found in the stream are checked as well.
    let mut checked = secrets.clone();
    for (c, l) in report.found_literals() {
        checked.add(*c, l);
    }
    let left = scrub::remaining(&all, &checked);
    let on_screen = scrub::screen_check(&scrubbed, &checked);

    println!("vt-record scrub: {} -> {}", input.display(), out.display());
    println!("searched for {} literals:", secrets.literals().len());
    for (c, l) in secrets.literals() {
        println!("  {:<9} {}", c.to_string(), mask(l));
    }
    print!("{}", report.summary());
    if !left.is_empty() || !on_screen.is_empty() {
        println!("self-check FAILED:");
        for (c, l) in &left {
            println!("  still in the output: {:<9} {}", c.to_string(), mask(l));
        }
        for h in on_screen.iter().take(20) {
            println!(
                "  on screen after frame {}: {:<9} {}",
                h.frame,
                h.category.to_string(),
                mask(&h.piece)
            );
        }
        println!("nothing was written.");
        return Ok(ExitCode::from(1));
    }
    // Never overwrite: an earlier scrubbed copy stays until it is deleted.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out)
        .map_err(|e| {
            format!(
                "cannot create {}: {e} (scrubbed copies are never overwritten)",
                out.display()
            )
        })?;
    std::io::Write::write_all(&mut file, &format::encode(&scrubbed))
        .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    println!(
        "self-check passed: none of the {} literals remain in the bytes, and no piece of four characters of one shows on screen",
        secrets.literals().len()
    );
    println!("wrote {}", out.display());
    println!("send the summary above (not the recording) for approval.");
    Ok(ExitCode::SUCCESS)
}

/// Whether `a` and `b` name the same file (same path once resolved, or the
/// same inode).
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if let (Ok(x), Ok(y)) = (a.canonicalize(), b.canonicalize()) {
        if x == y {
            return true;
        }
    }
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}
