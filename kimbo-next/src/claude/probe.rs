//! Probes of Claude Code's own files, through an explicit [`ClaudeHome`]:
//! which pane runs a Claude session, its live status, the totals of its
//! transcript, its background jobs and the session it was branched from.
//!
//! Everything read here is written by another program, so it is treated
//! as untrusted: every file is size-capped before it is read, only regular
//! files are read, checked on the opened file and opened without waiting
//! (a FIFO would block the reader), JSON is parsed into
//! typed shapes and a line that does not fit is skipped, and no id read
//! from disk becomes a path component unless it has a fixed safe shape.
//!
//! These functions do blocking I/O (`ps`, files): callers run them on a
//! background executor, never on the UI thread.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kimbo_terminal::claude_session::BackgroundJobState;
use kimbo_terminal::{run_shell_with_deadline, ClaudeStatus};
use serde::Deserialize;

use super::ClaudeHome;
use crate::panes::PaneId;

/// Cap on one `ps` snapshot, as today.
pub const PROBE_BUDGET: Duration = Duration::from_millis(500);
/// Largest `sessions/<pid>.json` read.
pub(crate) const SESSION_FILE_CAP: u64 = 64 * 1024;
/// Largest `jobs/<short>/state.json` read.
const JOB_FILE_CAP: u64 = 64 * 1024;
/// Most background jobs looked at.
const MAX_JOBS: usize = 512;
/// Most transcript bytes summed: a longer transcript's tail is not counted.
const TRANSCRIPT_CAP: u64 = 256 * 1024 * 1024;
/// Longest transcript line parsed; a longer one is skipped.
const LINE_CAP: usize = 8 * 1024 * 1024;
/// Most bytes read for a transcript's first line.
const ORIGIN_CAP: u64 = 256 * 1024;
/// Most project folders searched for a transcript.
const MAX_PROJECTS: usize = 4096;

// ---------------------------------------------------------------------------
// The process table
// ---------------------------------------------------------------------------

/// One `ps -axo pid=,ppid=,args=` snapshot: `(pid, ppid, args)` rows in
/// `ps` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessTable(pub Vec<(u32, u32, String)>);

impl ProcessTable {
    /// Parses `ps` output; lines that are not `pid ppid args` (any run of
    /// spaces between, leading spaces allowed) are skipped.
    pub fn parse(ps_output: &str) -> Self {
        ProcessTable(
            ps_output
                .lines()
                .filter_map(parse_ps_line)
                .map(|(pid, ppid, args)| (pid, ppid, args.to_string()))
                .collect(),
        )
    }

    /// Every transitive descendant of `root` (not `root` itself), in tree
    /// order: each child's subtree before its next sibling, siblings in
    /// `ps` order. A pid is listed once, so a cycle (pid 0 is its own
    /// parent) ends the walk.
    pub fn descendants(&self, root: u32) -> Vec<(u32, &str)> {
        let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, (_, ppid, _)) in self.0.iter().enumerate() {
            children.entry(*ppid).or_default().push(i);
        }
        let mut seen = HashSet::from([root]);
        let mut out = Vec::new();
        let mut stack: Vec<usize> = children
            .get(&root)
            .map(|k| k.iter().rev().copied().collect())
            .unwrap_or_default();
        while let Some(i) = stack.pop() {
            let (pid, _, args) = &self.0[i];
            if !seen.insert(*pid) {
                continue;
            }
            out.push((*pid, args.as_str()));
            if let Some(kids) = children.get(pid) {
                stack.extend(kids.iter().rev());
            }
        }
        out
    }
}

