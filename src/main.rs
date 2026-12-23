fn main() {
    // `--cli ...`: the command line tool (`packaging/bin/kimbo`),
    // before anything else and before gpui: it hands folders to the app
    // with `/usr/bin/open` and never opens a window itself.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if raw.first().is_some_and(|a| a == "--cli") {
        std::process::exit(cli_main(&raw[1..]));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--self-test <out.json>`: the data isolation check (tests/data_isolation.rs),
    // only with KIMBO_SELF_TEST=1.
    let self_test_enabled = kimbo::self_test::enabled_by_env();
    match kimbo::self_test::parse_args(self_test_enabled, &args) {
        Some(Ok(test)) => std::process::exit(kimbo::self_test::run(test)),
        Some(Err(error)) => {
            eprintln!("kimbo: {error}");
            std::process::exit(2);
        }
        None => {}
    }
    // Without a bench flag (`--bench`, `--bench-gen`, `--data-dir`) this
    // is the app as always; see `kimbo::bench`.
    match kimbo::bench::parse_args(args) {
        Ok(kimbo::bench::Command::App) => {
            // Crash reports, opt-in, read once before gpui starts (turning
            // it on applies after a restart, off applies at once). Off: no client, nothing sent. On:
            // scrubbed panic reports only, no native crash reporter. The
            // guard lives as long as the app.
            // As config.toml says at launch; off when there is no `HOME`.
            let enabled = kimbo::data::DataPaths::from_env().is_some_and(|d| {
                kimbo::settings::model::load(&d)
                    .settings
                    .config
                    .telemetry
                    .enabled
            });
            let _telemetry = kimbo::telemetry::init(enabled);
            kimbo::run()
        }
        Ok(command) => std::process::exit(kimbo::bench::run(command)),
        Err(error) => {
            eprintln!("kimbo: {error}");
            std::process::exit(2);
        }
    }
}

/// The command line tool: the current folder, this bundle, `open`.
fn cli_main(args: &[std::ffi::OsString]) -> i32 {
    use kimbo::cli;
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!("{}: no current folder: {error}", cli::CLI_NAME);
            return 1;
        }
    };
    if let Some((first, rest)) = args.split_first() {
        if first == cli::show::SHOW {
            return show_main(rest, &cwd);
        }
    }
    let found = cli::running_bundle_id();
    let bundle_id = match cli::target_bundle_id(found.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("{}: {error}", cli::CLI_NAME);
            return 1;
        }
    };
    // This exact bundle (`open -a`), checked above; its id without one.
    let app = match cli::running_bundle_path() {
        Some(path) => cli::AppRef::Bundle(path),
        None => cli::AppRef::Id(bundle_id),
    };
    let mut open = cli::open_with_system(&app);
    i32::from(cli::run_cli_to(
        args,
        &cwd,
        &mut open,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    ))
}

/// `kimbo show`: from the terminal's own environment.
fn show_main(args: &[std::ffi::OsString], cwd: &std::path::Path) -> i32 {
    use kimbo::cli::show;
    let home = std::env::var_os("HOME").unwrap_or_default();
    let session = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    i32::from(show::run(
        args,
        cwd,
        session,
        &mut |request| show::ask_app(home.as_ref(), request),
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    ))
}
