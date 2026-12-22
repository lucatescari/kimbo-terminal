//! `Pane` with real PTYs: output reaches the grid, replies reach the
//! program, resizes reach the program, exit is noticed, floods stay bounded,
//! and panes do not share output.
//!
//! Every shell here is `/bin/sh` with an empty `ENV` and a temp `HOME`, so
//! no test reads the user's shell config.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use kimbo::engine::conformance::row_text;
use kimbo::engine::TerminalEngine;
use kimbo::pane::{Pane, PaneOptions, PaneState, MAX_PENDING_INPUT};

#[path = "support/failing_engine.rs"]
mod failing_engine;
use failing_engine::FailingEngine;

const COLS: u16 = 80;
const ROWS: u16 = 24;
const SCROLLBACK: usize = 10_000;
const MIB: f64 = 1024.0 * 1024.0;

/// The two tests that flood a pane with `yes` take turns. Run side by side
/// on a small CI machine, one flood starves the other's threads of CPU and
/// the lock-wait bound measures the scheduler instead of the pane.
static FLOODS: Mutex<()> = Mutex::new(());

fn one_flood_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    FLOODS.lock().unwrap_or_else(|e| e.into_inner())
}

fn temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kimbo-pane-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options(tag: &str, command: Option<&[&str]>) -> PaneOptions {
    PaneOptions {
        shell: Some("/bin/sh".into()),
        cwd: None,
        command: command.map(|argv| argv.iter().map(|s| s.to_string()).collect()),
        command_interactive: false,
        env: vec![
            ("ENV".into(), String::new()),
            ("HOME".into(), temp_home(tag).display().to_string()),
        ],
        cols: COLS,
        rows: ROWS,
        cell_px: (8, 16),
        scrollback_lines: SCROLLBACK,
        preload: None,
    }
}

fn engine() -> Box<dyn TerminalEngine> {
    kimbo::engine::new_engine(COLS, ROWS, SCROLLBACK)
}

fn spawn(tag: &str, command: Option<&[&str]>) -> Pane {
    Pane::spawn(engine(), options(tag, command)).expect("spawn pane")
}

/// The visible screen, one string per row.
fn screen(pane: &Pane) -> Vec<String> {
    let engine = pane.engine();
    let (_, rows) = engine.size();
    (0..rows as isize)
        .map(|y| row_text(&**engine, y).unwrap_or_default())
        .collect()
}

/// Poll until `pred` holds for the screen or `budget` runs out; returns the
/// last screen seen.
fn wait_screen(pane: &Pane, budget: Duration, pred: impl Fn(&[String]) -> bool) -> Vec<String> {
    let deadline = Instant::now() + budget;
    loop {
        let rows = screen(pane);
        if pred(&rows) || Instant::now() >= deadline {
            return rows;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_state(pane: &Pane, budget: Duration, pred: impl Fn(PaneState) -> bool) -> PaneState {
    let deadline = Instant::now() + budget;
    loop {
        let state = pane.state();
        if pred(state) || Instant::now() >= deadline {
            return state;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn printf_reaches_the_grid() {
    let pane = spawn("printf", Some(&["printf", "kimbo\\n"]));
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows[0].starts_with("kimbo")
    });
    assert!(rows[0].starts_with("kimbo"), "screen: {rows:#?}");
    assert_eq!(pane.state(), PaneState::Running);
    assert!(pane.bytes_fed() >= 7, "fed {} bytes", pane.bytes_fed());
}

/// A test has no bundle, so Kimbo's version is the development one.
#[test]
fn the_program_sees_kimbos_version() {
    let pane = spawn(
        "version",
        Some(&["sh", "-c", "echo \"<$TERM_PROGRAM $TERM_PROGRAM_VERSION>\""]),
    );
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| rows[0].contains('>'));
    assert_eq!(rows[0].trim_end(), "<kimbo 0.0.0-dev>");
}

/// The program asks for the device attributes (CSI c) and reads the reply
/// back from its terminal: the reply went engine -> pane -> PTY -> program.
/// The terminal is put in raw mode without echo first, so the bytes `od`
/// prints can only have come through the program's read, never from the
/// tty echoing the reply.
#[test]
fn device_attributes_reply_reaches_the_program() {
    let pane = spawn(
        "da",
        Some(&[
            "sh",
            "-c",
            "stty -icanon -echo min 1; printf \"\\033[c\"; dd bs=1 count=4 2>/dev/null | od -c",
        ]),
    );
    // od -c prints the first four reply bytes: ESC [ ? 6 (the answer is
    // CSI ? 6...c).
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| squash(r).contains("033 [ ? 6"))
    });
    assert!(
        rows.iter().any(|r| squash(r).contains("033 [ ? 6")),
        "the reply did not reach the program; screen: {rows:#?}"
    );
}

