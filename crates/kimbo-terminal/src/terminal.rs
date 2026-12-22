use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Why a PTY session could not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SpawnError {
    #[error("cannot resolve shell {0:?}: PATH is unset")]
    PathUnset(String),
    #[error("cannot find shell {0:?} on PATH")]
    ShellNotFound(String),
    /// Names what held the NUL: the command, the shell path, its argv0 or
    /// the working directory.
    #[error("{0} contains an interior NUL byte")]
    InteriorNul(&'static str),
    #[error("forkpty failed: {0}")]
    Fork(io::Error),
    #[error("fcntl {0} failed: {1}")]
    Fcntl(&'static str, io::Error),
}

#[cfg(target_os = "macos")]
fn get_cwd_of_pid(pid: u32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    // PROC_PIDVNODEPATHINFO = 9, struct size = 2352
    const PROC_PIDVNODEPATHINFO: i32 = 9;
    const PATH_MAX: usize = 1024;
    const STRUCT_SIZE: usize = 2352;

    let mut buf = vec![0u8; STRUCT_SIZE];
    // SAFETY: `buf` is a live, writable allocation of exactly STRUCT_SIZE bytes, the size passed,
    // so `proc_pidinfo` writes only inside it.
    let ret = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            PROC_PIDVNODEPATHINFO,
            0,
            buf.as_mut_ptr() as *mut libc::c_void,
            STRUCT_SIZE as i32,
        )
    };
    if ret <= 0 {
        return None;
    }
    // The cwd vnode path starts at offset 152 in the struct.
    let cwd_offset = 152;
    let cwd_bytes = &buf[cwd_offset..cwd_offset + PATH_MAX];
    let end = cwd_bytes.iter().position(|&b| b == 0).unwrap_or(PATH_MAX);
    let path = OsString::from_vec(cwd_bytes[..end].to_vec());
    let path = PathBuf::from(path);
    if path.is_dir() {
        Some(path)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn get_cwd_of_pid(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{}/cwd", pid)).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn get_cwd_of_pid(_pid: u32) -> Option<PathBuf> {
    None
}

/// A raw PTY session that spawns a shell and provides read/write access
/// to the master file descriptor. Terminal emulation is handled elsewhere
/// (kimbo-vt).
pub struct PtySession {
    master_fd: OwnedFd,
    child_pid: u32,
    /// Idempotent guard for `kill_tree`. Set on the first call; subsequent
    /// calls — including the safety-net call in `Drop` — return immediately.
    /// Without this, `Drop` would re-broadcast SIGHUP/SIGKILL to PIDs the
    /// kernel may have already recycled.
    killed: Arc<AtomicBool>,
    /// The exit code `try_wait` saw, once the shell has exited. Kept because
    /// the status is only peeked at (`WNOWAIT`), never consumed here.
    exit_code: std::sync::OnceLock<i32>,
}

impl std::fmt::Debug for PtySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtySession")
            .field("child_pid", &self.child_pid)
            .field("killed", &self.killed.load(Ordering::SeqCst))
            .field("exit_code", &self.exit_code.get())
            .finish_non_exhaustive()
    }
}

/// How to start a [`PtySession`]: [`PtySession::new`]'s arguments plus the
/// environment and the initial size.
#[derive(Clone, Debug, Default)]
pub struct PtyOptions {
    /// The shell; `$SHELL` or `/bin/zsh` when `None`.
    pub shell: Option<String>,
    pub working_directory: Option<PathBuf>,
    /// An argv to run first, as in [`PtySession::new`].
    pub command: Option<Vec<String>>,
    /// Variables to set in the child on top of the inherited environment,
    /// replacing inherited ones of the same name. `TERM` and `TERM_PROGRAM`
    /// stay Kimbo's.
    pub env: Vec<(String, String)>,
    /// `(cols, rows)` set on the PTY before the child starts.
    pub size: Option<(u16, u16)>,
}