/// `pid ppid args`, `args` the rest of the line.
fn parse_ps_line(line: &str) -> Option<(u32, u32, &str)> {
    let line = line.trim_start();
    let (pid, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (ppid, rest) = rest.split_once(char::is_whitespace)?;
    Some((pid.parse().ok()?, ppid.parse().ok()?, rest.trim_start()))
}

/// A `ps -axo pid=,ppid=,args=` snapshot, or `None` when `ps` failed or
/// did not answer within `budget` (it is then killed). Runs through
/// [`run_shell_with_deadline`]. Lists every process on the machine, so the
/// monitor uses [`read_descendant_table`] instead.
pub fn read_process_table(budget: Duration) -> Option<ProcessTable> {
    run_shell_with_deadline("/bin/ps", &["-axo"], "pid=,ppid=,args=", budget)
        .map(|out| ProcessTable::parse(&out))
}

/// Most processes [`read_descendant_table`] lists under all its roots.
pub const MAX_DESCENDANTS: usize = 4096;

/// The processes under `roots` only: every transitive descendant of each
/// root as a `(pid, ppid, args)` row, so
/// [`ProcessTable::descendants`] of a root gives what it gives on a full
/// `ps` table (siblings in pid order, as `ps` lists them). Asks the kernel
/// for each process's children (`proc_listchildpids`), so its cost
/// follows the panes' own process trees, not every process on the
/// machine, and nothing is spawned. `args` is left empty: the probes look
/// a session up by pid (`sessions/<pid>.json`), never by command line.
/// At most [`MAX_DESCENDANTS`] rows. Blocking syscalls: call it off the
/// UI thread.
#[cfg(target_os = "macos")]
pub fn read_descendant_table(roots: &[u32]) -> ProcessTable {
    let mut rows = Vec::new();
    // Parents asked once and children listed once, so a root inside
    // another root's tree is still listed under it, and a cycle ends.
    let mut walked = HashSet::new();
    let mut listed = HashSet::new();
    // Each parent's children land in pid order; `descendants` rebuilds
    // tree order from the parent links.
    let mut stack: Vec<u32> = roots.to_vec();
    while let Some(parent) = stack.pop() {
        if !walked.insert(parent) {
            continue;
        }
        for kid in child_pids(parent) {
            if rows.len() >= MAX_DESCENDANTS {
                return ProcessTable(rows);
            }
            if listed.insert(kid) {
                rows.push((kid, parent, String::new()));
                stack.push(kid);
            }
        }
    }
    ProcessTable(rows)
}

/// The same table from a `ps` snapshot, where there is no libproc.
#[cfg(not(target_os = "macos"))]
pub fn read_descendant_table(roots: &[u32]) -> ProcessTable {
    let Some(all) = read_process_table(PROBE_BUDGET) else {
        return ProcessTable::default();
    };
    let mut keep: HashSet<u32> = HashSet::new();
    for &root in roots {
        keep.extend(all.descendants(root).into_iter().map(|(pid, _)| pid));
    }
    ProcessTable(
        all.0
            .into_iter()
            .filter(|(pid, _, _)| keep.contains(pid))
            .take(MAX_DESCENDANTS)
            .collect(),
    )
}

/// `pid`'s direct children in pid order; empty when it has none or is
/// gone.
#[cfg(target_os = "macos")]
fn child_pids(pid: u32) -> Vec<u32> {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return Vec::new();
    };
    let mut cap = 64usize;
    loop {
        let mut buf: Vec<libc::pid_t> = vec![0; cap];
        let bytes = (cap * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `buf` holds `bytes` bytes; the kernel writes at most
        // that many and returns how many pids it wrote.
        let n = unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), bytes) };
        let Ok(n) = usize::try_from(n) else {
            return Vec::new();
        };
        // A full buffer may have cut the list short: ask again, larger.
        if n >= cap && cap < MAX_DESCENDANTS {
            cap *= 4;
            continue;
        }
        buf.truncate(n.min(cap));
        let mut kids: Vec<u32> = buf
            .into_iter()
            .filter_map(|p| u32::try_from(p).ok())
            .filter(|&p| p != 0)
            .collect();
        kids.sort_unstable();
        kids.dedup();
        return kids;
    }
}

// ---------------------------------------------------------------------------
// Capped, strict reads
// ---------------------------------------------------------------------------

/// `O_NONBLOCK` from `<fcntl.h>`.
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(target_vendor = "apple"))]
const O_NONBLOCK: i32 = 0o4000;

/// `path` opened for reading when it is a regular file (a symlink
/// followed), with its size. The open never waits (`O_NONBLOCK`: a FIFO
/// swapped in has no writer to wait for) and the type is checked on the
/// file opened, not on the path before it, so nothing can be swapped in
/// between.
fn open_regular(path: &Path) -> Option<(File, u64)> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    meta.is_file().then_some((file, meta.len()))
}

/// The whole of `path` when it is a regular file of at most `cap` bytes.
pub(crate) fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let (file, len) = open_regular(path)?;
    if len > cap {
        return None;
    }
    let mut body = Vec::new();
    file.take(cap + 1).read_to_end(&mut body).ok()?;
    (body.len() as u64 <= cap).then_some(body)
}