#[test]
fn resize_reaches_the_program() {
    let pane = spawn("resize", None);
    pane.resize(100, 30, (8, 16));
    assert_eq!(
        pane.engine().size(),
        (100, 30),
        "engine resized with the PTY"
    );
    pane.write(b"stty size\n");
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r.trim() == "30 100")
    });
    assert!(
        rows.iter().any(|r| r.trim() == "30 100"),
        "screen: {rows:#?}"
    );
}

#[test]
fn shell_exit_marks_pane_ended_and_stops_reader() {
    let pane = spawn("exit", Some(&["exit", "3"]));
    let state = wait_state(&pane, Duration::from_secs(5), |s| s != PaneState::Running);
    assert_eq!(state, PaneState::Exited(Some(3)));
    let deadline = Instant::now() + Duration::from_secs(1);
    while !pane.reader_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(pane.reader_finished(), "reader thread still running");
}

/// Output written just before the shell exits is on the screen by the time
/// the pane says it has ended.
#[test]
fn output_before_exit_is_drained_first() {
    let pane = spawn(
        "lastwords",
        Some(&["eval", "printf 'last-words\\n'; exit 5"]),
    );
    let state = wait_state(&pane, Duration::from_secs(5), |s| s != PaneState::Running);
    assert_eq!(state, PaneState::Exited(Some(5)));
    let rows = screen(&pane);
    assert!(
        rows.iter().any(|r| r.starts_with("last-words")),
        "screen at exit: {rows:#?}"
    );
}

/// A full 10,000-line history of 80-column `kimbo` rows in this engine.
fn full_scrollback_bytes() -> usize {
    let mut e = engine();
    e.resize(COLS, ROWS, (8, 16));
    let line = b"kimbo\r\n".repeat(SCROLLBACK + ROWS as usize + 100);
    e.feed(&line);
    e.memory_bytes()
}

