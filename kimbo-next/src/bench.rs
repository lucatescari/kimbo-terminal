//! The spike 1b footprint and throughput harness. Compiled into every
//! build and inert unless `kimbo-next` is started with `--bench` or
//! `--bench-gen` (see [`parse_args`]).
//!
//! `kimbo-next --bench <scenario> --bench-out <file.json>` opens one real
//! window (real gpui `Application`, real Metal), runs the scenario, writes
//! its result as JSON and quits. Every pane runs `/bin/sh` with an empty
//! `ENV` and a `HOME` inside the data dir (`--data-dir`, a new temporary
//! directory when not given), never the user's shell config, and the data
//! dir may not be the live Kimbo's or kimbo-next's own. The engine is the
//! one `KIMBO_NEXT_ENGINE` picks.
//!
//! Scenarios:
//!
//! - `idle1`: one idle shell.
//! - `idle10`: ten idle shells in ten tabs; the nine hidden ones are
//!   hibernated before the result is taken.
//! - `full10`: ten tabs, each fills its 10,000 lines of history (12,000
//!   lines of 20 to 159 characters, every fourth coloured, a wide
//!   character in every seventh, as kimbo-vt's `full_scrollback` bench);
//!   the nine hidden ones are hibernated, the one in front stays visible.
//! - `cat238`: one tab runs `cat` of `--bench-file` (238 MB from
//!   `--bench-gen cat`), typed into its shell once it has drawn its first
//!   frame (so its grid is fitted to the window, as for a user).
//! - `throughput`: the same with the 200 MB file `--bench-gen cat
//!   --bench-bytes 200000000` makes.
//!
//! The memory the bars are about (macOS `footprint`) is sampled from
//! outside by `scripts/bench-1b.sh`, which also generates the input files
//! with `--bench-gen` (kimbo-vt's `feed_cat` mix: 70 % ASCII lines, 20 %
//! `ls --color` style SGR, 10 % Unicode, the same bytes the engine benches
//! see).
//!
//! The JSON: `scenario`, `engine`, `bytes` (the input file's size for the
//! `cat` scenarios, else the output fed), `seconds` (from typing the `cat`
//! command to the end marker title for the `cat` scenarios, else from
//! opening the window to the measurement), `frames` (drawn by all tabs),
//! `engine_memory_bytes` (all tabs' engines at the end), and a few extras
//! (`bytes_fed`, `mb_per_s`, `engine_memory_peak_bytes`, `tabs`,
//! `hibernated_tabs`, `history_lines_min`, `grids`, `hibernate_ms_max`,
//! `hibernate_ms_mean`, `window_active`, `forced_draws`).
//!
//! Frames: gpui draws a window only while AppKit reports it visible (not
//! occluded) and throttles one that is not active. With the screen locked
//! neither holds and the window draws almost nothing, so a run would
//! measure the PTY and the engine without the drawing. `--bench-draw <hz>`
//! then makes the bench call gpui's `Window::draw` itself at that rate
//! (layout and paint, so the view copies and shapes its rows as for a real
//! frame); the Metal present is skipped. A result says how many frames
//! were forced that way. Forced draws happen only while the bench polls
//! (waiting for prompts, output and hibernation), not during the settle
//! time or the hold before quitting; `idle1` waits for nothing after its
//! first frame and so forces none.
//!
//! By default the bench window is shown but never focused, and the app is
//! never activated, so a user typing elsewhere cannot reach the bench
//! shell. gpui does not draw such a window either, so for real frames (no
//! `--bench-draw`) pass `--bench-focus`: the app activates and the window
//! takes focus, draws and presents like a window in use. Nobody may type
//! or click during such a run: keys would reach the bench shell (an
//! isolated `/bin/sh` in a temp home) and spoil the numbers. A focused
//! window must also stay uncovered on an unlocked screen.
//!
//! During a run the bench reads every engine's `memory_bytes()` on the UI
//! thread every 250 ms, taking each engine's lock; in the `cat` scenarios
//! that competes with the reader thread, so it can only lower throughput.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, WindowHandle};

use crate::engine::EngineKind;
use crate::term_view::TerminalLaunch;
use crate::KimboWindow;

#[allow(clippy::all)]
#[path = "../crates/kimbo-vt/benches/inputs.rs"]
mod inputs;

