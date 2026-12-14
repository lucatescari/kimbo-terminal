fn main() {
    // Without a bench flag (`--bench`, `--bench-gen`, `--data-dir`) this
    // is the app as always; see `kimbo_next::bench`.
    match kimbo_next::bench::parse_args(std::env::args().skip(1)) {
        Ok(kimbo_next::bench::Command::App) => kimbo_next::run(),
        Ok(command) => std::process::exit(kimbo_next::bench::run(command)),
        Err(error) => {
            eprintln!("kimbo-next: {error}");
            std::process::exit(2);
        }
    }
}