#[test]
fn flood_keeps_memory_bounded_and_ui_responsive() {
    let _flood = one_flood_at_a_time();
    // A full 10,000-line tab at 80 columns is 6.48 MiB in kimbo-vt; the
    // bound is about what the pane adds.
    let full = (6.48 * MIB).max(full_scrollback_bytes() as f64);
    let bound = full + 12.0 * MIB;

    let pane = spawn(
        "flood",
        Some(&["sh", "-c", "yes kimbo | head -c 200000000"]),
    );
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    pane.set_waker(Box::new(move || {
        w.fetch_add(1, Ordering::Relaxed);
    }));

    // 200,000,000 bytes of "kimbo\n"; the tty turns each \n into \r\n.
    let flood_bytes: u64 = 200_000_000 + 200_000_000 / 6;
    let started = Instant::now();
    let budget = Duration::from_secs(600);
    let mut samples = 0u32;
    let mut peak = 0usize;
    let mut slowest_lock = Duration::ZERO;
    while pane.bytes_fed() < flood_bytes {
        assert!(
            started.elapsed() < budget,
            "flood did not finish: {} bytes fed",
            pane.bytes_fed()
        );
        std::thread::sleep(Duration::from_millis(50));
        let asked = Instant::now();
        let engine = pane.engine();
        let waited = asked.elapsed();
        let held = engine.memory_bytes() + pane.queued_bytes();
        drop(engine);
        samples += 1;
        peak = peak.max(held);
        slowest_lock = slowest_lock.max(waited);
        assert!(
            waited < Duration::from_millis(50),
            "engine lock took {waited:?} at sample {samples}"
        );
        assert!(
            (held as f64) <= bound,
            "pane holds {:.2} MiB, bound {:.2} MiB, at sample {samples}",
            held as f64 / MIB,
            bound / MIB
        );
    }
    let elapsed = started.elapsed();
    let wakes = wakes.load(Ordering::Relaxed);
    println!(
        "flood: {} bytes in {elapsed:?} ({:.1} MB/s), {samples} samples, peak {:.2} MiB \
         (bound {:.2} MiB), slowest lock {slowest_lock:?}, {wakes} wakes",
        pane.bytes_fed(),
        pane.bytes_fed() as f64 / 1e6 / elapsed.as_secs_f64(),
        peak as f64 / MIB,
        bound / MIB,
    );
    assert!(samples > 0);
    // The user sees the flood, and the history is full.
    let rows = screen(&pane);
    assert!(
        rows.iter().filter(|r| r.as_str() == "kimbo").count() >= (ROWS as usize) / 2,
        "screen after flood: {rows:#?}"
    );
    assert!(pane.engine().history_len() >= SCROLLBACK);
    // Coalesced: at most one wake per 8 ms frame interval, plus the
    // trailing one.
    let most = elapsed.as_millis() as usize / 8 + 2;
    assert!(wakes >= 1 && wakes <= most, "{wakes} wakes, at most {most}");
}

/// The waker fires after output, and the last wake comes after the last
/// output: a UI that redraws on each wake ends up showing the final screen.
#[test]
fn waker_fires_after_the_last_output() {
    let pane = Arc::new(spawn("waker", None));
    let (tx, rx) = mpsc::channel::<()>();
    let tx = Mutex::new(tx);
    pane.set_waker(Box::new(move || {
        tx.lock().unwrap().send(()).ok();
    }));
    pane.write(b"printf 'wake-%s\\n' me\n");
    // Redraw on every wake, as the UI does, until the pane goes quiet.
    let mut drawn: Vec<String> = Vec::new();
    let mut wakes = 0;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(()) => {
                wakes += 1;
                drawn = screen(&pane);
            }
            Err(_) if wakes > 0 && drawn.iter().any(|r| r.starts_with("wake-me")) => break,
            Err(_) => {}
        }
    }
    assert!(wakes >= 1, "no wake after output");
    assert!(
        drawn.iter().any(|r| r.starts_with("wake-me")),
        "the last wake's frame misses the output: {drawn:#?}"
    );
    assert_eq!(
        drawn,
        screen(&pane),
        "the last wake's frame is not the final screen"
    );
}

#[test]
fn two_panes_do_not_mix_output() {
    let a = spawn("two-a", Some(&["printf", "alpha-only\\n"]));
    let b = spawn("two-b", Some(&["printf", "bravo-only\\n"]));
    let rows_a = wait_screen(&a, Duration::from_secs(5), |r| {
        r[0].starts_with("alpha-only")
    });
    let rows_b = wait_screen(&b, Duration::from_secs(5), |r| {
        r[0].starts_with("bravo-only")
    });
    assert!(rows_a[0].starts_with("alpha-only"), "pane a: {rows_a:#?}");
    assert!(rows_b[0].starts_with("bravo-only"), "pane b: {rows_b:#?}");
    // Each pane's own command leaves the other untouched.
    a.write(b"printf 'only-in-%s\\n' a\n");
    let rows_a = wait_screen(&a, Duration::from_secs(5), |r| {
        r.iter().any(|l| l.starts_with("only-in-a"))
    });
    assert!(rows_a.iter().any(|l| l.starts_with("only-in-a")));
    let rows_b = screen(&b);
    assert!(
        !rows_a.iter().any(|l| l.contains("bravo")),
        "pane a shows b's output: {rows_a:#?}"
    );
    assert!(
        !rows_b
            .iter()
            .any(|l| l.contains("alpha") || l.contains("only-in")),
        "pane b shows a's output: {rows_b:#?}"
    );
    assert_ne!(a.bytes_fed(), 0);
    assert_ne!(b.bytes_fed(), 0);
}