/// Calls `f` with each line of `reader` (without its newline), at most
/// `total` bytes in all; a line longer than `line_cap` is skipped.
fn for_each_line(reader: impl BufRead, total: u64, line_cap: usize, mut f: impl FnMut(&[u8])) {
    let mut reader = reader.take(total);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match (&mut reader)
            .take(line_cap as u64 + 1)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        } else if buf.len() > line_cap {
            // Too long: drop the rest of it.
            if reader.skip_until(b'\n').is_err() {
                return;
            }
            continue;
        }
        f(&buf);
    }
}

/// A session id that may become a file name: a bare UUID (8-4-4-4-12 hex).
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// 1 to 64 chars of hex and `-`.
fn is_session_token(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Claude's project folder name for `cwd`: every `/` becomes `-`. `None`
/// when the result could leave the projects folder (`.`, `..`, empty).
fn encode_cwd(cwd: &str) -> Option<String> {
    let encoded = cwd.replace('/', "-");
    (!matches!(encoded.as_str(), "" | "." | "..") && !encoded.contains('\0')).then_some(encoded)
}

// ---------------------------------------------------------------------------
// sessions/<pid>.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PidSession {
    #[serde(rename = "sessionId")]
    session_id: String,
    cwd: Option<String>,
    #[serde(default, rename = "startedAt")]
    started_at_ms: u64,
    status: Option<String>,
    #[serde(rename = "waitingFor")]
    waiting_for: Option<String>,
    #[serde(rename = "statusUpdatedAt")]
    status_updated_at_ms: Option<u64>,
}

fn read_pid_session(home: &ClaudeHome, pid: u32) -> Option<PidSession> {
    let body = read_capped(
        &home.sessions_dir().join(format!("{pid}.json")),
        SESSION_FILE_CAP,
    )?;
    serde_json::from_slice(&body).ok()
}

/// The first descendant of `root` with a readable session file.
fn first_session(home: &ClaudeHome, table: &ProcessTable, root: u32) -> Option<PidSession> {
    table
        .descendants(root)
        .into_iter()
        .find_map(|(pid, _)| read_pid_session(home, pid))
}