/// Single-quote a string for safe inclusion in a `sh -c` command line.
///
/// Needed because a pane can be opened running a command Kimbo assembled from
/// data it read off disk — a Claude session id, a path — and that string ends
/// up inside a shell command. Wrapping in single quotes disables every form of
/// shell interpretation; the only character that needs care is the single
/// quote itself, which is closed, escaped and reopened.
fn shell_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Resolve a program name to the absolute path `execve` needs.
///
/// The PATH search `execvp` used to do happened in the forked child, where
/// neither the search nor execvp itself is async-signal-safe. Doing it in the
/// parent also turns "no such shell" into a real error on `PtySession::new`
/// instead of a child that dies immediately and leaves an empty pane.
fn resolve_program(program: &str) -> Result<PathBuf, SpawnError> {
    if program.contains('/') {
        return Ok(PathBuf::from(program));
    }
    let path = std::env::var_os("PATH").ok_or_else(|| SpawnError::PathUnset(program.to_owned()))?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable_file(candidate))
        .ok_or_else(|| SpawnError::ShellNotFound(program.to_owned()))
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// The environment handed to the child: everything the parent has, with
/// Kimbo's terminal identity forced on top.
///
/// TERM tells programs the terminal's capabilities. TERM_PROGRAM lets shell
/// startup scripts apply Kimbo-specific behavior (for example fastfetch image
/// layout). COLORTERM says that 24-bit colours work, which xterm-256color
/// does not. All were previously set with `std::env::set_var` between fork and
/// exec, which takes std's env lock in a process that inherited every lock the
/// parent held.
///
/// An entry whose name or value contains an interior NUL cannot be expressed
/// as a C string; it is dropped rather than failing the whole spawn, which is
/// also what it would have amounted to in the old inherited `environ`.
fn build_child_env(extra: &[(String, String)]) -> Vec<std::ffi::CString> {
    const OVERRIDES: [(&str, &str); 3] = [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "kimbo"),
    ];
    let forced = |key: &str| OVERRIDES.iter().any(|(name, _)| key == *name);
    // Kimbo's identity wins over a caller's value too.
    let extra: Vec<&(String, String)> = extra.iter().filter(|(k, _)| !forced(k)).collect();

    let mut entries: Vec<std::ffi::CString> = std::env::vars_os()
        .filter(|(key, _)| {
            !OVERRIDES
                .iter()
                .any(|(name, _)| key.as_os_str() == std::ffi::OsStr::new(name))
                && !extra
                    .iter()
                    .any(|(name, _)| key.as_os_str() == std::ffi::OsStr::new(name))
        })
        .filter_map(|(key, value)| {
            let key = key.as_os_str().as_bytes();
            let value = value.as_os_str().as_bytes();
            let mut buf = Vec::with_capacity(key.len() + value.len() + 1);
            buf.extend_from_slice(key);
            buf.push(b'=');
            buf.extend_from_slice(value);
            std::ffi::CString::new(buf).ok()
        })
        .collect();

    for (name, value) in extra {
        if let Ok(entry) = std::ffi::CString::new(format!("{}={}", name, value)) {
            entries.push(entry);
        }
    }
    for (name, value) in OVERRIDES {
        if let Ok(entry) = std::ffi::CString::new(format!("{}={}", name, value)) {
            entries.push(entry);
        }
    }
    entries
}

/// Serialises `forkpty`; see [`PtySession::with_options`].
static FORKPTY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Signals set back to their default in the child. An ignored signal stays
/// ignored across `execve`, and Rust programs ignore SIGPIPE.
const DEFAULT_SIGNALS: [libc::c_int; 11] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGPIPE,
    libc::SIGALRM,
    libc::SIGTERM,
    libc::SIGCHLD,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
    libc::SIGWINCH,
];

/// One past the highest descriptor the child closes. The lowest free number
/// is always given out first, so files other threads open before the fork
/// land in gaps or right above the highest one open now.
fn fd_limit() -> libc::c_int {
    const SLACK: libc::c_int = 256;
    let highest = std::fs::read_dir("/dev/fd").ok().and_then(|entries| {
        entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<libc::c_int>().ok())
            .max()
    });
    highest.unwrap_or(10_240 - SLACK) + SLACK
}

/// Gives a forked child a clean start: default signals, none blocked, and
/// no file but stdin, stdout and stderr. The other panes' terminals and the
/// app's files would stay open in the shell and all it starts.
///
/// # Safety
///
/// Only in the child, between the fork and `execve`: it closes descriptors
/// that others own.
unsafe fn reset_child(fd_limit: libc::c_int) {
    // SAFETY: all of these are async-signal-safe. `mask` is a local, made
    // empty before it is used, and the caller has only `execve` ahead.
    unsafe {
        for signal in DEFAULT_SIGNALS {
            libc::signal(signal, libc::SIG_DFL);
        }
        let mut mask: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut());
        for fd in 3..fd_limit {
            libc::close(fd);
        }
    }
}

/// Closes `master` in every program the app itself starts.
fn set_cloexec(master: &OwnedFd) -> Result<(), SpawnError> {
    // SAFETY: the descriptor is open: `master` holds it, borrowed for the call.
    let ret = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    if ret < 0 {
        return Err(SpawnError::Fcntl(
            "F_SETFD FD_CLOEXEC",
            io::Error::last_os_error(),
        ));
    }
    Ok(())
}