/// The title the `cat` and `full10` commands set once their output is
/// done: the end marker the bench waits for.
pub const DONE_TITLE: &str = "kimbo-bench-done";
/// Bytes of the `throughput` input file.
pub const THROUGHPUT_BYTES: u64 = 200_000_000;
/// Bytes of the `cat238` input file.
pub const CAT_BYTES: u64 = inputs::CAT_BYTES as u64;
/// Tabs in `idle10` and `full10`.
const TEN: usize = 10;
/// Lines `full10` prints in each tab (more than the 10,000 of history).
const FILL_LINES: usize = 12_000;
/// How often the bench looks at the panes.
const POLL: Duration = Duration::from_millis(2);
/// How long a new tab waits for its first frame before the bench goes on
/// without it.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);
/// How often the engines' own memory is sampled during a run.
const MEMORY_POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Idle1,
    Idle10,
    Full10,
    Cat238,
    Throughput,
}

impl Scenario {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "idle1" => Scenario::Idle1,
            "idle10" => Scenario::Idle10,
            "full10" => Scenario::Full10,
            "cat238" => Scenario::Cat238,
            "throughput" => Scenario::Throughput,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Scenario::Idle1 => "idle1",
            Scenario::Idle10 => "idle10",
            Scenario::Full10 => "full10",
            Scenario::Cat238 => "cat238",
            Scenario::Throughput => "throughput",
        }
    }

    fn needs_file(self) -> bool {
        matches!(self, Scenario::Cat238 | Scenario::Throughput)
    }

    fn tabs(self) -> usize {
        match self {
            Scenario::Idle10 | Scenario::Full10 => TEN,
            _ => 1,
        }
    }
}

/// A bench run.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchArgs {
    pub scenario: Scenario,
    pub out: PathBuf,
    pub data_dir: Option<PathBuf>,
    pub file: Option<PathBuf>,
    /// Idle time before the result is taken.
    pub settle: Duration,
    /// Time the app stays up after writing the result, so a sampler from
    /// outside can read the settled footprint.
    pub hold: Duration,
    /// The run is ended (exit code 3) after this.
    pub timeout: Duration,
    /// Draw the window this often (`--bench-draw <hz>`) whether or not
    /// AppKit asks for frames (a locked screen).
    pub draw_every: Option<Duration>,
    /// Activate the app and focus the window (`--bench-focus`), so gpui
    /// draws real frames.
    pub focus: bool,
}

/// An input file for the bench.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenKind {
    /// kimbo-vt's `feed_cat` mix, `bytes` long.
    Cat,
    /// What `full10` prints in each tab.
    Fill,
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// The app as usual.
    App,
    Bench(BenchArgs),
    Gen {
        kind: GenKind,
        out: PathBuf,
        bytes: u64,
    },
}

fn seconds(flag: &str, value: &str) -> Result<Duration, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(Duration::from_secs_f64)
        .ok_or_else(|| format!("{flag} wants seconds, got {value:?}"))
}

