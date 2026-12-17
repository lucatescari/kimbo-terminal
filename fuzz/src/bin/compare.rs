//! Prints how kimbo-vt and Ghostty differ on one input at 80x24, for
//! reading a `differential` finding: a file path, or `-e` and the input
//! escaped as in differences.toml.
//! `cargo +nightly run --release --features ghostty --bin compare -- <file>`

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = match args.as_slice() {
        [flag, s] if flag == "-e" => vt_reference::unescape(s),
        [path] => std::fs::read(path).expect("the input file"),
        _ => {
            eprintln!("usage: compare <file> | compare -e <escaped input>");
            std::process::exit(2);
        }
    };
    println!("input: {}", vt_reference::escape(&bytes));
    match vt_reference::compare(80, 24, &bytes) {
        Ok(()) => println!("no difference (or exactly as differences.toml records)"),
        Err(diffs) => {
            for d in diffs.iter().take(40) {
                println!("{d}");
            }
            if diffs.len() > 40 {
                println!("and {} more lines", diffs.len() - 40);
            }
            std::process::exit(1);
        }
    }
}