/// Makes reads of `master` return at once, for `try_read`.
fn set_nonblocking(master: &OwnedFd) -> Result<(), SpawnError> {
    let fd = master.as_raw_fd();
    // SAFETY: `fd` is open: it is held by `master`, borrowed for the call.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(SpawnError::Fcntl("F_GETFL", io::Error::last_os_error()));
    }
    // SAFETY: `fd` is open: it is held by `master`, borrowed for the call.
    let ret = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if ret < 0 {
        return Err(SpawnError::Fcntl(
            "F_SETFL O_NONBLOCK",
            io::Error::last_os_error(),
        ));
    }
    Ok(())
}

impl PtySession {
    /// Spawn a new PTY session using `forkpty` + `execve`.
    ///
    /// Shell defaults to `$SHELL` or `/bin/zsh`. Runs as a login shell (`-l`).
    /// Sets `TERM=xterm-256color`.
    /// `command`, when given, is an argv the pane runs instead of dropping
    /// straight to an interactive prompt. The shell still starts afterwards,
    /// so a pane opened on `claude --resume …` becomes an ordinary shell once
    /// that exits rather than dying and leaving a dead pane behind.
    pub fn new(
        shell: Option<String>,
        working_directory: Option<PathBuf>,
        command: Option<Vec<String>>,
    ) -> Result<Self, SpawnError> {
        Self::with_options(PtyOptions {
            shell,
            working_directory,
            command,
            ..PtyOptions::default()
        })
    }

    /// [`PtySession::new`] with extra environment variables and an initial
    /// size, both in place before the child runs.
    pub fn with_options(options: PtyOptions) -> Result<Self, SpawnError> {
        let PtyOptions {
            shell,
            working_directory,
            command,
            env,
            size,
        } = options;
        let shell_program = shell
            .unwrap_or_else(|| std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string()));

        // Everything the forked child needs is built HERE, in the parent.
        //
        // Between fork() and exec() only async-signal-safe work is legal. The
        // child of a multi-threaded process inherits exactly one thread but
        // every lock, so anything that allocates (`format!`, `CString::new`),
        // takes std's env lock (`std::env::set_var`) or locks stderr
        // (`eprintln!`) can deadlock against a lock some other thread happened
        // to hold at the instant of the fork. The child below is left with
        // chdir/execve/write/_exit, all of which POSIX lists as
        // async-signal-safe, reading data prepared up here.
        let command_arg = command.filter(|c| !c.is_empty()).map(|argv| {
            let quoted: Vec<String> = argv.iter().map(|a| shell_quote(a)).collect();
            // Hand back to an interactive login shell afterwards, so the pane
            // outlives the command.
            format!(
                "{}; exec {} -l",
                quoted.join(" "),
                shell_quote(&shell_program)
            )
        });
        let c_command = match command_arg
            .as_deref()
            .map(std::ffi::CString::new)
            .transpose()
        {
            Ok(v) => v,
            Err(_) => return Err(SpawnError::InteriorNul("command")),
        };

        // execve performs no PATH search, so the program is resolved here
        // where allocating and touching the filesystem are free. execvp would
        // search, but it is not async-signal-safe and gives no way to hand the
        // child an environment without calling setenv inside it.
        let shell_path = resolve_program(&shell_program)?;
        let c_shell = std::ffi::CString::new(shell_path.as_os_str().as_bytes())
            .map_err(|_| SpawnError::InteriorNul("shell path"))?;

        // Use the basename preceded by '-' as argv[0] for login shell convention,
        // and pass -l as an explicit argument as well.
        let basename = shell_program.rsplit('/').next().unwrap_or(&shell_program);
        let login_argv0 = std::ffi::CString::new(format!("-{}", basename))
            .map_err(|_| SpawnError::InteriorNul("shell argv0"))?;

        // `c"..."` literals are 'static, so the flags cost no allocation.
        let argv: Vec<*const libc::c_char> = match c_command {
            // [shell, -l, -c, "<cmd>; exec <shell> -l", NULL]
            Some(ref cmd) => vec![
                login_argv0.as_ptr(),
                c"-l".as_ptr(),
                c"-c".as_ptr(),
                cmd.as_ptr(),
                std::ptr::null(),
            ],
            None => vec![login_argv0.as_ptr(), c"-l".as_ptr(), std::ptr::null()],
        };

        // TERM and TERM_PROGRAM used to be set with std::env::set_var in the
        // child. Building the whole environment here instead keeps the child
        // allocation-free and lock-free: it inherits everything the parent
        // has, with Kimbo's identity forced on top.
        let env_storage = build_child_env(&env);
        let envp: Vec<*const libc::c_char> = env_storage
            .iter()
            .map(|entry| entry.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();

        let c_working_directory = match working_directory
            .as_ref()
            .map(|dir| std::ffi::CString::new(dir.as_os_str().as_bytes()))
            .transpose()
        {
            Ok(v) => v,
            Err(_) => return Err(SpawnError::InteriorNul("working directory")),
        };

        let mut master_fd: libc::c_int = -1;
        let mut winsize = size.map(|(cols, rows)| libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        });
        let winsize_ptr = winsize
            .as_mut()
            .map_or(std::ptr::null_mut(), |ws| ws as *mut libc::winsize);