/// Reads the command line (without the program name). Arguments that are
/// not the bench's are left to the app, as before; once one of the bench's
/// flags is there, every argument must be one of them.
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let args: Vec<String> = args.into_iter().collect();
    let ours = |a: &String| a.starts_with("--bench") || a == "--data-dir";
    if !args.iter().any(ours) {
        return Ok(Command::App);
    }
    let mut scenario = None;
    let mut gen = None;
    let mut out = None;
    let mut data_dir = None;
    let mut file = None;
    let mut bytes = None;
    let mut settle = None;
    let mut hold = Duration::from_secs(2);
    let mut timeout = Duration::from_secs(600);
    let mut draw_every = None;
    let mut focus = false;
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--bench" => {
                let name = value()?;
                scenario = Some(
                    Scenario::parse(&name)
                        .ok_or_else(|| format!("unknown bench scenario {name:?} (idle1, idle10, full10, cat238, throughput)"))?,
                );
            }
            "--bench-gen" => {
                gen = Some(match value()?.as_str() {
                    "cat" => GenKind::Cat,
                    "fill" => GenKind::Fill,
                    other => return Err(format!("unknown --bench-gen kind {other:?} (cat, fill)")),
                });
            }
            "--bench-out" => out = Some(PathBuf::from(value()?)),
            "--data-dir" => data_dir = Some(PathBuf::from(value()?)),
            "--bench-file" => file = Some(PathBuf::from(value()?)),
            "--bench-bytes" => {
                let v = value()?;
                bytes = Some(
                    v.parse::<u64>()
                        .map_err(|_| format!("--bench-bytes wants a byte count, got {v:?}"))?,
                );
            }
            "--bench-settle" => settle = Some(seconds(&flag, &value()?)?),
            "--bench-hold" => hold = seconds(&flag, &value()?)?,
            "--bench-timeout" => timeout = seconds(&flag, &value()?)?,
            "--bench-draw" => {
                let v = value()?;
                let hz = v
                    .parse::<f64>()
                    .ok()
                    .filter(|hz| hz.is_finite() && *hz > 0.0)
                    .ok_or_else(|| format!("--bench-draw wants frames per second, got {v:?}"))?;
                draw_every = Some(Duration::from_secs_f64(1.0 / hz));
            }
            "--bench-focus" => focus = true,
            other => return Err(format!("unknown argument {other:?} in a bench run")),
        }
    }
    let out = out.ok_or("--bench-out <file> is required")?;
    match (scenario, gen) {
        (Some(_), Some(_)) => Err("--bench and --bench-gen do not go together".into()),
        (None, None) => Err("--bench <scenario> or --bench-gen <kind> is required".into()),
        (None, Some(kind)) => Ok(Command::Gen {
            kind,
            out,
            bytes: bytes.unwrap_or(CAT_BYTES),
        }),
        (Some(scenario), None) => {
            if scenario.needs_file() && file.is_none() {
                return Err(format!(
                    "--bench {} needs --bench-file <file>",
                    scenario.name()
                ));
            }
            Ok(Command::Bench(BenchArgs {
                scenario,
                out,
                data_dir,
                file,
                settle: settle.unwrap_or(match scenario {
                    Scenario::Idle1 => Duration::from_secs(3),
                    _ => Duration::from_secs(1),
                }),
                hold,
                timeout,
                draw_every,
                focus,
            }))
        }
    }
}

/// Runs a bench command; returns the process exit code. A bench run quits
/// the app itself (exit code 0) and only returns on an error.
pub fn run(command: Command) -> i32 {
    match command {
        Command::App => {
            crate::run();
            0
        }
        Command::Gen { kind, out, bytes } => match generate(kind, &out, bytes) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("kimbo-next: {error:#}");
                1
            }
        },
        Command::Bench(args) => match run_bench(args) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("kimbo-next: bench: {error:#}");
                1
            }
        },
    }
}

/// kimbo-vt's `feed_cat` bytes, cut at `bytes`.
fn generate(kind: GenKind, out: &Path, bytes: u64) -> anyhow::Result<()> {
    let mut w = std::io::BufWriter::new(std::fs::File::create(out)?);
    match kind {
        GenKind::Cat => {
            let block = inputs::cat_block();
            let mut left = bytes as usize;
            while left > 0 {
                let n = block.len().min(left);
                w.write_all(&block[..n])?;
                left -= n;
            }
        }
        GenKind::Fill => w.write_all(&fill_bytes())?,
    }
    w.flush()?;
    Ok(())
}

/// What `full10` prints in each tab: kimbo-vt's `full_scrollback` lines.
fn fill_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    for i in 0..FILL_LINES {
        if i % 4 == 0 {
            bytes.extend_from_slice(b"\x1b[32m");
        }
        let len = 20 + (i * 37) % 140;
        for j in 0..len {
            bytes.push(b'a' + ((i + j) % 26) as u8);
        }
        if i % 7 == 0 {
            bytes.extend_from_slice("\u{4e00}".as_bytes());
        }
        bytes.extend_from_slice(b"\x1b[0m\r\n");
    }
    bytes
}

/// Data dirs a bench must never use: the live Kimbo's and kimbo-next's
/// own.
fn forbidden_data_dir(dir: &Path) -> bool {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return false;
    };
    let support = home.join("Library/Application Support");
    [
        support.join("kimbo"),
        support.join("kimbo-next"),
        home.join("Library/WebKit/com.kimbo.terminal"),
    ]
    .iter()
    .any(|f| dir.starts_with(f))
}