// ---------------------------------------------------------------------------
// The transcript's totals
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Stats {
    input_tokens: u64,
    output_tokens: u64,
    model: Option<String>,
    permission_mode: Option<String>,
    message_count: u32,
    tool_count: u32,
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "permissionMode")]
    permission_mode: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    model: Option<String>,
    usage: Option<Usage>,
    #[serde(default)]
    content: Content,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Content {
    Blocks(Vec<Block>),
    #[default]
    #[serde(skip)]
    None,
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// Sums a transcript: tokens add up, `user` and `assistant` lines are
/// messages, `tool_use` blocks of assistant lines are tools, the model and
/// permission mode are the last seen. Lines that do not parse are skipped.
fn read_stats(path: &Path) -> Stats {
    let mut stats = Stats::default();
    let Some((file, _)) = open_regular(path) else {
        return stats;
    };
    for_each_line(BufReader::new(file), TRANSCRIPT_CAP, LINE_CAP, |line| {
        let Ok(line) = serde_json::from_slice::<Line>(line) else {
            return;
        };
        let kind = line.kind.as_deref().unwrap_or("");
        if kind == "permission-mode" {
            if let Some(mode) = line.permission_mode {
                stats.permission_mode = Some(mode);
            }
            return;
        }
        let assistant = kind == "assistant";
        if assistant || kind == "user" {
            stats.message_count = stats.message_count.saturating_add(1);
        }
        let Some(message) = line.message else {
            return;
        };
        if let Some(usage) = message.usage {
            stats.input_tokens = stats
                .input_tokens
                .saturating_add(usage.input_tokens.unwrap_or(0));
            stats.output_tokens = stats
                .output_tokens
                .saturating_add(usage.output_tokens.unwrap_or(0));
        }
        if let Some(model) = message.model {
            stats.model = Some(model);
        }
        if let (true, Content::Blocks(blocks)) = (assistant, &message.content) {
            let tools = blocks
                .iter()
                .filter(|b| b.kind.as_deref() == Some("tool_use"))
                .count();
            stats.tool_count = stats.tool_count.saturating_add(tools as u32);
        }
    });
    stats
}

/// The Claude session under `root`: the first descendant with a readable
/// `sessions/<pid>.json`, with the totals of
/// `projects/<encoded cwd>/<session>.jsonl` when the session id is a bare
/// UUID (any other id could walk out of the folder, so its totals are
/// zero and nothing else is read).
pub fn status_for_root(home: &ClaudeHome, table: &ProcessTable, root: u32) -> Option<ClaudeStatus> {
    status_with_cwd(home, table, root).map(|(status, _)| status)
}

/// [`status_for_root`] with the session's folder from its session file.
pub fn status_with_cwd(
    home: &ClaudeHome,
    table: &ProcessTable,
    root: u32,
) -> Option<(ClaudeStatus, Option<PathBuf>)> {
    let session = first_session(home, table, root)?;
    let stats = session
        .cwd
        .as_deref()
        .filter(|_| is_uuid(&session.session_id))
        .and_then(encode_cwd)
        .map(|dir| {
            read_stats(
                &home
                    .projects_dir()
                    .join(dir)
                    .join(format!("{}.jsonl", session.session_id)),
            )
        })
        .unwrap_or_default();
    let cwd = session.cwd.map(PathBuf::from);
    Some((
        ClaudeStatus {
            session_id: session.session_id,
            model: stats.model,
            started_at_ms: session.started_at_ms,
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            permission_mode: stats.permission_mode,
            message_count: stats.message_count,
            tool_count: stats.tool_count,
        },
        cwd,
    ))
}

// ---------------------------------------------------------------------------
// Tab states and background jobs
// ---------------------------------------------------------------------------

/// Claude's live state for one pane, uninterpreted: what counts as busy is
/// decided by the tab dot, not here.
#[derive(Clone, Debug)]
pub struct PaneClaudeState {
    pub pane: PaneId,
    pub session_id: String,
    pub status: Option<String>,
    pub waiting_for: Option<String>,
    pub status_updated_at_ms: Option<u64>,
    /// The session's folder, as its session file says.
    pub cwd: Option<PathBuf>,
    pub background: Vec<BackgroundJobState>,
}

// `BackgroundJobState` (kimbo-terminal) has no `PartialEq`, so this
// compares its fields.
impl PartialEq for PaneClaudeState {
    fn eq(&self, other: &Self) -> bool {
        self.pane == other.pane
            && self.session_id == other.session_id
            && self.status == other.status
            && self.waiting_for == other.waiting_for
            && self.status_updated_at_ms == other.status_updated_at_ms
            && self.cwd == other.cwd
            && self.background.len() == other.background.len()
            && self.background.iter().zip(&other.background).all(|(a, b)| {
                a.session_id == b.session_id
                    && a.tempo == b.tempo
                    && a.in_flight_tasks == b.in_flight_tasks
                    && a.updated_at == b.updated_at
                    && a.detail == b.detail
            })
    }
}

#[derive(Deserialize)]
struct JobState {
    #[serde(rename = "sessionId")]
    session_id: String,
    /// Required: a job is attached to the session that forked it, never by
    /// cwd (two panes may share one).
    #[serde(rename = "forkParentSessionId")]
    fork_parent_session_id: String,
    tempo: Option<String>,
    #[serde(rename = "inFlight")]
    in_flight: Option<InFlight>,
    #[serde(rename = "updatedAt")]
    updated_at: Option<String>,
    detail: Option<String>,
}

#[derive(Deserialize)]
struct InFlight {
    #[serde(default)]
    tasks: u32,
}

/// Every readable `jobs/<short>/state.json`, at most [`MAX_JOBS`].
fn read_jobs(home: &ClaudeHome) -> Vec<JobState> {
    let Ok(entries) = std::fs::read_dir(home.jobs_dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .take(MAX_JOBS)
        .filter_map(|e| read_capped(&e.path().join("state.json"), JOB_FILE_CAP))
        .filter_map(|body| serde_json::from_slice(&body).ok())
        .collect()
}

/// Claude's state for each `(pane, shell pid)` that runs a session, in
/// `panes` order; a pane without one is left out. Background jobs are
/// attached to the pane whose session forked them; a job whose parent is
/// in no pane is dropped.
pub fn tab_states(
    home: &ClaudeHome,
    table: &ProcessTable,
    panes: &[(PaneId, u32)],
) -> Vec<PaneClaudeState> {
    let sessions: Vec<(PaneId, PidSession)> = panes
        .iter()
        .filter_map(|&(pane, shell)| Some((pane, first_session(home, table, shell)?)))
        .collect();
    // No session in any pane: the jobs folder is not read.
    if sessions.is_empty() {
        return Vec::new();
    }
    let jobs = read_jobs(home);
    sessions
        .into_iter()
        .map(|(pane, session)| {
            let background = jobs
                .iter()
                .filter(|j| j.fork_parent_session_id == session.session_id)
                .map(|j| BackgroundJobState {
                    session_id: j.session_id.clone(),
                    tempo: j.tempo.clone(),
                    in_flight_tasks: j.in_flight.as_ref().map_or(0, |f| f.tasks),
                    updated_at: j.updated_at.clone(),
                    detail: j.detail.clone(),
                })
                .collect();
            PaneClaudeState {
                pane,
                session_id: session.session_id,
                status: session.status,
                waiting_for: session.waiting_for,
                status_updated_at_ms: session.status_updated_at_ms,
                cwd: session.cwd.map(PathBuf::from),
                background,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Branch origin
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct FirstLine {
    #[serde(rename = "forkedFrom")]
    forked_from: Option<ForkedFrom>,
}

#[derive(Deserialize)]
struct ForkedFrom {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
}

/// The session `session_id` was branched from: `forkedFrom.sessionId` on
/// the first line of `projects/*/<id>.jsonl`, reading at most 256 KiB.
/// `None` for an id that is not 1 to 64 chars of hex and `-`, a session
/// that is no branch, a first line longer than the cap, or a parent id of
/// another shape.
pub fn session_origin(home: &ClaudeHome, session_id: &str) -> Option<String> {
    if !is_session_token(session_id) {
        return None;
    }
    let name = format!("{session_id}.jsonl");
    let entries = std::fs::read_dir(home.projects_dir()).ok()?;
    for entry in entries.flatten().take(MAX_PROJECTS) {
        let path = entry.path().join(&name);
        let Some((file, _)) = open_regular(&path) else {
            continue;
        };
        let mut first = Vec::new();
        BufReader::new(file.take(ORIGIN_CAP))
            .read_until(b'\n', &mut first)
            .ok()?;
        let line: FirstLine = serde_json::from_slice(&first).ok()?;
        return line
            .forked_from?
            .session_id
            .filter(|parent| is_session_token(parent));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SESSION: &str = "6523937f-34ba-4eec-b5f8-615d4958802f";
    const PARENT: &str = "cec656bf-4b84-4a9f-aba5-91aa97dad6e1";

    /// A file swapped for a FIFO between a check and the open must not
    /// block the reader: the open does not wait for a writer and the type
    /// is checked on the file it opened. A swapper renames regular files
    /// and FIFOs over the path while a reader reads it; the reads all
    /// return within the deadline.
    #[test]
    fn a_fifo_swapped_in_never_blocks_the_reader() {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kimbo-probe-fifo-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        const SWAPS: usize = 600;
        let fifos: Vec<PathBuf> = (0..SWAPS).map(|i| dir.join(format!("f{i}"))).collect();
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .args(&fifos)
            .status()
            .unwrap();
        assert!(made.success());
        let target = dir.join("state.json");
        std::fs::write(&target, b"{}").unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swapper = {
            let (dir, target, stop) = (dir.clone(), target.clone(), stop.clone());
            std::thread::spawn(move || {
                for (i, fifo) in fifos.iter().enumerate() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let file = dir.join(format!("r{i}"));
                    std::fs::write(&file, b"{}").unwrap();
                    std::fs::rename(&file, &target).unwrap();
                    std::fs::rename(fifo, &target).unwrap();
                }
            })
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        {
            let (target, stop) = (target.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let _ = read_capped(&target, 1024);
                    let _ = read_stats(&target);
                }
                let _ = done_tx.send(());
            });
        }
        swapper.join().unwrap();
        stop.store(true, Ordering::SeqCst);
        let finished = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(finished, "a read blocked on a FIFO opened after the check");
    }

    /// A temp home holding a copy of `tests/fixtures/claude` as `.claude`,
    /// removed on drop. Never the user's home.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kimbo-next-probe-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude");
            copy_tree(&fixtures, &dir.join(".claude"));
            Home(dir)
        }

        fn claude(&self) -> ClaudeHome {
            ClaudeHome::new(&self.0)
        }

        fn put(&self, rel: &str, body: &[u8]) {
            let path = self.0.join(".claude").join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let path = entry.path();
            let dest = to.join(entry.file_name());
            if path.is_dir() {
                copy_tree(&path, &dest);
            } else {
                std::fs::copy(&path, &dest).unwrap();
            }
        }
    }

    /// 100 shell -> 200 node -> 300 claude; 110 shell -> 310 claude.
    fn table() -> ProcessTable {
        ProcessTable::parse(
            "    1     0 /sbin/launchd\n  100     1 -zsh\n  200   100 node /usr/local/bin/x\n  300   200 claude\n  110     1 -zsh\n  310   110 claude --resume x\n",
        )
    }

    #[test]
    fn status_reads_session_and_jsonl() {
        let home = Home::new();
        let status = status_for_root(&home.claude(), &table(), 100).expect("a status");
        assert_eq!(status.session_id, SESSION);
        assert_eq!(status.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(status.started_at_ms, 1_797_000_000_000);
        assert_eq!(status.input_tokens, 300);
        assert_eq!(status.output_tokens, 120);
        assert_eq!(status.message_count, 3);
        assert_eq!(status.tool_count, 2);
        assert_eq!(status.permission_mode.as_deref(), Some("acceptEdits"));
        // No Claude under pid 1's other branch... and none under an
        // unknown root.
        assert!(status_for_root(&home.claude(), &table(), 999).is_none());
    }

    #[test]
    fn session_id_that_escapes_is_ignored() {
        let home = Home::new();
        home.put(
            "sessions/300.json",
            br#"{"sessionId":"../../decoy","cwd":"/work/proj","startedAt":5}"#,
        );
        // Where projects/-work-proj/../../decoy.jsonl lands.
        home.put(
            "decoy.jsonl",
            br#"{"type":"assistant","message":{"model":"claude-decoy-model","usage":{"input_tokens":9,"output_tokens":9}}}"#,
        );
        let status = status_for_root(&home.claude(), &table(), 100).expect("a status");
        assert_eq!(status.session_id, "../../decoy");
        assert_eq!(status.model, None, "the decoy was read");
        assert_eq!(status.input_tokens, 0);
        assert_eq!(status.output_tokens, 0);
        assert_eq!(status.message_count, 0);
        assert_eq!(status.tool_count, 0);
    }

    /// A cwd of ".." would put the transcript next to the projects
    /// folder: nothing is read.
    #[test]
    fn cwd_that_escapes_is_ignored() {
        let home = Home::new();
        home.put(
            "sessions/300.json",
            format!(r#"{{"sessionId":"{SESSION}","cwd":".."}}"#).as_bytes(),
        );
        home.put(
            &format!("{SESSION}.jsonl"),
            br#"{"type":"assistant","message":{"model":"claude-decoy-model"}}"#,
        );
        let status = status_for_root(&home.claude(), &table(), 100).expect("a status");
        assert_eq!(status.model, None, "the decoy was read");
        assert_eq!(status.message_count, 0);
    }

    /// A line over the cap is skipped, the lines around it still count.
    #[test]
    fn overlong_lines_are_skipped() {
        let body = b"short\nthis line is too long\nok\ntail";
        let mut seen = Vec::new();
        for_each_line(&body[..], 1024, 8, |l| {
            seen.push(String::from_utf8(l.to_vec()).unwrap())
        });
        assert_eq!(seen, ["short", "ok", "tail"]);
        // The total cap ends the walk.
        let mut seen = Vec::new();
        for_each_line(&body[..], 6, 8, |l| seen.push(l.to_vec()));
        assert_eq!(seen, [b"short".to_vec()]);
    }

    /// A FIFO in place of a session file would block a reader forever: it
    /// is not opened.
    #[test]
    fn fifo_session_file_does_not_block() {
        let home = Home::new();
        let fifo = home.0.join(".claude/sessions/300.json");
        std::fs::remove_file(&fifo).unwrap();
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let claude = home.claude();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(status_for_root(&claude, &table(), 100).is_none());
        });
        let none = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the probe returned");
        assert!(none, "a FIFO is not a session");
    }

    #[test]
    fn oversized_session_file_is_not_read() {
        let home = Home::new();
        let mut body = format!(r#"{{"sessionId":"{SESSION}","cwd":"/work/proj","pad":""#);
        body.push_str(&"x".repeat(SESSION_FILE_CAP as usize));
        body.push_str("\"}");
        home.put("sessions/300.json", body.as_bytes());
        assert!(status_for_root(&home.claude(), &table(), 100).is_none());
    }

    #[test]
    fn tab_states_attach_background_jobs() {
        let home = Home::new();
        let states = tab_states(
            &home.claude(),
            &table(),
            &[(PaneId(1), 100), (PaneId(2), 110), (PaneId(3), 999)],
        );
        assert_eq!(states.len(), 2, "pane 3 has no Claude: {states:?}");
        let one = &states[0];
        assert_eq!(one.pane, PaneId(1));
        assert_eq!(one.session_id, SESSION);
        assert_eq!(one.status.as_deref(), Some("busy"));
        assert_eq!(one.status_updated_at_ms, Some(1_797_000_001_000));
        assert_eq!(one.background.len(), 1, "{:?}", one.background);
        let job = &one.background[0];
        assert_eq!(job.session_id, "aaaaaaaa-0000-4000-8000-000000000001");
        assert_eq!(job.tempo.as_deref(), Some("active"));
        assert_eq!(job.in_flight_tasks, 2);
        assert_eq!(job.updated_at.as_deref(), Some("2026-12-15T10:00:00Z"));
        assert_eq!(job.detail.as_deref(), Some("running tests"));
        // The pane not touched by any job.
        let two = &states[1];
        assert_eq!(two.pane, PaneId(2));
        assert_eq!(two.session_id, "11111111-2222-4333-8444-555555555555");
        assert_eq!(two.status.as_deref(), Some("waiting"));
        assert_eq!(two.waiting_for.as_deref(), Some("input needed"));
        assert!(two.background.is_empty(), "{:?}", two.background);
    }

    #[test]
    fn origin_reads_forked_from() {
        let home = Home::new();
        assert_eq!(
            session_origin(&home.claude(), SESSION).as_deref(),
            Some(PARENT)
        );
        assert_eq!(session_origin(&home.claude(), "../x"), None);
        assert_eq!(session_origin(&home.claude(), ""), None);
        assert_eq!(session_origin(&home.claude(), &"a".repeat(65)), None);
        // An ordinary session: no forkedFrom.
        let plain = "22222222-0000-4000-8000-000000000002";
        home.put(
            &format!("projects/-work-proj/{plain}.jsonl"),
            br#"{"type":"summary","sessionId":"x"}"#,
        );
        assert_eq!(session_origin(&home.claude(), plain), None);
        // A first line of 300 KiB that does name a parent at its end:
        // reading past 256 KiB would find it.
        let long = "33333333-0000-4000-8000-000000000003";
        let mut line = String::from(r#"{"pad":""#);
        line.push_str(&"x".repeat(300 * 1024));
        line.push_str(&format!(r#"","forkedFrom":{{"sessionId":"{PARENT}"}}}}"#));
        line.push('\n');
        home.put(
            &format!("projects/-work-proj/{long}.jsonl"),
            line.as_bytes(),
        );
        assert_eq!(session_origin(&home.claude(), long), None);
    }

    #[test]
    fn process_table_parses_today_shapes() {
        // Direct children.
        let t =
            ProcessTable::parse("1 0 init\n100 1 zsh\n200 1 other\n101 100 claude --resume aaa\n");
        assert_eq!(t.descendants(100), vec![(101, "claude --resume aaa")]);
        // Transitive.
        let t = ProcessTable::parse(
            "1 0 init\n500 1 zsh\n501 500 claude\n502 501 node\n503 502 worker --thing\n600 1 unrelated\n",
        );
        let pids: Vec<u32> = t.descendants(500).into_iter().map(|(p, _)| p).collect();
        assert_eq!(pids, vec![501, 502, 503]);
        // No match.
        let t = ProcessTable::parse("1 0 init\n2 1 a\n3 2 b\n");
        assert!(t.descendants(9999).is_empty());
        // macOS right-aligns the numbers.
        let t = ProcessTable::parse(
            "    1     0 init\n  100     1 zsh\n  101   100 claude --resume xyz\n",
        );
        assert_eq!(t.descendants(100), vec![(101, "claude --resume xyz")]);
        // Garbage lines are skipped.
        let t = ProcessTable::parse(
            "not a number here\n1 0 init\n100 1 zsh\njunk junk\n101 100 claude\n",
        );
        let pids: Vec<u32> = t.descendants(1).into_iter().map(|(p, _)| p).collect();
        assert_eq!(pids, vec![100, 101]);
        // Tree order: a child's subtree before its next sibling.
        let t = ProcessTable::parse("10 1 a\n11 10 a1\n20 1 b\n12 11 a2\n");
        let pids: Vec<u32> = t.descendants(1).into_iter().map(|(p, _)| p).collect();
        assert_eq!(pids, vec![10, 11, 12, 20]);
        // pid 0 is its own parent on macOS: no endless walk.
        let t = ProcessTable::parse("0 0 kernel_task\n1 0 launchd\n");
        let pids: Vec<u32> = t.descendants(0).into_iter().map(|(p, _)| p).collect();
        assert_eq!(pids, vec![1]);
    }

    /// A real process tree, killed with its process group on drop:
    /// `sh` -> (`sleep`, `sh` -> `sleep`).
    struct Tree(std::process::Child);

    impl Tree {
        fn spawn() -> Self {
            use std::os::unix::process::CommandExt as _;
            let child = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("/bin/sleep 60 & /bin/sh -c '/bin/sleep 60; :' & wait")
                .process_group(0)
                .spawn()
                .unwrap();
            Tree(child)
        }

        fn pid(&self) -> u32 {
            self.0.id()
        }

        /// Waits until the walk sees all three descendants.
        fn settled(&self) -> Vec<u32> {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let pids = descendant_pids(&[self.pid()], self.pid());
                if pids.len() == 3 || std::time::Instant::now() > deadline {
                    return pids;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn kill(&mut self) {
            // SAFETY: plain kill(2) of the group this test spawned.
            unsafe { libc::kill(-(self.pid() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            self.kill();
        }
    }

    fn descendant_pids(roots: &[u32], root: u32) -> Vec<u32> {
        read_descendant_table(roots)
            .descendants(root)
            .into_iter()
            .map(|(p, _)| p)
            .collect()
    }

    /// The kernel walk finds a pane's whole tree, children and
    /// grandchildren, in the order a full `ps` table gives them, and
    /// nothing once the tree is gone.
    #[test]
    fn descendant_walk_finds_the_tree_like_ps() {
        let mut tree = Tree::spawn();
        let pids = tree.settled();
        assert_eq!(pids.len(), 3, "sleep, sh and its sleep: {pids:?}");
        let ps = read_process_table(PROBE_BUDGET * 4).expect("ps answered");
        let from_ps: Vec<u32> = ps
            .descendants(tree.pid())
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(pids, from_ps, "same processes, same order as ps");
        tree.kill();
        assert!(descendant_pids(&[tree.pid()], tree.pid()).is_empty());
    }

    /// Only the roots' own trees are listed: not this test process, not a
    /// tree under another root, not the rest of the machine.
    #[test]
    fn descendant_table_lists_only_the_roots_trees() {
        let a = Tree::spawn();
        let b = Tree::spawn();
        let in_a = a.settled();
        let in_b = b.settled();
        let table = read_descendant_table(&[a.pid()]);
        let listed: HashSet<u32> = table.0.iter().map(|(p, _, _)| *p).collect();
        assert_eq!(listed, in_a.iter().copied().collect(), "{table:?}");
        assert!(in_b.iter().all(|p| !listed.contains(p)));
        assert!(!listed.contains(&std::process::id()));
        // Both roots: both trees, each under its own root.
        let both = read_descendant_table(&[a.pid(), b.pid()]);
        let pids =
            |root| -> Vec<u32> { both.descendants(root).into_iter().map(|(p, _)| p).collect() };
        assert_eq!(pids(a.pid()), in_a);
        assert_eq!(pids(b.pid()), in_b);
        // A root that is gone, or never was: nothing.
        assert!(read_descendant_table(&[u32::MAX]).0.is_empty());
    }

    /// Claude is found under a pane through the kernel walk: a session
    /// file for a grandchild of the pane's shell makes it the pane's
    /// session, and once the tree is gone the pane has none.
    #[test]
    fn session_found_through_the_walk_and_lost_with_the_tree() {
        let home = Home::new();
        let mut tree = Tree::spawn();
        let pids = tree.settled();
        let grandchild = *pids.last().unwrap();
        home.put(
            &format!("sessions/{grandchild}.json"),
            format!(r#"{{"sessionId":"{SESSION}","cwd":"/work/proj","startedAt":5}}"#).as_bytes(),
        );
        let roots = [tree.pid()];
        let table = read_descendant_table(&roots);
        let (status, _) = status_with_cwd(&home.claude(), &table, tree.pid()).expect("found");
        assert_eq!(status.session_id, SESSION);
        let states = tab_states(&home.claude(), &table, &[(PaneId(7), tree.pid())]);
        assert_eq!(states.len(), 1);
        tree.kill();
        let table = read_descendant_table(&roots);
        assert!(status_with_cwd(&home.claude(), &table, tree.pid()).is_none());
        assert!(tab_states(&home.claude(), &table, &[(PaneId(7), tree.pid())]).is_empty());
    }

    #[test]
    fn real_process_table_has_this_process() {
        let table = read_process_table(PROBE_BUDGET * 4).expect("ps answered");
        let me = std::process::id();
        assert!(
            table.0.iter().any(|(pid, _, _)| *pid == me),
            "this test process is in the table"
        );
    }
}
