fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--self-test <out.json>`: the data isolation check (tests/data_isolation.rs).
    match kimbo_next::self_test::parse_args(&args) {
        Some(Ok(test)) => std::process::exit(kimbo_next::self_test::run(test)),
        Some(Err(error)) => {
            eprintln!("kimbo-next: {error}");
            std::process::exit(2);
        }
        None => {}
    }
    // Without a bench flag (`--bench`, `--bench-gen`, `--data-dir`) this
    // is the app as always; see `kimbo_next::bench`.
    match kimbo_next::bench::parse_args(args) {
        Ok(kimbo_next::bench::Command::App) => kimbo_next::run(),
        Ok(command) => std::process::exit(kimbo_next::bench::run(command)),
        Err(error) => {
            eprintln!("kimbo-next: {error}");
            std::process::exit(2);
        }
    }
}
