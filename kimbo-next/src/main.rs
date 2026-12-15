fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--self-test <out.json>`: the data isolation check (tests/data_isolation.rs),
    // only with KIMBO_NEXT_SELF_TEST=1.
    let self_test_enabled = kimbo_next::self_test::enabled_by_env();
    match kimbo_next::self_test::parse_args(self_test_enabled, &args) {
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
        Ok(kimbo_next::bench::Command::App) => {
            // Crash reports, opt-in, read once before gpui starts (a change
            // applies after a restart). Off: no client, nothing sent. On:
            // this also starts the crash reporter, which re-runs this binary
            // and never returns from here, so nothing above may have side
            // effects. The guard lives as long as the app.
            let data = kimbo_next::data::DataPaths::from_env();
            let enabled = kimbo_next::telemetry::enabled_at_launch(data.as_ref());
            let _telemetry = kimbo_next::telemetry::init(enabled);
            kimbo_next::run()
        }
        Ok(command) => std::process::exit(kimbo_next::bench::run(command)),
        Err(error) => {
            eprintln!("kimbo-next: {error}");
            std::process::exit(2);
        }
    }
}