        // macOS `forkpty` goes through `openpty`, which is not thread-safe
        // (it uses the static buffer of `ptsname`). Two threads opening a PTY
        // at the same moment made one of them fail now and then, so spawns
        // take turns. The child never unlocks: it only sets itself up and
        // `execve`s.
        let fd_limit = fd_limit();
        let (pid, spawn_error) = {
            let guard = FORKPTY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: `master_fd` and `winsize_ptr` are null or point to live locals for the call,
            // and FORKPTY_LOCK is held. In the child, the code below makes only async-signal-safe
            // calls, on strings and arrays built before the fork.
            let pid = unsafe {
                libc::forkpty(
                    &mut master_fd as *mut libc::c_int,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    winsize_ptr,
                )
            };
            if pid == 0 {
                std::mem::forget(guard);
            }
            (pid, io::Error::last_os_error())
        };

        if pid < 0 {
            return Err(SpawnError::Fork(spawn_error));
        }

        if pid == 0 {
            // === Child process ===
            // SAFETY: This is the forked child: it uses only async-signal-safe calls (those of
            // `reset_child`, `chdir`, `execve`, `write`, `_exit`) on `c_working_directory`,
            // `c_shell`, `argv` and `envp`, all built before the fork. `argv` and `envp` are
            // NULL-terminated arrays of pointers into strings that stay alive, and `execve`
            // replaces the process or `_exit` ends it.
            unsafe {
                reset_child(fd_limit);
                if let Some(ref dir) = c_working_directory {
                    // Best effort, as before: a directory that has since gone
                    // away leaves the pane in the inherited cwd rather than
                    // failing to open at all.
                    libc::chdir(dir.as_ptr());
                }

                libc::execve(c_shell.as_ptr(), argv.as_ptr(), envp.as_ptr());

                // execve only returns on failure. A static byte string written
                // straight to fd 2 keeps even this path allocation-free.
                let msg = b"kimbo: failed to exec the shell\n";
                libc::write(
                    libc::STDERR_FILENO,
                    msg.as_ptr() as *const libc::c_void,
                    msg.len(),
                );
                libc::_exit(1);
            }
        }

        // === Parent process ===
        // SAFETY: `master_fd` was just returned by `forkpty` in the parent and nothing else owns or
        // closes it, so the `OwnedFd` takes sole ownership.
        let master_owned = unsafe { OwnedFd::from_raw_fd(master_fd) };

        set_nonblocking(&master_owned)?;
        set_cloexec(&master_owned)?;

        log::info!(
            "PTY session spawned: pid={}, master_fd={}, shell={}",
            pid,
            master_fd,
            shell_program
        );