/// The line the bench types into a tab: `cat` of `file`, then the end
/// marker as the window title.
fn cat_command(file: &Path) -> anyhow::Result<String> {
    let path = file.display().to_string();
    anyhow::ensure!(
        !path.contains('\''),
        "{path}: a bench file path may not contain a single quote"
    );
    Ok(format!(
        "cat '{path}'; printf '\\033]2;{DONE_TITLE}\\007'\n"
    ))
}

fn run_bench(args: BenchArgs) -> anyhow::Result<()> {
    let wanted = std::env::var(EngineKind::ENV).unwrap_or_default();
    if wanted == "alacritty" && !cfg!(feature = "engine-alacritty") {
        anyhow::bail!(
            "{}=alacritty but this build has no alacritty engine (build with --features engine-alacritty)",
            EngineKind::ENV
        );
    }
    let data_dir = match &args.data_dir {
        Some(dir) => dir.clone(),
        None => std::env::temp_dir().join(format!("kimbo-next-bench-{}", std::process::id())),
    };
    if forbidden_data_dir(&data_dir) {
        anyhow::bail!(
            "{} is a live data dir; a bench needs a temporary one",
            data_dir.display()
        );
    }
    std::fs::create_dir_all(&data_dir)?;
    let home = data_dir.join("home");
    let file = match args.scenario {
        Scenario::Full10 => {
            let fill = data_dir.join("fill.txt");
            generate(GenKind::Fill, &fill, 0)?;
            Some(fill)
        }
        _ => args.file.clone(),
    };
    let command = match &file {
        Some(file) => {
            let file = std::fs::canonicalize(file)
                .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
            Some(cat_command(&file)?)
        }
        None => None,
    };

    let timeout = args.timeout;
    let scenario = args.scenario;
    std::thread::spawn(move || {
        std::thread::sleep(timeout);
        eprintln!(
            "kimbo-next: bench {} still running after {timeout:?}, ending it",
            scenario.name()
        );
        std::process::exit(3);
    });

    crate::application().run(move |cx| {
        crate::init(cx);
        cx.set_global(TerminalLaunch::isolated_sh(home));
        // Only with `--bench-focus`: otherwise the bench window must never
        // take focus, or a user typing elsewhere could send keys into the
        // bench's shell.
        if args.focus {
            cx.activate(true);
        }
        cx.spawn(
            async move |cx: &mut AsyncApp| match drive(&args, command, cx).await {
                Ok(result) => {
                    if let Err(error) = write_result(&args.out, &result) {
                        eprintln!("kimbo-next: bench: {error:#}");
                        std::process::exit(1);
                    }
                    if !args.hold.is_zero() {
                        cx.background_executor().timer(args.hold).await;
                    }
                    cx.update(|cx| cx.quit());
                }
                Err(error) => {
                    eprintln!("kimbo-next: bench {}: {error:#}", args.scenario.name());
                    std::process::exit(1);
                }
            },
        )
        .detach();
    });
    // AppKit's terminate: ends the process on quit; reaching here means the
    // run loop returned without it.
    Ok(())
}

/// What a run measured.
#[derive(Clone, Debug, Default)]
struct Measured {
    scenario: &'static str,
    engine: String,
    bytes: u64,
    bytes_fed: u64,
    seconds: f64,
    frames: u64,
    engine_memory_bytes: u64,
    engine_memory_peak_bytes: u64,
    tabs: usize,
    hibernated_tabs: usize,
    history_lines_min: usize,
    /// Each tab's history and grid size, `history@colsxrows`.
    grids: Vec<String>,
    hibernate_ms: Vec<f64>,
    window_active: bool,
    forced_draws: u64,
}

/// A snapshot of every tab.
struct Look {
    bytes_fed: u64,
    frames: u64,
    memory: u64,
    labels_done: usize,
    hibernated: usize,
    history_min: usize,
    grids: Vec<String>,
    started: usize,
    hidden: usize,
}