/// Dropping a running pane ends its shell and its reader thread.
#[test]
fn drop_ends_the_shell_and_the_reader() {
    let pane = spawn("drop", Some(&["sleep", "30"]));
    let reader = pane.reader_probe();
    let pid = pane.pid();
    let started = Instant::now();
    drop(pane);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "drop took {:?}",
        started.elapsed()
    );
    assert!(reader.finished(), "reader thread outlived the pane");
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut alive = true;
    while alive && Instant::now() < deadline {
        // A zombie (stat Z) has ended; only a live process counts.
        alive = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .map(|o| {
                o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().starts_with('Z')
            })
            .unwrap_or(false);
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!alive, "shell {pid} still running after drop");
}

/// Kill a process group the test started, if a pane failed to.
fn kill_group(pid: u32) {
    std::process::Command::new("kill")
        .args(["-9", "--", &format!("-{pid}")])
        .stderr(std::process::Stdio::null())
        .status()
        .ok();
}

/// Writes into a program that never reads its input, while it floods
/// output, must not block: the tty input queue fills at once, and a
/// blocking write would hold the PTY for good (no resize, no reply, no
/// kill on close). Every write returns within a bound and the pane closes
/// within a bound.
#[test]
fn writes_to_a_program_that_never_reads_do_not_block() {
    let _flood = one_flood_at_a_time();
    let pane = spawn("nowrite", Some(&["sh", "-c", "stty raw -echo; yes kimbo"]));
    let pid = pane.pid();
    let pane = Arc::new(pane);
    let writer = {
        let pane = pane.clone();
        std::thread::spawn(move || {
            let chunk = vec![b'x'; 4096];
            let mut slowest = Duration::ZERO;
            let until = Instant::now() + Duration::from_secs(3);
            let mut written = 0usize;
            while Instant::now() < until {
                let t = Instant::now();
                pane.write(&chunk);
                slowest = slowest.max(t.elapsed());
                written += chunk.len();
            }
            (slowest, written)
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !writer.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !writer.is_finished() {
        kill_group(pid);
        panic!("a write to the pane blocked for more than 7 s");
    }
    let (slowest, written) = writer.join().unwrap();
    println!("writes: {written} bytes offered, slowest write {slowest:?}");
    assert!(
        slowest < Duration::from_millis(500),
        "a write took {slowest:?}"
    );
    assert!(pane.bytes_fed() > 0, "the flood was not read");

    let pane = Arc::into_inner(pane).expect("only the test holds the pane");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let t = Instant::now();
        drop(pane);
        tx.send(t.elapsed()).ok();
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(took) => assert!(took < Duration::from_secs(3), "drop took {took:?}"),
        Err(_) => {
            kill_group(pid);
            panic!("dropping the pane blocked for more than 5 s");
        }
    }
}

/// Closing a pane must not wait for the PTY to close: here the shell and
/// its job ignore SIGHUP, so only kill_tree's SIGKILL, 150 ms later, frees
/// the PTY. The reader is woken at once by Drop instead of when the PTY
/// closes or its poll times out.
#[test]
fn drop_is_quick_when_the_shell_ignores_hangup() {
    let pane = spawn(
        "nohup",
        Some(&["eval", "trap '' HUP; echo HUP-IGNORED; sleep 30"]),
    );
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r.starts_with("HUP-IGNORED"))
    });
    assert!(
        rows.iter().any(|r| r.starts_with("HUP-IGNORED")),
        "{rows:#?}"
    );
    let pid = pane.pid();
    let probe = pane.reader_probe();
    let started = Instant::now();
    drop(pane);
    let took = started.elapsed();
    println!("drop with a shell ignoring SIGHUP: {took:?}");
    assert!(probe.finished(), "reader outlived the pane");
    assert!(took < Duration::from_millis(100), "drop took {took:?}");
    // kill_tree's SIGKILL still ends the shell.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && process_alive(pid) {
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!process_alive(pid), "shell {pid} survived the pane");
}