        Ok(Self {
            master_fd: master_owned,
            child_pid: pid as u32,
            killed: Arc::new(AtomicBool::new(false)),
            exit_code: std::sync::OnceLock::new(),
        })
    }

    pub fn write(&mut self, data: &[u8]) {
        let fd = self.master_fd.as_raw_fd();
        let mut offset = 0;
        while offset < data.len() {
            // SAFETY: `fd` is open while `self.master_fd` lives. The pointer is `data[offset..]`
            // (offset < data.len()) and the length is the rest of `data`, so the read stays inside
            // the slice.
            let ret = unsafe {
                libc::write(
                    fd,
                    data[offset..].as_ptr() as *const libc::c_void,
                    data.len() - offset,
                )
            };
            if ret < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                log::warn!("PTY write error: {}", err);
                break;
            }
            offset += ret as usize;
        }
    }

    /// One non-blocking write of as much of `data` as the PTY takes now.
    /// Returns the bytes written, which may be fewer than `data.len()`; a
    /// full input queue is `ErrorKind::WouldBlock`. Nothing is logged: the
    /// caller keeps what was not written and retries when the fd is
    /// writable.
    pub fn try_write(&self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let fd = self.master_fd.as_raw_fd();
        loop {
            // SAFETY: `fd` is open while `self.master_fd` lives, and the pointer and length are
            // those of `data`.
            let ret = unsafe { libc::write(fd, data.as_ptr() as *const libc::c_void, data.len()) };
            if ret >= 0 {
                return Ok(ret as usize);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    /// Non-blocking read from the PTY. Returns `Err` with `WouldBlock` if
    /// nothing is available. Returns `Ok(0)` on EOF (shell exited).
    pub fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let fd = self.master_fd.as_raw_fd();
        // SAFETY: `fd` is open while `self.master_fd` lives. `buf` is a live, exclusively borrowed
        // slice and its length is passed, so `read` writes only inside it.
        let ret = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if ret < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(ret as usize)
        }
    }

    /// Resize the PTY via `ioctl(TIOCSWINSZ)`.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let fd = self.master_fd.as_raw_fd();
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `fd` is open while `self.master_fd` lives and `&ws` points to a valid `winsize`,
        // which is what TIOCSWINSZ reads.
        let ret = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &ws) };
        if ret < 0 {
            log::warn!("TIOCSWINSZ failed: {}", io::Error::last_os_error());
        }
    }

    /// Get the child shell's current working directory by querying the OS.
    /// On macOS this uses `proc_pidinfo`; on Linux it reads `/proc/{pid}/cwd`.
    /// Returns `None` on failure or unsupported platforms.
    pub fn cwd(&self) -> Option<PathBuf> {
        get_cwd_of_pid(self.child_pid)
    }

    pub fn pid(&self) -> u32 {
        self.child_pid
    }

    /// The shell's exit code once it has exited, `None` while it runs. A
    /// shell ended by a signal reports 128 plus the signal number, as shells
    /// do for `$?`.
    ///
    /// The status is peeked at (`waitid` with `WNOWAIT`), not consumed: the
    /// exited shell stays a zombie until [`PtySession::kill_tree`] (or
    /// `Drop`) reaps it, so its pid, which `kill_tree` signals as a process
    /// group, cannot be handed to another process first. Also `None` if
    /// someone else already reaped the shell.
    pub fn try_wait(&self) -> Option<i32> {
        if let Some(code) = self.exit_code.get() {
            return Some(*code);
        }
        let code = peek_exit_code(self.child_pid as libc::pid_t)?;
        Some(*self.exit_code.get_or_init(|| code))
    }

    /// Get the raw master file descriptor (e.g., for cloning into reader threads).
    pub fn master_raw_fd(&self) -> RawFd {
        self.master_fd.as_raw_fd()
    }

    /// True when the PTY has a foreground child process distinct from the
    /// shell — i.e. the shell has spawned something (vim, `npm run dev`,
    /// `claude code`, …) and is currently waiting on it. Used by the quit
    /// confirmation flow to decide whether a pane is genuinely "active"
    /// vs. sitting at an idle prompt.
    ///
    /// Uses tcgetpgrp on the master FD: the foreground process group of
    /// the controlling terminal. When no child is in the foreground, this
    /// equals the shell's own PGID (which, as a session leader, equals
    /// its PID). Any other value means a child has taken the foreground
    /// via the shell's normal job-control handoff.
    ///
    /// On failure (FD closed, ENOTTY, child already reaped) returns
    /// `false` — better to skip a confirmation than to falsely warn about
    /// a dead pane.
    pub fn is_busy(&self) -> bool {
        // SAFETY: The fd comes from `self.master_fd`, which is open; `tcgetpgrp` only takes the fd
        // and reports failure by return value.
        let fg = unsafe { libc::tcgetpgrp(self.master_fd.as_raw_fd()) };
        // 0: no foreground group yet, the shell is still starting.
        if fg <= 0 {
            return false;
        }
        (fg as u32) != self.child_pid
    }

    /// Send SIGHUP to the entire shell session synchronously, then escalate
    /// to SIGKILL on a detached 150 ms timer. Idempotent — `Drop` will call
    /// this as a safety net but it's a no-op if the explicit close path
    /// already ran. This is the primary pane-shutdown mechanism; the app
    /// calls it when a pane closes and on quit rather than relying on
    /// `Drop`.
    ///
    /// Does NOT close the master fd — that happens via the OwnedFd destructor
    /// when the session is dropped. Closing the master fd here used to seem
    /// helpful (EIO to slave can unwedge a shell stuck in a PTY write), but
    /// in production a pane's reader thread is constantly draining the
    /// master, so the shell never blocks on PTY-write in the first place. And
    /// libc::close from this thread doesn't actually free the kernel fd while
    /// the reader thread is mid-`read` — it just decrements the refcount —
    /// which on macOS combines with PTY-master close semantics to wedge the
    /// app. The kill works fine without it: SIGHUP/SIGKILL → shell exits →
    /// slave closes → reader's read returns 0 → reader thread exits → master
    /// fd is finally closed when the session is dropped.
    pub fn kill_tree(&self) {
        self.killer().kill_tree();
    }

    /// A handle that runs [`PtySession::kill_tree`] without the session, so
    /// an owner that keeps the session behind a lock can kill the shell even
    /// while another thread holds that lock. Shares the session's
    /// once-only guard: whichever kills first, the other is a no-op.
    pub fn killer(&self) -> PtyKiller {
        PtyKiller {
            child_pid: self.child_pid,
            killed: self.killed.clone(),
        }
    }
}