fn look(
    window: &WindowHandle<KimboWindow>,
    cx: &mut AsyncApp,
    memory: bool,
) -> anyhow::Result<Look> {
    window.read_with(cx, |root, cx: &App| {
        let tabs = root.tabs();
        let mut l = Look {
            bytes_fed: 0,
            frames: 0,
            memory: 0,
            labels_done: 0,
            hibernated: 0,
            history_min: usize::MAX,
            grids: Vec::new(),
            started: 0,
            hidden: tabs.len().saturating_sub(1),
        };
        for ix in 0..tabs.len() {
            let view = tabs.view(ix).read(cx);
            let fed = view.pane().bytes_fed();
            l.bytes_fed += fed;
            l.frames += view.frames_drawn();
            if fed > 0 {
                l.started += 1;
            }
            if tabs.label(ix) == DONE_TITLE {
                l.labels_done += 1;
            }
            if tabs.is_hibernated(ix) {
                l.hibernated += 1;
            }
            if memory {
                let engine = view.pane().engine();
                l.memory += engine.memory_bytes() as u64;
                l.history_min = l.history_min.min(engine.history_len());
                let (cols, rows) = engine.size();
                l.grids
                    .push(format!("{}@{cols}x{rows}", engine.history_len()));
            }
        }
        if !memory {
            l.history_min = 0;
        }
        l
    })
}

async fn sleep(cx: &mut AsyncApp, d: Duration) {
    cx.background_executor().timer(d).await;
}

/// Waits one poll interval, and draws the window when `--bench-draw` asks
/// and a frame is due.
struct Pacer {
    every: Option<Duration>,
    next: Instant,
    forced: u64,
}

impl Pacer {
    async fn tick(
        &mut self,
        window: &WindowHandle<KimboWindow>,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        sleep(cx, POLL).await;
        let Some(every) = self.every else {
            return Ok(());
        };
        let now = Instant::now();
        if now < self.next {
            return Ok(());
        }
        self.next = now + every;
        let any: AnyWindowHandle = (*window).into();
        cx.update_window(any, |_, window, cx| {
            let arena = window.draw(cx);
            arena.clear(cx);
        })?;
        self.forced += 1;
        Ok(())
    }
}

/// Bytes fed to and frames drawn by tab `ix`.
fn tab_progress(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    cx: &mut AsyncApp,
) -> anyhow::Result<(u64, u64)> {
    window.read_with(cx, |root, cx: &App| {
        let view = root.tabs().view(ix).read(cx);
        (view.pane().bytes_fed(), view.frames_drawn())
    })
}

/// Types `line` into tab `ix`'s shell (the pane's input, as a paste would
/// go; no OS input events).
fn type_line(
    window: &WindowHandle<KimboWindow>,
    ix: usize,
    line: &str,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let taken = window.read_with(cx, |root, cx: &App| {
        root.tabs().view(ix).read(cx).pane().write(line.as_bytes())
    })?;
    anyhow::ensure!(taken, "tab {ix} refused the command");
    Ok(())
}