fn process_alive(pid: u32) -> bool {
    // A zombie (stat Z) has ended; only a live process counts.
    std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().starts_with('Z'))
        .unwrap_or(false)
}

/// Several clipboard writes (OSC 52) waiting for the app collapse to the
/// newest one, so a program writing the clipboard in a loop cannot fill the
/// event queue with payloads.
#[test]
fn clipboard_writes_collapse_to_the_newest() {
    let pane = spawn(
        "clip",
        Some(&[
            "printf",
            "\\033]52;c;YQ==\\007\\033]52;c;Yg==\\007\\033]52;c;Yw==\\007clip-done\\n",
        ]),
    );
    wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r.starts_with("clip-done"))
    });
    let mut events = Vec::new();
    pane.take_events(&mut events);
    let clips: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            kimbo::engine::EngineEvent::Clipboard { data, .. } => Some(data.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(clips, vec![b"c".to_vec()], "events: {events:?}");
}

/// A waker may replace itself (or lock the pane) without deadlocking the
/// reader.
#[test]
fn waker_may_set_a_new_waker() {
    let pane = Arc::new(spawn("rewake", None));
    let (tx, rx) = mpsc::channel::<u8>();
    let weak = Arc::downgrade(&pane);
    let first = Mutex::new(tx.clone());
    let second = Mutex::new(tx);
    let second = Arc::new(second);
    pane.set_waker(Box::new(move || {
        first.lock().unwrap().send(1).ok();
        if let Some(pane) = weak.upgrade() {
            let second = second.clone();
            pane.set_waker(Box::new(move || {
                second.lock().unwrap().send(2).ok();
            }));
        }
    }));
    pane.write(b"printf 'one\\n'\n");
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(1));
    std::thread::sleep(Duration::from_millis(100));
    while rx.try_recv().is_ok() {}
    pane.write(b"printf 'two\\n'\n");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)),
        Ok(2),
        "the new waker did not take over (reader stuck?)"
    );
}

/// Input a program is not reading waits in the pane. A write of any size
/// is taken when nothing is pending (a 1.5 MiB write arrives whole);
/// behind a pending write, at most `MAX_PENDING_INPUT` more builds up, and
/// a write that would go past is refused whole (none of it is sent,
/// nothing already pending is lost). Once the program reads, everything
/// accepted arrives in order. Each pane's pending input is its own.
#[test]
fn pending_input_is_capped_and_refused_writes_send_nothing() {
    let script = "stty -echo; printf 'ready\\n'; sleep 2; wc -c | tr -d ' '";
    let pane = spawn("pending", Some(&["sh", "-c", script]));
    let big = spawn("pending-big", Some(&["sh", "-c", script]));
    for p in [&pane, &big] {
        wait_screen(p, Duration::from_secs(10), |rows| rows[0] == "ready");
    }
    let line = format!("{}\n", "y".repeat(63));
    let half = line.repeat(MAX_PENDING_INPUT / 2 / line.len());
    let full = line.repeat(MAX_PENDING_INPUT / line.len());

    // Nothing pending: more than the cap at once is taken.
    let large = line.repeat(MAX_PENDING_INPUT * 3 / 2 / line.len());
    assert!(big.write(large.as_bytes()), "a large write, idle pane");
    assert!(big.pending_input() > MAX_PENDING_INPUT, "it waits");
    // Behind it, up to the cap more is taken, and no more.
    assert!(big.write(half.as_bytes()), "half the cap fits behind it");
    let pending = big.pending_input();
    assert!(!big.write(full.as_bytes()), "past the cap behind it");
    assert_eq!(big.pending_input(), pending, "a refused write adds nothing");
    assert_eq!(pane.pending_input(), 0, "the other pane holds nothing");

    // A small pending write: the cap holds behind it too.
    assert!(pane.write(half.as_bytes()), "half the cap, idle pane");
    assert!(pane.pending_input() > 0, "the program is not reading yet");
    assert!(pane.write(half.as_bytes()), "half the cap behind it");
    assert!(!pane.write(full.as_bytes()), "past the cap behind it");
    assert!(pane.write(b"\x04"), "a key still fits");
    let rows = wait_screen(&pane, Duration::from_secs(20), |rows| {
        rows.get(1).is_some_and(|r| !r.is_empty())
    });
    assert_eq!(rows[1], (half.len() * 2).to_string(), "{rows:?}");
    assert_eq!(pane.pending_input(), 0, "all of it was written");

    // The large write and what was taken behind it arrive; Control+D after
    // them ends wc.
    assert!(big.write(b"\x04"), "a key behind the large write fits");
    let rows = wait_screen(&big, Duration::from_secs(20), |rows| {
        rows.get(1).is_some_and(|r| !r.is_empty())
    });
    assert_eq!(rows[1], (large.len() + half.len()).to_string(), "{rows:?}");
}