/// Kills a [`PtySession`]'s process tree; see [`PtySession::killer`].
#[derive(Clone, Debug)]
pub struct PtyKiller {
    child_pid: u32,
    killed: Arc<AtomicBool>,
}

impl PtyKiller {
    /// [`PtySession::kill_tree`].
    pub fn kill_tree(&self) {
        if self.killed.swap(true, Ordering::SeqCst) {
            return;
        }
        let shell_pid = self.child_pid as libc::pid_t;
        session_kill(shell_pid, libc::SIGHUP);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            session_kill(shell_pid, libc::SIGKILL);
            // SAFETY: `waitpid` takes a pid and a null status pointer, which is allowed, so no
            // memory is accessed.
            unsafe {
                libc::waitpid(shell_pid, std::ptr::null_mut(), libc::WNOHANG);
            }
        });
        log::info!(
            "kill_tree: shell_pid={} (SIGHUP → SIGKILL 150ms)",
            self.child_pid
        );
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        // Safety net: the explicit close path is supposed to have called
        // kill_tree already. The idempotency guard inside kill_tree makes
        // this a no-op in the normal flow, but it still catches sessions
        // dropped via a path that didn't go through it (tests, panics).
        //
        // master_fd's OwnedFd destructor runs after this body returns and
        // closes the kernel fd — which is what unwedges a reader thread
        // still blocked in libc::read once kill_tree has driven the shell
        // to exit.
        if !self.killed.load(Ordering::SeqCst) {
            self.kill_tree();
        }
    }
}

/// The exit code of `pid` if it has exited, without reaping it.
#[cfg(unix)]
fn peek_exit_code(pid: libc::pid_t) -> Option<i32> {
    // Zeroed so that "no child has changed state" (WNOHANG) reads as pid 0.
    // SAFETY: `siginfo_t` is plain integers and unions of them, for which all-zero bytes are a
    // valid value.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid, writable `siginfo_t` that lives past the call, which is the out-
    // parameter `waitid` fills in.
    let ret = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if ret != 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    let (si_pid, status) = unsafe { (info.si_pid(), info.si_status()) };
    #[cfg(not(target_os = "linux"))]
    let (si_pid, status) = (info.si_pid, info.si_status);
    if si_pid != pid {
        return None;
    }
    match info.si_code {
        libc::CLD_EXITED => Some(status),
        // Killed, or killed with a core dump: the signal is in si_status.
        _ => Some(128 + status),
    }
}

/// Send `sig` to every process whose session leader is `sid`. On macOS
/// we use `proc_listpids` + `getsid` to enumerate — there's no POSIX
/// API for "kill a whole session" so this is the portable way to reach
/// bg jobs whose PGRP differs from the session leader's.
#[cfg(unix)]
fn session_kill(sid: libc::pid_t, sig: libc::c_int) {
    // Always hit the session leader's own PGRP first — covers the
    // idle-shell case where proc_listpids below hasn't refreshed.
    // SAFETY: `killpg` takes only integers and touches no memory of ours.
    unsafe { libc::killpg(sid, sig) };
    let pids = list_session_pids(sid);
    log::debug!(
        "session_kill: sid={} sig={} session_members={:?}",
        sid,
        sig,
        pids
    );
    for pid in &pids {
        if *pid > 0 && *pid != sid {
            // SAFETY: `kill` takes only integers and touches no memory of ours, and `*pid` is
            // checked to be positive.
            unsafe { libc::kill(*pid, sig) };
        }
    }
    // Process-tree fallback: enumerate descendants by PPID chain too,
    // because some child processes call setsid() themselves and end up
    // in a different session than `sid`. The session-filter above
    // misses those — but they're still descendants of the shell.
    let descendants = list_descendant_pids(sid);
    log::debug!(
        "session_kill: sid={} descendants_by_ppid={:?}",
        sid,
        descendants
    );
    for pid in descendants {
        if pid > 0 && pid != sid {
            // Duplicate kills are harmless (ESRCH if already dead).
            // SAFETY: `kill` takes only integers and touches no memory of ours, and `pid` is
            // checked to be positive.
            unsafe { libc::kill(pid, sig) };
        }
    }
}

