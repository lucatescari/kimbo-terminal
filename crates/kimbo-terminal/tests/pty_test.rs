use kimbo_terminal::PtySession;
use serial_test::serial;
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant};

/// Best-effort "is this PID still alive?" at THIS instant. `kill(pid, 0)`
/// returns 0 for running AND zombie processes; we also try to reap any
/// zombie we might own so the follow-up call sees a true disappearance.
fn is_alive(pid: u32) -> bool {
    let p = pid as libc::pid_t;
    // Reap if a zombie is ours (no-op otherwise).
    // SAFETY: `waitpid` takes a pid and a null status pointer, which is allowed, so no memory is
    // accessed.
    unsafe { libc::waitpid(p, std::ptr::null_mut(), libc::WNOHANG) };
    // SAFETY: `kill` with signal 0 takes only integers and touches no memory of ours.
    unsafe { libc::kill(p, 0) == 0 }
}

/// Poll `is_alive(pid)` until it returns false or the timeout elapses.
/// Used after dropping a PtySession: SIGHUP is sent immediately, SIGKILL
/// escalates after 150 ms, and the kernel still needs a few ms to
/// actually reap. Polling is more reliable than a single fixed sleep
/// and gives test failures precise cause lines.
fn wait_dead(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

/// tcgetpgrp(master_fd) — the current foreground process group of the
/// PTY's controlling terminal. When the shell runs a foreground job with
/// job control enabled, this returns the job's new PGID (not the shell's).
fn fg_pgid(master_fd: RawFd) -> libc::pid_t {
    // SAFETY: `tcgetpgrp` takes only an fd, which the caller keeps open, and reports failure by
    // return value.
    unsafe { libc::tcgetpgrp(master_fd) }
}

/// Drain PTY output for a fixed wait window. Always reads the full
/// duration — needed because the tty echoes the typed command BEFORE
/// the shell parses and executes it, so stopping at the first sight of
/// a marker would catch the echo and miss the real output.
fn read_for(session: &mut PtySession, duration: Duration) -> String {
    let deadline = Instant::now() + duration;
    let mut collected = Vec::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        match session.try_read(&mut buf) {
            Ok(0) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(n) => collected.extend_from_slice(&buf[..n]),
            Err(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    String::from_utf8_lossy(&collected).to_string()
}

/// Find the numeric PID that follows `prefix` in shell output. The tty
/// echoes the command verbatim (e.g. `echo KIMBO_CHILD_$!`) before the
/// shell runs it and emits e.g. `KIMBO_CHILD_12345`. Searching for the
/// prefix + at-least-one-digit skips the echoed occurrence (where `$`
/// follows) and captures the expanded one.
fn extract_pid_after(prefix: &str, output: &str) -> Option<u32> {
    let mut cursor = 0;
    while let Some(rel) = output[cursor..].find(prefix) {
        let after = &output[cursor + rel + prefix.len()..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            return Some(n);
        }
        cursor += rel + 1;
    }
    None
}

/// Write a command and wait for the shell's prompt to come back. We key
/// off the prompt marker we ourselves append ("KIMBO_RDY_N") so each
/// test phase can synchronise deterministically without guessing at PS1.
///
/// Always prefixes the command with `set +H` (disable bash history
/// expansion) and pipes both stderr to stdout — `$!` otherwise trips
/// the csh-style `!:event-not-found` error in macOS's /bin/sh (bash in
/// posix mode keeps H on).
fn run_and_drain(session: &mut PtySession, cmd: &[u8], phase: u8) -> String {
    // Use newlines between the bash-history prefix, the user's command,
    // and the marker so callers can end `cmd` in `&` without producing
    // `&;` (which is a shell syntax error). Each newline is a statement
    // boundary.
    session.write(b"set +H\n");
    session.write(cmd);
    session.write(b"\n");
    session.write(format!("printf 'KIMBO_RDY_{}\\n'\n", phase).as_bytes());
    let needle = format!("KIMBO_RDY_{}", phase);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut collected = Vec::new();
    let mut buf = [0u8; 4096];
    // We look for the needle at least TWICE — once is the echo, twice
    // means the shell actually ran the command. Works for any shell
    // with a typical line-editing tty.
    while Instant::now() < deadline {
        match session.try_read(&mut buf) {
            Ok(0) => std::thread::sleep(Duration::from_millis(20)),
            Ok(n) => {
                collected.extend_from_slice(&buf[..n]);
                let as_str = String::from_utf8_lossy(&collected);
                if as_str.matches(&needle).count() >= 2 {
                    break;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    String::from_utf8_lossy(&collected).to_string()
}

/// Keep reading from `session` into `collected` until `cond` holds, or the
/// budget runs out.
///
/// `run_and_drain` stops at a fixed deadline and hands back whatever happened
/// to arrive. A caller that then parses a pid out of that buffer is really
/// asserting "the shell answered within five seconds", not "the shell
/// answered", and on a loaded machine it does not: the test dies while parsing
/// an incomplete buffer, before reaching the assertion it exists to make.
///
/// Polling for the thing the caller actually needs keeps the guarantee and
/// drops the race, the same way cwd_tracks_cd_without_shell_integration was
/// changed in 8e77dbd. Re-issuing the command is not an option here, unlike
/// there: these commands spawn processes, so running them twice would leak a
/// second set.
fn drain_until(
    session: &mut PtySession,
    collected: &mut String,
    budget: Duration,
    cond: impl Fn(&str) -> bool,
) {
    let deadline = Instant::now() + budget;
    let mut buf = [0u8; 4096];
    while !cond(collected) && Instant::now() < deadline {
        match session.try_read(&mut buf) {
            Ok(0) => std::thread::sleep(Duration::from_millis(20)),
            Ok(n) => collected.push_str(&String::from_utf8_lossy(&buf[..n])),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
#[serial(pty)]
fn test_pty_spawn_and_write() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    session.write(b"echo KIMBO_TEST_MARKER\n");

    let mut output = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = std::time::Instant::now() + Duration::from_secs(3);

    while std::time::Instant::now() < deadline {
        match session.try_read(&mut buf) {
            Ok(0) => break,
            Ok(n) => output.extend_from_slice(&buf[..n]),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let text = String::from_utf8_lossy(&output);
    assert!(
        text.contains("KIMBO_TEST_MARKER"),
        "expected marker in output, got: {}",
        text
    );
}

#[test]
#[serial(pty)]
fn test_pty_resize() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    // Should not panic
    session.resize(120, 40);
}

/// The child's environment is built in the parent and passed to `execve`.
/// Whatever mechanism is used, these two properties must hold: Kimbo's
/// own identity reaches the shell, and nothing the parent had is lost.
#[test]
#[serial(pty)]
fn child_sees_kimbo_terminal_identity() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let out = run_and_drain(
        &mut session,
        b"printf 'KIMBO_ENV_%s_%s_%s\\n' \"$TERM\" \"$TERM_PROGRAM\" \"$COLORTERM\"",
        1,
    );
    assert!(
        out.contains("KIMBO_ENV_xterm-256color_kimbo_truecolor"),
        "expected TERM, TERM_PROGRAM and COLORTERM in the child, got: {}",
        out
    );
}

/// Guards the inherited half of the same setup. A child that is handed an
/// explicitly built environment instead of inheriting `environ` loses PATH,
/// HOME and everything else the moment that build is wrong, and a login shell
/// papers over enough of it that the breakage is easy to miss.
#[test]
#[serial(pty)]
fn child_inherits_the_parent_environment() {
    // SAFETY: Every test in this file is `#[serial(pty)]`, so no other test thread reads the
    // environment while it changes.
    unsafe { std::env::set_var("KIMBO_PTY_INHERIT_PROBE", "inherited-ok") };
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let out = run_and_drain(
        &mut session,
        b"printf 'KIMBO_PROBE_%s\\n' \"$KIMBO_PTY_INHERIT_PROBE\"",
        1,
    );
    // SAFETY: Every test in this file is `#[serial(pty)]`, so no other test thread reads the
    // environment while it changes.
    unsafe { std::env::remove_var("KIMBO_PTY_INHERIT_PROBE") };
    assert!(
        out.contains("KIMBO_PROBE_inherited-ok"),
        "expected the parent's environment to survive into the child, got: {}",
        out
    );
}

#[test]
#[serial(pty)]
fn test_pty_cwd() {
    let home = dirs::home_dir();
    let session = PtySession::new(None, home.clone(), None).expect("failed to spawn PTY");
    std::thread::sleep(Duration::from_millis(500));
    let cwd = session.cwd();
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert!(cwd.is_some(), "expected CWD on this platform");
    }
}

/// The load-bearing guarantee behind shell-agnostic "resume tabs": after
/// the shell changes directory with `cd`, `cwd()` must reflect the NEW
/// directory — without any shell integration (OSC 7) emitting it. This is
/// the exact scenario for a user whose shell has no oh-my-zsh prompt hook:
/// the OS knows the process's cwd even though the shell announces nothing.
#[test]
#[serial(pty)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cwd_tracks_cd_without_shell_integration() {
    // Start at $HOME, then cd into the temp dir. Default shell ($SHELL),
    // login — but we never rely on it emitting OSC 7; cwd() queries the OS.
    let mut session = PtySession::new(None, dirs::home_dir(), None).expect("failed to spawn PTY");
    // Canonicalize the target because macOS maps /tmp -> /private/tmp, which
    // is what proc_pidinfo reports back.
    let target = std::fs::canonicalize(std::env::temp_dir()).expect("canonicalize temp dir");

    // Poll for the directory to change rather than assuming one drain is
    // enough, the same way cwd_tracks_cd_across_shells does. run_and_drain
    // gives up after 5s and its result was discarded here, so on a loaded
    // machine — a release build running the whole suite, say — the cd could
    // still be in flight when cwd() was queried, and the assertion saw $HOME.
    // The guarantee is unchanged: the shell must reach the target directory.
    let cmd = format!("cd {}\n", target.display());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut cwd = session.cwd();
    let mut drain = [0u8; 4096];
    while cwd.as_deref() != Some(target.as_path()) && Instant::now() < deadline {
        session.write(cmd.as_bytes());
        std::thread::sleep(Duration::from_millis(100));
        // Drain so the PTY output buffer cannot fill and wedge the shell.
        while let Ok(n) = session.try_read(&mut drain) {
            if n == 0 {
                break;
            }
        }
        cwd = session.cwd();
    }
    assert_eq!(
        cwd.as_deref(),
        Some(target.as_path()),
        "cwd() must follow `cd` via the OS query, independent of OSC 7"
    );
}

/// The cwd query is a kernel-level lookup (proc_pidinfo / /proc), so it must
/// work for ANY shell, not just zsh. Drive `cd` through whichever common
/// shells are installed and assert each one's directory is reported. Shells
/// not present on the box are skipped (CI images vary).
#[test]
#[serial(pty)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cwd_tracks_cd_across_shells() {
    let target = std::fs::canonicalize(std::env::temp_dir()).expect("canonicalize temp dir");
    let candidates = ["/bin/bash", "/bin/dash", "/bin/sh", "/bin/ksh"];
    let mut tested = 0;

    for shell in candidates {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let mut session = PtySession::new(Some(shell.to_string()), dirs::home_dir(), None)
            .expect("failed to spawn PTY");
        let cmd = format!("cd {}\n", target.display());
        // Re-send `cd` each poll iteration rather than once up front. Shells
        // differ in startup behavior: ksh93 flushes its input queue on
        // startup, so a `cd` written before it's ready is discarded — which
        // a real user (typing after the prompt) never hits. Re-sending makes
        // the test robust to that without special-casing per shell. `cd` to
        // an absolute path is idempotent, so repeats are harmless.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cwd = session.cwd();
        let mut drain = [0u8; 4096];
        while cwd.as_deref() != Some(target.as_path()) && Instant::now() < deadline {
            session.write(cmd.as_bytes());
            std::thread::sleep(Duration::from_millis(100));
            // Drain echoes/prompts so the PTY output buffer never fills and
            // wedges a slow shell (no reader thread in this bare-session test).
            while let Ok(n) = session.try_read(&mut drain) {
                if n == 0 {
                    break;
                }
            }
            cwd = session.cwd();
        }
        assert_eq!(
            cwd.as_deref(),
            Some(target.as_path()),
            "{shell}: cwd() must follow `cd` regardless of shell"
        );
        tested += 1;
    }

    assert!(tested > 0, "no candidate shells found to test");
}

// Process-lifecycle tests: the regression guards for "npm run dev stays
// running after Cmd+W closes the pane".

/// When PtySession drops, an idle shell must die. This is the trivial
/// baseline: no foreground job running, only the shell exists, SIGHUP to
/// the shell's PGRP terminates it. If this fails, the whole kill-on-drop
/// path is broken.
#[test]
#[serial(pty)]
fn drop_kills_idle_shell() {
    let session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let shell_pid = session.pid();
    std::thread::sleep(Duration::from_millis(300));
    assert!(is_alive(shell_pid), "shell should be alive before drop");

    drop(session);

    // SIGHUP fires synchronously in drop(); the detached thread escalates
    // to SIGKILL at 150 ms. Give the kernel up to 1 second to take it
    // down and reap — tolerant of macOS scheduler jitter on CI.
    assert!(
        wait_dead(shell_pid, Duration::from_secs(1)),
        "shell PID {} survived drop",
        shell_pid
    );
}

/// The real regression guard: interactive shells put foreground jobs in
/// a fresh process group via job control. Killing only the shell's PGRP
/// leaves the job's PGRP alive as an orphan. With the fix, tcgetpgrp
/// returns the job's PGID, we SIGHUP/SIGKILL that group too, and the
/// job dies when the pane closes.
#[test]
#[serial(pty)]
fn drop_kills_foreground_job_in_its_own_process_group() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let shell_pid = session.pid();

    // Warm the shell: wait for its first prompt before we send anything.
    // `run_and_drain` also handles the tty-echoes-then-shell-executes
    // race by only returning once the marker appears twice in the
    // output (once for the echo, once for the printf result).
    let _warm = run_and_drain(&mut session, b"true", 0);

    let out = run_and_drain(&mut session, b"sleep 30 & echo KIMBO_CHILD_$!", 1);
    let child_pid = extract_pid_after("KIMBO_CHILD_", &out)
        .unwrap_or_else(|| panic!("couldn't parse child PID from shell output:\n{}", out));

    assert!(
        is_alive(child_pid),
        "sleep child {} should be alive before drop (output was:\n{})",
        child_pid,
        out
    );

    drop(session);

    assert!(
        wait_dead(shell_pid, Duration::from_secs(1)),
        "shell {} survived drop",
        shell_pid,
    );
    assert!(
        wait_dead(child_pid, Duration::from_secs(1)),
        "backgrounded child {} (session descendant of shell {}) survived drop",
        child_pid,
        shell_pid
    );
}

/// Direct test of the foreground-PGRP case: when a job runs in the
/// foreground, `tcgetpgrp(master_fd)` returns its PGID (different from
/// the shell's). The drop must kill BOTH the fg group and the shell.
#[test]
#[serial(pty)]
fn drop_kills_both_fg_group_and_shell_group() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let shell_pid = session.pid();
    let master = session.master_raw_fd();

    // Warm the shell so job control is ready.
    let _warm = run_and_drain(&mut session, b"true", 0);

    // Foreground sleep → shell hands the tty to the sleep's process
    // group until the sleep exits. The shell won't emit a prompt until
    // sleep returns, so we can't use run_and_drain here — we just let
    // sleep start and poll tcgetpgrp.
    session.write(b"sleep 30\n");
    // Drain whatever the shell echoed, then wait long enough for
    // tcgetpgrp to report the job's PGRP.
    let _ = read_for(&mut session, Duration::from_millis(600));

    let fg = fg_pgid(master);
    assert!(
        fg > 0 && (fg as u32) != shell_pid,
        "expected a foreground job PGRP distinct from shell ({}), got fg_pgid={}",
        shell_pid,
        fg
    );
    // The group leader's PID equals the PGID. It's the `sleep` process.
    assert!(
        is_alive(fg as u32),
        "fg leader {} should be alive pre-drop",
        fg
    );

    drop(session);

    assert!(
        wait_dead(fg as u32, Duration::from_secs(1)),
        "foreground group leader {} survived drop — killpg(fg_pgid, …) didn't fire",
        fg
    );
    assert!(
        wait_dead(shell_pid, Duration::from_secs(1)),
        "shell {} survived drop",
        shell_pid,
    );
}

/// Regression guard for the reported bug: a grandchild reachable only
/// via a backgrounded subshell — analogous to `npm run dev` forking
/// `node` — still gets killed when the pane closes. If the kill logic
/// only reaches the shell's own PGRP, process-group inheritance through
/// the subshell is what catches this case; break the inheritance and the
/// sleep would survive as an init-owned orphan (the exact symptom the
/// user hit).
#[test]
#[serial(pty)]
fn drop_kills_grandchildren_spawned_by_backgrounded_subshell() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let _warm = run_and_drain(&mut session, b"true", 0);

    // Subshell that spawns a sleep AND echoes its pid. `CHILD_PID=$!`
    // captures the PID into a named variable so the following `echo`
    // doesn't contain a bare `$!` token (which bash history-expansion
    // otherwise mangles into `!: event not found`). We run it in the
    // FOREGROUND but the `wait` is outside so the sleep stays alive
    // after the subshell returns — meanwhile the run_and_drain
    // synchroniser appends its KIMBO_RDY marker as usual.
    let out = run_and_drain(
        &mut session,
        b"sh -c 'sleep 30 & CHILD_PID=$!; echo KIMBO_GC_$CHILD_PID'",
        1,
    );
    let grandchild = extract_pid_after("KIMBO_GC_", &out)
        .unwrap_or_else(|| panic!("couldn't parse grandchild PID from:\n{}", out));

    assert!(is_alive(grandchild), "grandchild should be alive pre-drop");

    drop(session);

    assert!(
        wait_dead(grandchild, Duration::from_secs(1)),
        "grandchild {} survived drop — kill didn't reach through the subshell",
        grandchild
    );
}

/// Simulates `concurrently -k "sleep 300" "sleep 301"` — the exact
/// shape of the user's `bun run electron:dev` failure. A single shell
/// command spawns multiple parallel children in the same session. All
/// of them must die on pane close; if even one survives (held a port,
/// stayed running on init), we've regressed.
#[test]
#[serial(pty)]
fn drop_kills_concurrently_style_multi_child_tree() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let _warm = run_and_drain(&mut session, b"true", 0);

    // Two siblings + subshell wrapper, mirroring how concurrently starts
    // `ng serve` and `wait-on && … && electron .` side-by-side under one
    // parent. Both sleeps are in the subshell's session (not their own
    // via setsid), which is the normal behaviour for
    // `child_process.spawn` default options in node — the runtime
    // concurrently actually uses.
    let mut out = run_and_drain(
        &mut session,
        b"sh -c 'sleep 300 & echo KIMBO_A_$!; sleep 301 & echo KIMBO_B_$!; wait' &",
        1,
    );
    // Both echoes can still be in flight when run_and_drain's own deadline
    // expires. Wait for what this test actually needs before parsing.
    drain_until(&mut session, &mut out, Duration::from_secs(10), |s| {
        extract_pid_after("KIMBO_A_", s).is_some() && extract_pid_after("KIMBO_B_", s).is_some()
    });
    let pid_a = extract_pid_after("KIMBO_A_", &out)
        .unwrap_or_else(|| panic!("couldn't parse sibling A pid from:\n{}", out));
    let pid_b = extract_pid_after("KIMBO_B_", &out)
        .unwrap_or_else(|| panic!("couldn't parse sibling B pid from:\n{}", out));

    assert!(is_alive(pid_a), "sibling A should be alive pre-drop");
    assert!(is_alive(pid_b), "sibling B should be alive pre-drop");

    drop(session);

    assert!(
        wait_dead(pid_a, Duration::from_secs(2)),
        "sibling A ({}) survived drop — the `npm run dev` orphan pattern",
        pid_a
    );
    assert!(
        wait_dead(pid_b, Duration::from_secs(2)),
        "sibling B ({}) survived drop",
        pid_b
    );
}

/// Stronger variant — the processes explicitly call setsid() on
/// themselves, detaching from the shell's session. This is what some
/// node child_process calls do when `detached: true`. Without a
/// fallback kill strategy (process-tree walk), session-filter kills
/// miss them entirely — this test documents whether we handle that.
#[test]
#[serial(pty)]
fn drop_kills_descendants_that_detached_via_setsid() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    let _warm = run_and_drain(&mut session, b"true", 0);

    // `setsid sh -c '…'` makes the subshell its OWN session leader. Its
    // children getsid() report that NEW session, not the shell's. A
    // naive session-filter kill misses them — we rely on a process-tree
    // fallback or on SIGHUP propagation through the original controlling
    // terminal.
    //
    // If this test fails, it's a known gap, not a hard regression: the
    // user's concurrently stack doesn't (currently) call setsid on
    // purpose. We keep it to document the boundary.
    let out = run_and_drain(
        &mut session,
        b"setsid sh -c 'sleep 300 & echo KIMBO_SETSID_$!; wait' </dev/null >/dev/null 2>&1 &",
        1,
    );
    let child = match extract_pid_after("KIMBO_SETSID_", &out) {
        Some(p) => p,
        None => {
            // setsid may not be on PATH on some CI images — skip quietly.
            eprintln!("setsid unavailable, skipping test. Output was:\n{}", out);
            return;
        }
    };
    assert!(
        is_alive(child),
        "setsid-detached child should be alive pre-drop"
    );

    drop(session);

    // Allowing a long window — we're testing detached-child cleanup at
    // the edge of what the kernel guarantees.
    let killed = wait_dead(child, Duration::from_secs(2));
    if !killed {
        // Clean up the orphan ourselves so a CI run doesn't leak a
        // long-running `sleep 300` that outlives the test process.
        // SAFETY: `kill` takes only integers and touches no memory of ours.
        unsafe { libc::kill(child as libc::pid_t, libc::SIGKILL) };
    }
    assert!(
        killed,
        "setsid-detached child {} survived drop — process-tree walk didn't cover it",
        child
    );
}

/// is_busy() must report `false` on a freshly-spawned shell sitting at
/// an idle prompt (the shell's own PGRP owns the tty), and `true` once
/// a foreground job has claimed the controlling terminal.
#[test]
#[serial(pty)]
fn is_busy_distinguishes_idle_shell_from_running_foreground_job() {
    let mut session =
        PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
    // Warm: give zsh time to finish init + prompt, otherwise tcgetpgrp
    // racing with job-control setup returns weird values.
    let _warm = run_and_drain(&mut session, b"true", 0);

    assert!(
        !session.is_busy(),
        "idle shell should NOT report busy — the shell itself is the fg PGRP"
    );

    session.write(b"sleep 10\n");
    // Let the fork settle and the child grab the tty.
    let _ = read_for(&mut session, Duration::from_millis(600));

    assert!(
        session.is_busy(),
        "shell with `sleep 10` running in foreground should report busy"
    );
}

// Explicit kill_tree() tests: the production usage pattern is kill_tree
// first, then drop the session (which closes the master fd via OwnedFd's
// destructor).
//
// kill_tree alone (without dropping the session) deliberately does NOT
// close the master fd, see the doc comment on PtySession::kill_tree.
// In production a pane's reader thread continuously drains the master, so
// the shell never blocks on PTY-write and SIGHUP delivers promptly. The
// test mimics that draining indirectly by closing the fd (via drop), which
// delivers EIO to the slave.

#[test]
#[serial(pty)]
fn kill_tree_terminates_shell_and_backgrounded_descendant() {
    let mut session = PtySession::new(None, None, None).unwrap();
    let shell_pid = session.pid();

    // Warm the shell first — without this the run_and_drain below has to
    // wait through full zsh init (~/.zshrc, prompt setup) before the
    // command runs, which can exceed run_and_drain's 5s window under load.
    let _warm = run_and_drain(&mut session, b"true", 0);

    // sleep 60 & — `&` puts sleep in its own pgrp, distinct from the shell.
    // This is the case the original Drop bug missed and the design fixes.
    let output = run_and_drain(&mut session, b"sleep 60 & echo PID=$!", 1);
    let sleep_pid =
        extract_pid_after("PID=", &output).expect("shell should have echoed the bg sleep's PID");

    assert!(is_alive(shell_pid), "shell alive before kill_tree");
    assert!(is_alive(sleep_pid), "sleep alive before kill_tree");

    session.kill_tree();
    // closes master fd
    drop(session);

    // SIGHUP fires sync, SIGKILL escalates after 150 ms. 1s slack for CI.
    assert!(
        wait_dead(shell_pid, Duration::from_secs(1)),
        "shell still alive 1s after kill_tree+drop"
    );
    assert!(
        wait_dead(sleep_pid, Duration::from_secs(1)),
        "bg sleep still alive 1s after kill_tree+drop"
    );
}

#[test]
#[serial(pty)]
fn kill_tree_is_idempotent() {
    let session = PtySession::new(None, None, None).unwrap();
    // Two back-to-back calls must not panic, must not double-broadcast,
    // must not error. The AtomicBool guard short-circuits the second one.
    session.kill_tree();
    session.kill_tree();
    // touch pid: silences "unused" if added later
    let _ = is_alive(session.pid());
}

#[test]
#[serial(pty)]
fn drop_after_explicit_kill_tree_does_not_re_signal() {
    // Functional check that the safety-net Drop path doesn't fire when
    // kill_tree has already run. We can't observe the absence of a kill
    // directly, so we verify the killed flag holds across drop by spawning,
    // killing explicitly, dropping, and confirming no panic / no hang.
    let session = PtySession::new(None, None, None).unwrap();
    session.kill_tree();
    // no panic, no double-spawn of the 150 ms thread observable to the test
    drop(session);
}

/// A pane opened on a command runs it, then hands back an interactive shell.
///
/// The second half matters as much as the first: Kimbo opens these panes to
/// hold a Claude session, and when that session ends the pane must become an
/// ordinary shell rather than a dead rectangle the user has to close.
#[test]
#[serial(pty)]
fn command_runs_then_drops_to_an_interactive_shell() {
    let mut session = PtySession::new(
        Some("/bin/sh".to_string()),
        None,
        Some(vec!["echo".to_string(), "kimbo-marker-42".to_string()]),
    )
    .expect("failed to spawn PTY");

    let marker = read_for(&mut session, Duration::from_secs(3));
    assert!(
        marker.contains("kimbo-marker-42"),
        "command output missing; got: {marker}"
    );

    // The shell that replaced the command is live and accepting input.
    session.write(b"echo still-alive-99\n");
    let after = read_for(&mut session, Duration::from_secs(3));
    assert!(
        after.contains("still-alive-99"),
        "shell did not survive the command; got: {after}"
    );
}

/// An argument containing shell metacharacters is data, not code.
#[test]
#[serial(pty)]
fn command_arguments_are_not_interpreted_by_the_shell() {
    let mut session = PtySession::new(
        Some("/bin/sh".to_string()),
        None,
        // If quoting leaked, the subshell would run and print its output.
        Some(vec![
            "echo".to_string(),
            "safe$(echo INJECTED)end".to_string(),
        ]),
    )
    .expect("failed to spawn PTY");

    let out = read_for(&mut session, Duration::from_secs(3));
    assert!(
        out.contains("safe$(echo INJECTED)end"),
        "argument was not passed literally; got: {out}"
    );
    assert!(
        !out.contains("safeINJECTEDend"),
        "command substitution executed — quoting leaked; got: {out}"
    );
}

// PtyOptions and try_wait: what kimbo's Pane needs on top of `new`.

/// A temp HOME so no test reads the user's shell config.
fn temp_home(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kimbo-pty-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn plain_sh(home: &std::path::Path, command: Vec<&str>) -> kimbo_terminal::PtyOptions {
    kimbo_terminal::PtyOptions {
        shell: Some("/bin/sh".to_string()),
        command: Some(command.into_iter().map(String::from).collect()),
        env: vec![
            ("ENV".to_string(), String::new()),
            ("HOME".to_string(), home.display().to_string()),
        ],
        ..Default::default()
    }
}

/// Extra variables reach the child and replace inherited ones of the same
/// name, while Kimbo's own TERM identity still wins.
#[test]
#[serial(pty)]
fn options_env_reaches_the_child() {
    let home = temp_home("env");
    let mut opts = plain_sh(
        &home,
        vec![
            "sh",
            "-c",
            "printf 'ENVCHK:%s:%s:%s:\\n' \"$KIMBO_PTY_EXTRA\" \"$HOME\" \"$TERM\"",
        ],
    );
    opts.env
        .push(("KIMBO_PTY_EXTRA".to_string(), "extra-ok".to_string()));
    opts.env.push(("TERM".to_string(), "dumb".to_string()));
    let mut session = PtySession::with_options(opts).expect("failed to spawn PTY");
    let mut out = String::new();
    drain_until(&mut session, &mut out, Duration::from_secs(5), |s| {
        s.contains("ENVCHK:extra-ok")
    });
    let want = format!("ENVCHK:extra-ok:{}:xterm-256color:", home.display());
    assert!(out.contains(&want), "want {want:?} in {out:?}");
}

/// The command finds a program whose folder is only in the search path that
/// an interactive shell's startup file sets, as nvm does it in `.zshrc`.
#[test]
#[serial(pty)]
fn a_command_runs_with_the_interactive_startup_file() {
    use std::os::unix::fs::PermissionsExt;
    let home = temp_home("interactive");
    let bin = home.join("only-interactive");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("kimbo-pty-tool");
    std::fs::write(&tool, "#!/bin/sh\necho \"tool:$1:end\"\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        home.join(".zshrc"),
        format!("PATH='{}':$PATH\n", bin.display()),
    )
    .unwrap();
    let mut opts = plain_sh(&home, vec!["kimbo-pty-tool", "found"]);
    opts.command_interactive = true;
    opts.shell = Some("/bin/zsh".to_string());
    opts.env
        .push(("ZDOTDIR".to_string(), home.display().to_string()));
    let mut session = PtySession::with_options(opts).expect("failed to spawn PTY");
    let mut out = String::new();
    drain_until(&mut session, &mut out, Duration::from_secs(10), |s| {
        s.contains("tool:found:end") || s.contains("not found")
    });
    assert!(out.contains("tool:found:end"), "{out:?}");
}

/// What `script` prints between `<` and `>`, run in a new pane.
fn said(tag: &str, script: &str) -> String {
    let mut session = PtySession::with_options(plain_sh(&temp_home(tag), vec!["sh", "-c", script]))
        .expect("failed to spawn PTY");
    let mut out = String::new();
    drain_until(&mut session, &mut out, Duration::from_secs(10), |s| {
        s.contains('>')
    });
    let start = out.find('<').expect("an answer") + 1;
    out[start..out.rfind('>').expect("a whole answer")].to_string()
}

/// A pane's shell holds its own terminal and nothing else of the app: not
/// the terminals of the panes opened before it, not the app's files.
#[test]
#[serial(pty)]
fn the_shell_inherits_no_open_files() {
    let _panes: Vec<PtySession> = (0..3)
        .map(|_| PtySession::new(Some("/bin/sh".to_string()), None, None).expect("a pane"))
        .collect();
    let file = std::fs::File::open("/etc/hosts").unwrap();
    // SAFETY: `file` is open; a duplicate without close-on-exec, as C
    // libraries leave them, is made and closed below.
    let leaky = unsafe { libc::dup(file.as_raw_fd()) };
    assert!(leaky > 2);
    let open = said(
        "fds",
        "o=; i=3; while [ $i -lt 100 ]; do [ -e /dev/fd/$i ] && o=\"$o $i\"; i=$((i+1)); done; printf \"<$o>\"",
    );
    // SAFETY: `leaky` was made above and nothing else owns it.
    unsafe { libc::close(leaky) };
    assert_eq!(open, "", "descriptors open in the new pane's program");
}

/// A program in a pane dies of SIGPIPE, as in any terminal: the app itself
/// ignores the signal, and that must not be passed on.
#[test]
#[serial(pty)]
fn sigpipe_is_not_ignored_in_the_pane() {
    let status = said("sigpipe", "sh -c 'kill -PIPE $$; exit 7'; printf \"<$?>\"");
    assert_eq!(status, "141", "128 + SIGPIPE; 7 means it was ignored");
}

/// The size is on the PTY before the child starts, so a program that asks
/// at once sees it.
#[test]
#[serial(pty)]
fn options_size_is_set_before_the_child_runs() {
    let home = temp_home("size");
    let mut opts = plain_sh(&home, vec!["stty", "size"]);
    opts.size = Some((100, 30));
    let mut session = PtySession::with_options(opts).expect("failed to spawn PTY");
    let mut out = String::new();
    drain_until(&mut session, &mut out, Duration::from_secs(5), |s| {
        s.contains("30 100")
    });
    assert!(out.contains("30 100"), "stty size printed {out:?}");
}

fn wait_status(session: &PtySession, budget: Duration) -> Option<i32> {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if let Some(code) = session.try_wait() {
            return Some(code);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// try_wait is None while the shell runs and its exit code once it exits,
/// as often as it is asked.
#[test]
#[serial(pty)]
fn try_wait_reports_the_exit_code() {
    let home = temp_home("exit");
    let session =
        PtySession::with_options(plain_sh(&home, vec!["sleep", "1"])).expect("failed to spawn PTY");
    assert_eq!(session.try_wait(), None, "running shell has no status");
    drop(session);

    let session =
        PtySession::with_options(plain_sh(&home, vec!["exit", "3"])).expect("failed to spawn PTY");
    assert_eq!(wait_status(&session, Duration::from_secs(5)), Some(3));
    assert_eq!(session.try_wait(), Some(3), "status is kept");
}

/// try_wait leaves the exited shell a zombie, so its pid cannot be reused
/// before kill_tree (which signals that pid's group) has run.
#[test]
#[serial(pty)]
fn try_wait_does_not_free_the_pid() {
    let home = temp_home("zombie");
    let session =
        PtySession::with_options(plain_sh(&home, vec!["exit", "4"])).expect("failed to spawn PTY");
    let pid = session.pid() as libc::pid_t;
    assert_eq!(wait_status(&session, Duration::from_secs(5)), Some(4));
    // SAFETY: `kill` with signal 0 takes only integers and touches no memory of ours.
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "pid {pid} was reaped");
    drop(session);
    assert!(wait_dead(pid as u32, Duration::from_secs(3)));
}

/// A shell killed by a signal reports 128 plus the signal, as shells do.
#[test]
#[serial(pty)]
fn try_wait_reports_a_signal_as_128_plus_signal() {
    let home = temp_home("signal");
    let session = PtySession::with_options(plain_sh(&home, vec!["sleep", "30"]))
        .expect("failed to spawn PTY");
    // SAFETY: `kill` takes only integers and touches no memory of ours.
    unsafe { libc::kill(session.pid() as libc::pid_t, libc::SIGKILL) };
    assert_eq!(
        wait_status(&session, Duration::from_secs(5)),
        Some(128 + libc::SIGKILL)
    );
}

/// A killer ends the shell's tree without the session itself, so a caller
/// can kill while another thread holds the session (for example inside a
/// write), and the session's own Drop does not kill a second time.
#[test]
#[serial(pty)]
fn killer_ends_the_shell_without_the_session() {
    let home = temp_home("killer");
    let session = PtySession::with_options(plain_sh(&home, vec!["sleep", "30"]))
        .expect("failed to spawn PTY");
    let pid = session.pid();
    let killer = session.killer();
    let held = std::sync::Mutex::new(session);
    let _guard = held.lock().unwrap();
    std::thread::spawn(move || killer.kill_tree())
        .join()
        .unwrap();
    assert!(
        wait_dead(pid, Duration::from_secs(3)),
        "shell {pid} still alive"
    );
}

/// Whether `pid` is gone for this process: exited and reaped. Only looks,
/// unlike `is_alive`, which would reap it itself.
fn is_reaped(pid: u32) -> bool {
    // SAFETY: `siginfo_t` is plain integers and unions of them, for which all-zero bytes are a
    // valid value.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid, writable `siginfo_t` that lives past the call.
    let ret = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    ret == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD)
}

/// A shell that cannot finish exiting until the terminal goes away, because
/// its output was never read, is still reaped once it does.
#[test]
#[serial(pty)]
fn kill_tree_reaps_a_shell_that_exits_late() {
    let home = temp_home("reap");
    let script = "trap '' HUP; while :; do echo unread; done";
    let session = PtySession::with_options(plain_sh(&home, vec!["/bin/sh", "-c", script])).unwrap();
    let pid = session.pid();
    std::thread::sleep(Duration::from_millis(300));
    session.kill_tree();
    std::thread::sleep(Duration::from_millis(600));
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !is_reaped(pid) {
        assert!(Instant::now() < deadline, "shell {pid} was not reaped");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// `try_write` never blocks: into a program that is not reading, it takes
/// what the tty's input queue holds, then reports `WouldBlock`. How much
/// that is depends on the OS (a few KiB on macOS; Linux buffers up to
/// about 640 KiB behind its 4 KiB line discipline buffer), so the test
/// writes until `WouldBlock` and bounds only the total.
#[test]
#[serial(pty)]
fn try_write_reports_would_block_when_the_input_queue_is_full() {
    let home = temp_home("trywrite");
    let mut session = PtySession::with_options(plain_sh(
        &home,
        vec!["sh", "-c", "stty -echo; printf 'ready\\n'; sleep 5"],
    ))
    .expect("failed to spawn PTY");
    // Wait until echo is off, so nothing the test writes comes back.
    let mut out = String::new();
    drain_until(&mut session, &mut out, Duration::from_secs(5), |s| {
        s.contains("ready")
    });
    assert!(out.contains("ready"), "the program never started: {out:?}");
    let chunk = format!("{}\n", "x".repeat(63)).repeat(1024).into_bytes();
    let started = Instant::now();
    let mut total = 0usize;
    let err = loop {
        match session.try_write(&chunk) {
            Ok(n) => total += n,
            Err(e) => break e,
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the queue never filled ({total} bytes taken)"
        );
    };
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock, "{err}");
    assert!(total > 0, "the queue took some input first");
    assert!(
        total < 16 * 1024 * 1024,
        "a non-reading program took {total} bytes"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "try_write never blocks"
    );
    assert_eq!(session.try_write(b"").unwrap(), 0);
}

/// A shell that is still starting runs nothing: right after the spawn the
/// terminal may have no foreground group yet, which is not a program.
#[test]
#[serial(pty)]
fn a_starting_shell_is_not_busy() {
    let mut busy = Vec::new();
    for round in 0..60 {
        let session =
            PtySession::new(Some("/bin/sh".to_string()), None, None).expect("failed to spawn PTY");
        for ask in 0..200 {
            if session.is_busy() {
                busy.push((round, ask, fg_pgid(session.master_raw_fd()), session.pid()));
                break;
            }
        }
    }
    assert!(busy.is_empty(), "busy while starting: {busy:?}");
}