// Replies the engine makes outside a feed reach a program that prints
// nothing more and only reads.

/// Echo off and no line buffering, so the program reads each reply as it
/// comes; `tr` shows ESC as `E` and ends a line at the reply's final byte
/// (`$0`), which flushes its output. After the setup it prints only what
/// it reads.
fn reply_reader(setup: &str, final_byte: &str) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("stty -echo -icanon; printf '{setup}'; exec tr '\\033'\"$0\" 'E\\n'"),
        final_byte.into(),
    ]
}

fn spawn_argv(tag: &str, argv: Vec<String>) -> Pane {
    let mut opts = options(tag, None);
    opts.command = Some(argv);
    Pane::spawn(engine(), opts).expect("spawn pane")
}

/// A program that set mode 2048 hears the new size when the pane resizes,
/// although it prints nothing after the resize. The other pane, which did
/// not resize, hears nothing.
#[test]
fn size_report_after_a_resize_reaches_a_reading_program() {
    let pane = spawn_argv("report2048", reply_reader("\\033[?2048h", "t"));
    let other = spawn_argv("report2048b", reply_reader("\\033[?2048h", "t"));
    // Setting the mode sends the current size at once.
    for p in [&pane, &other] {
        let rows = wait_screen(p, Duration::from_secs(5), |rows| {
            rows[0] == "E[48;24;80;384;640"
        });
        assert_eq!(rows[0], "E[48;24;80;384;640", "{rows:#?}");
    }

    pane.resize(100, 30, (8, 16));
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows[1] == "E[48;30;100;480;800"
    });
    assert_eq!(
        rows[1], "E[48;30;100;480;800",
        "the size report did not reach the program: {rows:#?}"
    );
    std::thread::sleep(Duration::from_millis(200));
    let rows = screen(&other);
    assert!(rows[1].is_empty(), "the other pane got a report: {rows:#?}");
}

/// A program that set mode 2031 hears the new colour scheme when the theme
/// changes from dark to light, although it prints nothing after that.
#[test]
fn colour_scheme_report_after_a_theme_change_reaches_a_reading_program() {
    let pane = spawn_argv("report2031", reply_reader("\\033[?2031hready\\n", "n"));
    wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r == "ready")
    });
    std::thread::sleep(Duration::from_millis(100));
    let light = kimbo::engine::EngineColors {
        dark: false,
        ..kimbo::engine::EngineColors::default()
    };
    pane.engine().set_theme_colors(&light);
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r == "E[?997;2")
    });
    assert!(
        rows.iter().any(|r| r == "E[?997;2"),
        "the light scheme report did not reach the program: {rows:#?}"
    );
}