async fn drive(
    args: &BenchArgs,
    command: Option<String>,
    cx: &mut AsyncApp,
) -> anyhow::Result<Measured> {
    let opened = Instant::now();
    // Shown (ordered to the front); focused only with `--bench-focus`. See
    // the module doc for what that means for real frames.
    let focus = args.focus;
    let window = cx
        .update(|cx| {
            let options = gpui::WindowOptions {
                focus,
                ..crate::main_window_options(cx)
            };
            crate::window::open_window_with(options, cx)
        })
        .await?;
    let tabs = args.scenario.tabs();
    let mut m = Measured {
        scenario: args.scenario.name(),
        engine: match EngineKind::from_env() {
            EngineKind::KimboVt => "kimbo-vt".into(),
            EngineKind::Alacritty => "alacritty".into(),
        },
        tabs,
        ..Measured::default()
    };
    let mut next_memory = Instant::now();
    let mut peak = 0u64;
    let mut pacer = Pacer {
        every: args.draw_every,
        next: Instant::now(),
        forced: 0,
    };
    let sample = |l: &Look, peak: &mut u64| *peak = (*peak).max(l.memory);

    // The tabs open one at a time, as a user opens them: each shows its
    // prompt and draws its first frame (which fits its grid to the window)
    // before anything runs in it and before the next one opens. Without
    // frames (`--draw real` on a locked screen) a tab gets
    // `FIRST_FRAME_WAIT` and keeps the 80x24 it started with.
    for ix in 0..tabs {
        if ix > 0 {
            window.update(cx, |root, window, cx| root.new_tab(window, cx))?;
        }
        let count = window.read_with(cx, |root, _| root.tabs().len())?;
        anyhow::ensure!(count == ix + 1, "tab {ix} did not open");
        let since = Instant::now();
        loop {
            let (fed, frames) = tab_progress(&window, ix, cx)?;
            if fed > 0 && (frames > 0 || since.elapsed() > FIRST_FRAME_WAIT) {
                break;
            }
            pacer.tick(&window, cx).await?;
        }
        if args.scenario == Scenario::Full10 {
            if let Some(command) = &command {
                type_line(&window, ix, command, cx)?;
            }
        }
    }

    match args.scenario {
        Scenario::Cat238 | Scenario::Throughput => {
            // From typing the command to the marker title: cat's start-up,
            // the PTY, the engine and the drawing, end to end.
            let command = command.as_deref().unwrap_or_default();
            let (fed_before, frames_before) = tab_progress(&window, 0, cx)?;
            let start = Instant::now();
            type_line(&window, 0, command, cx)?;
            let end = loop {
                let due = Instant::now() >= next_memory;
                let l = look(&window, cx, due)?;
                if due {
                    sample(&l, &mut peak);
                    next_memory = Instant::now() + MEMORY_POLL;
                }
                if l.labels_done == 1 {
                    break (Instant::now(), l);
                }
                pacer.tick(&window, cx).await?;
            };
            m.seconds = (end.0 - start).as_secs_f64();
            m.bytes = args
                .file
                .as_ref()
                .map(std::fs::metadata)
                .transpose()?
                .map_or(0, |meta| meta.len());
            m.bytes_fed = end.1.bytes_fed - fed_before;
            m.frames = end.1.frames - frames_before;
            sleep(cx, args.settle).await;
        }
        Scenario::Idle1 | Scenario::Idle10 | Scenario::Full10 => {
            let full = args.scenario == Scenario::Full10;
            loop {
                let due = Instant::now() >= next_memory;
                let l = look(&window, cx, due)?;
                if due {
                    sample(&l, &mut peak);
                    next_memory = Instant::now() + MEMORY_POLL;
                }
                let ready = !full || l.labels_done == tabs;
                if ready && l.hibernated >= l.hidden {
                    break;
                }
                pacer.tick(&window, cx).await?;
            }
            sleep(cx, args.settle).await;
            let l = look(&window, cx, false)?;
            m.seconds = opened.elapsed().as_secs_f64();
            m.bytes = l.bytes_fed;
            m.bytes_fed = l.bytes_fed;
            m.frames = l.frames;
        }
    }

    let l = look(&window, cx, true)?;
    sample(&l, &mut peak);
    m.engine_memory_bytes = l.memory;
    m.engine_memory_peak_bytes = peak;
    m.hibernated_tabs = l.hibernated;
    m.history_lines_min = l.history_min;
    m.grids = l.grids.clone();
    let (hibernate_ms, active) = window.update(cx, |root, window, _| {
        let tabs = root.tabs();
        let times: Vec<f64> = (0..tabs.len())
            .filter_map(|ix| tabs.hibernate_took(ix))
            .map(|d| d.as_secs_f64() * 1000.0)
            .collect();
        (times, window.is_window_active())
    })?;
    m.hibernate_ms = hibernate_ms;
    m.window_active = active;
    m.forced_draws = pacer.forced;
    Ok(m)
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn to_json(m: &Measured) -> String {
    // The input file's size, not `bytes_fed`: the tty turns each LF into
    // CR LF, which would flatter the rate by about 1.4 %.
    let mb_per_s = if m.seconds > 0.0 {
        m.bytes as f64 / 1e6 / m.seconds
    } else {
        0.0
    };
    let max = m.hibernate_ms.iter().copied().fold(0.0f64, f64::max);
    let mean = if m.hibernate_ms.is_empty() {
        0.0
    } else {
        m.hibernate_ms.iter().sum::<f64>() / m.hibernate_ms.len() as f64
    };
    format!(
        concat!(
            "{{\"scenario\": {}, \"engine\": {}, \"bytes\": {}, \"seconds\": {:.6}, ",
            "\"frames\": {}, \"engine_memory_bytes\": {}, \"bytes_fed\": {}, ",
            "\"mb_per_s\": {:.3}, \"engine_memory_peak_bytes\": {}, \"tabs\": {}, ",
            "\"hibernated_tabs\": {}, \"history_lines_min\": {}, ",
            "\"hibernate_ms_max\": {:.3}, \"hibernate_ms_mean\": {:.3}, ",
            "\"window_active\": {}, \"forced_draws\": {}, \"grids\": [{}]}}\n"
        ),
        json_string(m.scenario),
        json_string(&m.engine),
        m.bytes,
        m.seconds,
        m.frames,
        m.engine_memory_bytes,
        m.bytes_fed,
        mb_per_s,
        m.engine_memory_peak_bytes,
        m.tabs,
        m.hibernated_tabs,
        m.history_lines_min,
        max,
        mean,
        m.window_active,
        m.forced_draws,
        m.grids
            .iter()
            .map(|g| json_string(g))
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// Writes the result whole (a temporary file renamed into place), so a
/// reader polling for the file never sees half of it.
fn write_result(out: &Path, m: &Measured) -> anyhow::Result<()> {
    let tmp = out.with_extension("json.partial");
    std::fs::write(&tmp, to_json(m))?;
    std::fs::rename(&tmp, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_bench_flag_is_the_app() {
        assert_eq!(parse(&[]), Ok(Command::App));
        assert_eq!(parse(&["--something-else"]), Ok(Command::App));
    }

    #[test]
    fn bench_flags_parse() {
        let Ok(Command::Bench(b)) = parse(&[
            "--bench",
            "cat238",
            "--bench-out",
            "/tmp/x.json",
            "--bench-file",
            "/tmp/cat.bin",
            "--data-dir",
            "/tmp/d",
            "--bench-hold",
            "0.5",
        ]) else {
            panic!("a bench command");
        };
        assert_eq!(b.scenario, Scenario::Cat238);
        assert_eq!(b.file.as_deref(), Some(Path::new("/tmp/cat.bin")));
        assert_eq!(b.data_dir.as_deref(), Some(Path::new("/tmp/d")));
        assert_eq!(b.hold, Duration::from_millis(500));
        assert!(!b.focus, "the bench window takes focus only when asked");
        let Ok(Command::Bench(b)) = parse(&[
            "--bench",
            "idle1",
            "--bench-out",
            "/tmp/x.json",
            "--bench-focus",
        ]) else {
            panic!("a bench command");
        };
        assert!(b.focus);
    }

    #[test]
    fn bad_bench_commands_are_refused() {
        assert!(parse(&["--bench", "nope", "--bench-out", "x"])
            .unwrap_err()
            .contains("unknown bench scenario"));
        assert!(parse(&["--bench", "idle1"]).is_err(), "no --bench-out");
        assert!(
            parse(&["--bench", "throughput", "--bench-out", "x"]).is_err(),
            "no --bench-file"
        );
        assert!(parse(&["--bench", "idle1", "--bench-out", "x", "--zoom"]).is_err());
        assert!(parse(&[
            "--bench",
            "idle1",
            "--bench-out",
            "x",
            "--bench-settle",
            "-1"
        ])
        .is_err());
    }

    #[test]
    fn live_data_dirs_are_forbidden() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        assert!(forbidden_data_dir(
            &home.join("Library/Application Support/kimbo")
        ));
        assert!(forbidden_data_dir(
            &home.join("Library/Application Support/kimbo-next/x")
        ));
        assert!(!forbidden_data_dir(&std::env::temp_dir().join("b")));
    }

    #[test]
    fn generated_cat_input_is_the_engine_benches_mix() {
        let dir = std::env::temp_dir().join(format!("kimbo-next-gen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cat.bin");
        let n = (3 << 20) + 12_345;
        generate(GenKind::Cat, &path, n).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bytes.len() as u64, n);
        let block = inputs::cat_block();
        assert_eq!(&bytes[..block.len()], &block[..]);
        assert_eq!(&bytes[block.len()..2 * block.len()], &block[..]);
    }

    #[test]
    fn json_has_the_fields() {
        let m = Measured {
            scenario: "idle1",
            engine: "kimbo-vt".into(),
            bytes: 10,
            seconds: 0.5,
            ..Measured::default()
        };
        let j = to_json(&m);
        for f in [
            "\"scenario\": \"idle1\"",
            "\"bytes\": 10",
            "\"seconds\": 0.5",
            "\"frames\": 0",
            "\"engine_memory_bytes\": 0",
        ] {
            assert!(j.contains(f), "{f} in {j}");
        }
    }
}