/// Walk the process tree and return every descendant of `root` by PPID
/// ancestry. Independent of session membership — catches processes that
/// called setsid() themselves. Runs off a single proc_listpids
/// snapshot, so concurrent forks may be missed on the first pass; the
/// 150 ms SIGKILL escalation tends to catch any stragglers.
#[cfg(target_os = "macos")]
fn list_descendant_pids(root: libc::pid_t) -> Vec<libc::pid_t> {
    use std::collections::{HashMap, HashSet, VecDeque};
    extern "C" {
        fn proc_listpids(
            kind: u32,
            typeinfo: u32,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
        fn proc_pidinfo(
            pid: libc::pid_t,
            flavor: libc::c_int,
            arg: u64,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }
    #[repr(C)]
    #[derive(Copy, Clone)]
    struct ProcBsdShortInfo {
        pbsi_pid: u32,
        pbsi_ppid: u32,
        pbsi_pgid: u32,
        pbsi_status: u32,
        pbsi_comm: [u8; 16],
        pbsi_flags: u32,
        pbsi_uid: u32,
        pbsi_gid: u32,
        pbsi_ruid: u32,
        pbsi_rgid: u32,
        pbsi_svuid: u32,
        pbsi_svgid: u32,
        pbsi_rfu_1: u32,
    }
    const PROC_ALL_PIDS: u32 = 1;
    const PROC_PIDT_SHORTBSDINFO: libc::c_int = 13;

    // SAFETY: A null buffer with size 0 is the documented way to ask `proc_listpids` for the needed
    // byte count; nothing is written.
    let needed = unsafe { proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let count = (needed as usize) / std::mem::size_of::<libc::pid_t>() + 32;
    let mut pids: Vec<libc::pid_t> = vec![0; count];
    // SAFETY: `pids` is a live allocation of `pids.len()` pids and the byte size passed is exactly
    // `pids.len() * size_of::<pid_t>()`, so `proc_listpids` writes only inside it.
    let filled = unsafe {
        proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr() as *mut libc::c_void,
            (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if filled <= 0 {
        return Vec::new();
    }
    let n = (filled as usize) / std::mem::size_of::<libc::pid_t>();
    pids.truncate(n);
    pids.retain(|&p| p > 0);

    // Build a child-map (ppid -> [pid]).
    let mut children: HashMap<libc::pid_t, Vec<libc::pid_t>> = HashMap::new();
    for &pid in &pids {
        let mut info = ProcBsdShortInfo {
            pbsi_pid: 0,
            pbsi_ppid: 0,
            pbsi_pgid: 0,
            pbsi_status: 0,
            pbsi_comm: [0; 16],
            pbsi_flags: 0,
            pbsi_uid: 0,
            pbsi_gid: 0,
            pbsi_ruid: 0,
            pbsi_rgid: 0,
            pbsi_svuid: 0,
            pbsi_svgid: 0,
            pbsi_rfu_1: 0,
        };
        // SAFETY: `info` is a `#[repr(C)]` mirror of `proc_bsdshortinfo`, writable and live, and
        // the size passed is its `size_of`, so `proc_pidinfo` writes only inside it.
        let ret = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDT_SHORTBSDINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                std::mem::size_of::<ProcBsdShortInfo>() as libc::c_int,
            )
        };
        if ret <= 0 {
            continue;
        }
        children
            .entry(info.pbsi_ppid as libc::pid_t)
            .or_default()
            .push(pid);
    }

    // BFS from root: anything reachable via child edges is a descendant.
    let mut seen: HashSet<libc::pid_t> = HashSet::new();
    let mut queue: VecDeque<libc::pid_t> = VecDeque::new();
    queue.push_back(root);
    while let Some(p) = queue.pop_front() {
        if let Some(ks) = children.get(&p) {
            for &k in ks {
                if seen.insert(k) {
                    queue.push_back(k);
                }
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn list_descendant_pids(root: libc::pid_t) -> Vec<libc::pid_t> {
    // Linux: walk /proc/*/stat — field 4 is ppid. Build the child-map
    // once, BFS from root. Same shape as the macOS path above.
    use std::collections::{HashMap, HashSet, VecDeque};
    let mut children: HashMap<libc::pid_t, Vec<libc::pid_t>> = HashMap::new();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let Ok(pid) = name.parse::<libc::pid_t>() else {
            continue;
        };
        let stat_path = format!("/proc/{}/stat", pid);
        let Ok(stat) = std::fs::read_to_string(&stat_path) else {
            continue;
        };
        // PPID is field 4. Field 2 is `(comm)` which can contain spaces;
        // parse by finding the closing ')'.
        let Some(after_comm) = stat.rsplit(')').next() else {
            continue;
        };
        let fields: Vec<&str> = after_comm.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        let Ok(ppid) = fields[1].parse::<libc::pid_t>() else {
            continue;
        };
        children.entry(ppid).or_default().push(pid);
    }
    let mut seen: HashSet<libc::pid_t> = HashSet::new();
    let mut queue: VecDeque<libc::pid_t> = VecDeque::new();
    queue.push_back(root);
    while let Some(p) = queue.pop_front() {
        if let Some(ks) = children.get(&p) {
            for &k in ks {
                if seen.insert(k) {
                    queue.push_back(k);
                }
            }
        }
    }
    seen.into_iter().collect()
}

#[cfg(target_os = "macos")]
fn list_session_pids(sid: libc::pid_t) -> Vec<libc::pid_t> {
    // First call with a null buffer to discover the byte count; second
    // call fetches the PID list. Both are lock-free reads from the
    // kernel proc table — no visible cost.
    extern "C" {
        fn proc_listpids(
            kind: u32,
            typeinfo: u32,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }
    const PROC_ALL_PIDS: u32 = 1;
    // SAFETY: A null buffer with size 0 is the documented way to ask `proc_listpids` for the needed
    // byte count; nothing is written.
    let needed = unsafe { proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    // Add a safety margin — processes can fork between the two calls.
    let count = (needed as usize) / std::mem::size_of::<libc::pid_t>() + 32;
    let mut pids: Vec<libc::pid_t> = vec![0; count];
    // SAFETY: `pids` is a live allocation of `pids.len()` pids and the byte size passed is exactly
    // `pids.len() * size_of::<pid_t>()`, so `proc_listpids` writes only inside it.
    let filled = unsafe {
        proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr() as *mut libc::c_void,
            (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if filled <= 0 {
        return Vec::new();
    }
    let n = (filled as usize) / std::mem::size_of::<libc::pid_t>();
    pids.truncate(n);
    // SAFETY: `getsid` takes only an integer pid and touches no memory of ours.
    pids.retain(|&p| p > 0 && unsafe { libc::getsid(p) } == sid);
    pids
}

#[cfg(all(unix, not(target_os = "macos")))]
fn list_session_pids(sid: libc::pid_t) -> Vec<libc::pid_t> {
    // Linux: scan /proc for PIDs whose `status`/`stat` file reports our
    // session. Small allocations, called at-most-twice per pane close.
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let Ok(pid) = name.parse::<libc::pid_t>() else {
            continue;
        };
        if unsafe { libc::getsid(pid) } == sid {
            out.push(pid);
        }
    }
    out
}

#[cfg(test)]
mod shell_quote_tests {
    use super::shell_quote;

    // A pane can be opened running a command Kimbo built from data it read off
    // disk. That string reaches a shell, so quoting is the boundary that keeps
    // a filename or a session id from becoming a command.
    #[test]
    fn wraps_plain_values_in_single_quotes() {
        assert_eq!(shell_quote("claude"), "'claude'");
        assert_eq!(
            shell_quote("6523937f-34ba-4eec-b5f8-615d4958802f"),
            "'6523937f-34ba-4eec-b5f8-615d4958802f'"
        );
    }

    #[test]
    fn neutralises_shell_metacharacters() {
        for raw in [
            "a; rm -rf /",
            "$(whoami)",
            "`id`",
            "a && b",
            "a | b",
            "a > /tmp/x",
            "~/secrets",
            "*",
        ] {
            let q = shell_quote(raw);
            assert!(q.starts_with('\'') && q.ends_with('\''), "{q} not quoted");
            // Everything between the outer quotes is literal: the only way out
            // of a single-quoted string is a quote character, and the inner
            // content must contain none that are unescaped.
            let inner = &q[1..q.len() - 1];
            assert!(
                !inner.contains('\'') || inner.contains(r"'\''"),
                "{q} escapes badly"
            );
        }
    }

    #[test]
    fn escapes_embedded_single_quotes() {
        // The one character that can terminate the quoting. Closed, escaped,
        // reopened — the classic '\'' dance.
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        // A crafted value trying to break out and append a command stays inert.
        let hostile = "x'; rm -rf ~; echo '";
        let q = shell_quote(hostile);
        assert!(
            !q.contains("; rm -rf ~; echo ") || q.contains(r"'\''"),
            "{q}"
        );
    }
}

#[cfg(test)]
mod spawn_error_tests {
    use super::{PtySession, SpawnError};

    #[test]
    fn a_shell_missing_from_path_is_shell_not_found() {
        let err = PtySession::new(Some("kimbo-no-such-shell".into()), None, None)
            .expect_err("spawn should fail");
        assert!(matches!(err, SpawnError::ShellNotFound(ref s) if s == "kimbo-no-such-shell"));
        assert_eq!(
            err.to_string(),
            "cannot find shell \"kimbo-no-such-shell\" on PATH"
        );
    }

    #[test]
    fn a_nul_in_the_command_is_named() {
        let command = Some(vec!["echo".to_owned(), "a\0b".to_owned()]);
        let err =
            PtySession::new(Some("/bin/sh".into()), None, command).expect_err("spawn should fail");
        assert!(matches!(err, SpawnError::InteriorNul("command")));
        assert_eq!(err.to_string(), "command contains an interior NUL byte");
    }
}