/// A query sent inside a synchronized update is answered when the update
/// times out; the answer reaches a program that prints nothing more.
/// kimbo-vt answers in the feed.
#[test]
fn reply_made_when_a_synchronized_update_times_out_reaches_the_program() {
    let pane = spawn_argv("syncreply", reply_reader("\\033[?2026h\\033[c", "c"));
    let deadline = Instant::now() + Duration::from_secs(5);
    let rows = loop {
        // A frame: the view asks whether a hold is on, then reads rows.
        let _ = pane.engine().synchronized();
        let rows = screen(&pane);
        if rows.iter().any(|r| r.starts_with("E[?")) || Instant::now() >= deadline {
            break rows;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        rows.iter().any(|r| r.starts_with("E[?")),
        "the device attributes reply did not reach the program: {rows:#?}"
    );
}

/// A pixel-sized inline image holds kimbo-vt's output until the app
/// measures it. With no view to answer (a hidden pane), the reader releases
/// it by itself, so the cursor position query behind it is answered.
#[test]
fn query_behind_an_unanswered_image_is_answered() {
    let pane = spawn_argv(
        "imagehold",
        reply_reader(
            "\\033]1337;File=inline=1;width=10px;height=10px:AAAA\\007\\033[6n",
            "R",
        ),
    );
    let rows = wait_screen(&pane, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r.starts_with("E[1;1"))
    });
    assert!(
        rows.iter().any(|r| r.starts_with("E[1;1")),
        "the cursor position reply did not reach the program: {rows:#?}"
    );
}

/// Dropping a pane whose program floods output returns at once: Drop wakes
/// the reader through its pipe, so the caller (the UI thread, when a tab
/// closes) never waits out the reader's bounded join.
#[test]
fn drop_returns_at_once_while_the_program_floods() {
    let _flood = one_flood_at_a_time();
    for round in 0..3 {
        let pane = spawn(
            "dropflood",
            Some(&["sh", "-c", "yes 'kimbo flood line with some width to it'"]),
        );
        let probe = pane.reader_probe();
        let deadline = Instant::now() + Duration::from_secs(5);
        while pane.bytes_fed() < 4 << 20 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(pane.bytes_fed() >= 4 << 20, "the flood never reached 4 MiB");
        let started = Instant::now();
        drop(pane);
        let took = started.elapsed();
        println!("round {round}: drop took {took:?}");
        assert!(probe.finished(), "reader outlived the pane");
        assert!(took < Duration::from_millis(100), "drop took {took:?}");
    }
}

/// An error in the engine while it takes output: the pane says so and ends
/// as if its shell had exited, the program does not go on unseen, and
/// another pane is not touched.
#[test]
fn an_engine_that_fails_ends_its_pane_and_says_so() {
    let other = spawn("fail-other", None);
    let script = "trap '' HUP; printf before; sleep 0.2; printf fail-now; sleep 60";
    let pane = Pane::spawn(
        Box::new(FailingEngine(engine())),
        options("fail", Some(&["sh", "-c", script])),
    )
    .expect("spawn pane");
    let (woken, wakes) = mpsc::channel();
    pane.set_waker(Box::new(move || {
        woken.send(()).ok();
    }));
    let state = wait_state(&pane, Duration::from_secs(5), |s| s != PaneState::Running);
    assert!(matches!(state, PaneState::Exited(_)), "{state:?}");
    assert!(wakes.try_recv().is_ok(), "the view hears of it");

    let rows = screen(&pane);
    assert!(
        rows[0].starts_with("[Kimbo had an internal error"),
        "{rows:#?}"
    );
    // What the view writes under it.
    pane.engine().feed(kimbo::term_view::PROCESS_EXITED);
    assert!(screen(&pane)
        .iter()
        .any(|r| r.starts_with("[Process exited]")));

    let deadline = Instant::now() + Duration::from_secs(5);
    let alive = || {
        let pid = pane.pid().to_string();
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output();
        let stat = String::from_utf8(ps.expect("ps").stdout).expect("utf-8");
        !stat.trim().is_empty() && !stat.starts_with('Z')
    };
    while alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(), "the shell still runs");

    other.write(b"echo still-$((40 + 2))\n");
    let rows = wait_screen(&other, Duration::from_secs(5), |rows| {
        rows.iter().any(|r| r.trim() == "still-42")
    });
    assert!(rows.iter().any(|r| r.trim() == "still-42"), "{rows:#?}");
    assert_eq!(other.state(), PaneState::Running);
}
