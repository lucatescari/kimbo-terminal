//! Closed tabs a window can reopen (⌘⇧T, File > Reopen Closed Tab), as
//! today's app keeps them: per window, in memory only, never written.
//!
//! A user close takes the tab off the tab row at once; its panes go to a
//! capture ([`capture_leaves`]) on the background executor that serialises
//! each pane's scrollback and asks whether Claude runs in it, then the
//! panes are dropped (their shells end) and the entry is pushed. The
//! scrollback lives only in the entry, so session GC never sees it, and it
//! goes with the entry: when it is reopened, pushed past the cap, or the
//! window goes.

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::ansi::MAX_PANE_BYTES;
use super::book::{serialise_locked, MAX_SESSION_BYTES};
use super::ShapeNode;
use crate::pane::PaneHandle;

/// The most closed tabs a window keeps (today's value).
pub const MAX_CLOSED: usize = 10;

/// How long the Claude probe may take for the whole tab.
pub const CLAUDE_PROBE_BUDGET: Duration = Duration::from_millis(300);

/// The most scrollback one closed tab keeps, all its panes together; also
/// the most the whole stack keeps (the oldest entries go first).
pub const MAX_CLOSED_BYTES: usize = MAX_SESSION_BYTES;

/// Written under a reopened pane's scrollback (today's bytes).
pub const REOPENED_SEPARATOR: &str =
    "\r\n\x1b[38;5;245m─── reopened from closed tab ───\x1b[0m\r\n";

/// One pane of a closed tab, in leaf order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClosedLeaf {
    pub cwd: Option<PathBuf>,
    pub scrollback: Vec<u8>,
    pub claude_resume: Option<String>,
}

/// A closed tab: its split tree (scrollback names `None`; the bytes are in
/// `leaves`), labels and where it was.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub shape: ShapeNode,
    pub leaves: Vec<ClosedLeaf>,
    pub name: Option<String>,
    pub user_name: Option<String>,
    pub title_override: Option<String>,
    pub original_index: usize,
    pub focused_leaf: usize,
}

impl ClosedTab {
    fn bytes(&self) -> usize {
        self.leaves.iter().map(|l| l.scrollback.len()).sum()
    }
}

/// One window's closed tabs, newest last, the captures still running and
/// the reopens waiting for them.
#[derive(Default)]
pub struct ClosedTabs {
    /// (capture order, entry), in capture order.
    entries: VecDeque<(u64, ClosedTab)>,
    next_seq: u64,
    /// The captures still running, by capture order.
    pending: BTreeSet<u64>,
    /// Reopens asked for, oldest first: each takes the newest entry among
    /// the captures begun before it was asked, once those have ended.
    reopens: VecDeque<u64>,
}

impl ClosedTabs {
    /// A capture starts: its place in the stack (by close order, whatever
    /// order the captures end in).
    pub fn begin(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.pending.insert(seq);
        seq
    }

    /// The capture `seq` ended: its entry goes in by close order; past
    /// [`MAX_CLOSED`] entries or [`MAX_CLOSED_BYTES`] the oldest go.
    pub fn finish(&mut self, seq: u64, tab: ClosedTab) {
        self.pending.remove(&seq);
        let at = self
            .entries
            .iter()
            .position(|(s, _)| *s > seq)
            .unwrap_or(self.entries.len());
        self.entries.insert(at, (seq, tab));
        while self.entries.len() > MAX_CLOSED
            || (self.entries.len() > 1 && self.bytes() > MAX_CLOSED_BYTES)
        {
            self.entries.pop_front();
        }
    }

    /// The capture `seq` ended without an entry (its window went).
    pub fn abandon(&mut self, seq: u64) {
        self.pending.remove(&seq);
    }

    /// Takes the newest entry.
    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.entries.pop_back().map(|(_, tab)| tab)
    }

    /// ⌘⇧T: asks for a reopen, served by [`Self::next_reopen`] once the
    /// captures begun before now have ended (a tab closed a moment ago
    /// comes back, not the one before it). False, and nothing asked, when
    /// every entry and running capture is already asked for.
    pub fn request_reopen(&mut self) -> bool {
        if self.reopens.len() >= self.entries.len() + self.pending.len() {
            return false;
        }
        self.reopens.push_back(self.next_seq);
        true
    }

    /// The entry the oldest waiting reopen takes, if its captures have all
    /// ended. A reopen with nothing left to take is dropped.
    pub fn next_reopen(&mut self) -> Option<ClosedTab> {
        while let Some(&upto) = self.reopens.front() {
            if self.pending.range(..upto).next().is_some() {
                return None;
            }
            self.reopens.pop_front();
            if let Some(at) = self.entries.iter().rposition(|(s, _)| *s < upto) {
                return self.entries.remove(at).map(|(_, tab)| tab);
            }
        }
        None
    }

    /// Puts back an entry [`Self::pop`] gave (its reopen failed).
    pub fn push_back(&mut self, tab: ClosedTab) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back((seq, tab));
        while self.entries.len() > MAX_CLOSED {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Captures still running.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    fn bytes(&self) -> usize {
        self.entries.iter().map(|(_, t)| t.bytes()).sum()
    }
}

/// One pane to capture: a handle on its engine, its shell's pid and its
/// folder.
pub struct CaptureSource {
    pub handle: PaneHandle,
    pub pid: u32,
    pub cwd: Option<PathBuf>,
}

/// Asks whether Claude runs under a shell (pid, folder).
pub type ClaudeProbe = fn(u32, Option<&str>) -> Option<String>;

/// The app's probe: `kimbo_terminal::claude_session`.
pub fn probe_claude(pid: u32, cwd: Option<&str>) -> Option<String> {
    kimbo_terminal::claude_session::probe_claude_session_for_pid(pid, cwd)
}

/// Captures a closing tab's panes (blocking; run it off the UI thread):
/// each pane's scrollback, at most [`MAX_PANE_BYTES`] and
/// [`MAX_CLOSED_BYTES`] for the tab, and the Claude session running in
/// it. The probes run at once on their own threads; whatever has not
/// answered within `budget` counts as no Claude (a late probe's thread
/// ends by itself, the probe has its own deadline). The handles are
/// dropped on return.
pub fn capture_leaves(
    sources: Vec<CaptureSource>,
    budget: Duration,
    probe: ClaudeProbe,
) -> Vec<ClosedLeaf> {
    let deadline = Instant::now() + budget;
    let (tx, rx) = mpsc::channel();
    for (i, source) in sources.iter().enumerate() {
        let tx = tx.clone();
        let (pid, cwd) = (source.pid, source.cwd.clone());
        let spawned = std::thread::Builder::new()
            .name("kimbo-claude-probe".into())
            .spawn(move || {
                let cwd = cwd.map(|c| c.display().to_string());
                let _ = tx.send((i, probe(pid, cwd.as_deref())));
            });
        if let Err(error) = spawned {
            log::warn!("claude probe not started: {error}");
        }
    }
    drop(tx);
    let mut left = MAX_CLOSED_BYTES;
    let mut leaves: Vec<ClosedLeaf> = sources
        .iter()
        .map(|source| {
            let scrollback = if left == 0 {
                Vec::new()
            } else {
                serialise_locked(&source.handle, MAX_PANE_BYTES.min(left))
            };
            left = left.saturating_sub(scrollback.len());
            ClosedLeaf {
                cwd: source.cwd.clone(),
                scrollback,
                claude_resume: None,
            }
        })
        .collect();
    drop(sources);
    let mut answered = 0;
    while answered < leaves.len() {
        let Some(wait) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match rx.recv_timeout(wait) {
            Ok((i, uuid)) => {
                answered += 1;
                if let Some(leaf) = leaves.get_mut(i) {
                    leaf.claude_resume = uuid;
                }
            }
            Err(_) => break,
        }
    }
    leaves
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(marker: u8, bytes: usize) -> ClosedTab {
        ClosedTab {
            shape: ShapeNode::Leaf {
                cwd: None,
                scrollback: None,
            },
            leaves: vec![ClosedLeaf {
                cwd: None,
                scrollback: vec![marker; bytes],
                claude_resume: None,
            }],
            name: None,
            user_name: None,
            title_override: None,
            original_index: 0,
            focused_leaf: 0,
        }
    }

    fn marker(t: &ClosedTab) -> u8 {
        t.leaves[0].scrollback[0]
    }

    #[test]
    fn entries_go_in_close_order_whatever_order_captures_end() {
        let mut s = ClosedTabs::default();
        let (a, b) = (s.begin(), s.begin());
        assert_eq!(s.pending(), 2);
        s.finish(b, tab(2, 1));
        s.finish(a, tab(1, 1));
        assert_eq!(s.pending(), 0);
        assert_eq!(s.pop().map(|t| marker(&t)), Some(2));
        assert_eq!(s.pop().map(|t| marker(&t)), Some(1));
        assert!(s.pop().is_none());
    }

    #[test]
    fn reopen_waits_for_the_captures_begun_before_it() {
        let mut s = ClosedTabs::default();
        let b = s.begin();
        s.finish(b, tab(1, 1));
        let c = s.begin();
        assert!(s.request_reopen());
        assert!(s.next_reopen().is_none(), "c is still captured");
        // A tab closed after the press is not what the press asked for.
        let d = s.begin();
        s.finish(c, tab(2, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(2));
        assert!(s.request_reopen());
        assert!(s.next_reopen().is_none(), "d is still captured");
        s.finish(d, tab(3, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(3));
        assert!(s.request_reopen());
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(1));
        assert!(!s.request_reopen(), "nothing left to ask for");
    }

    #[test]
    fn queued_reopens_come_back_newest_first_bounded_by_the_stack() {
        let mut s = ClosedTabs::default();
        let (a, b) = (s.begin(), s.begin());
        assert!(s.request_reopen());
        assert!(s.request_reopen());
        assert!(!s.request_reopen(), "two captures, two reopens");
        s.finish(b, tab(2, 1));
        assert!(s.next_reopen().is_none(), "a is still captured");
        s.finish(a, tab(1, 1));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(2));
        assert_eq!(s.next_reopen().map(|t| marker(&t)), Some(1));
        assert!(s.next_reopen().is_none());
    }

    #[test]
    fn stack_drops_the_oldest_past_ten() {
        let mut s = ClosedTabs::default();
        for k in 1..=12u8 {
            let seq = s.begin();
            s.finish(seq, tab(k, 1));
        }
        assert_eq!(s.len(), MAX_CLOSED);
        let order: Vec<u8> = std::iter::from_fn(|| s.pop()).map(|t| marker(&t)).collect();
        assert_eq!(order, (3..=12).rev().collect::<Vec<u8>>());
    }

    #[test]
    fn stack_keeps_at_most_max_closed_bytes() {
        let mut s = ClosedTabs::default();
        let big = MAX_CLOSED_BYTES / 2 + 1;
        for k in 1..=3u8 {
            let seq = s.begin();
            s.finish(seq, tab(k, big));
        }
        assert_eq!(s.len(), 1, "two halves and a bit do not fit");
        assert_eq!(s.pop().map(|t| marker(&t)), Some(3));
    }

    fn slow_probe(_: u32, _: Option<&str>) -> Option<String> {
        std::thread::sleep(Duration::from_secs(2));
        Some("late".into())
    }

    fn fast_probe(pid: u32, _: Option<&str>) -> Option<String> {
        Some(format!("id-{pid}"))
    }

    /// A real pane (an idle `/bin/sh`) whose engine holds `text`.
    fn pane_with(dir: &std::path::Path, text: &str) -> crate::pane::Pane {
        use crate::engine::EngineKind;
        let opts = crate::pane::PaneOptions {
            shell: Some("/bin/sh".into()),
            env: vec![
                ("ENV".into(), String::new()),
                ("HOME".into(), dir.display().to_string()),
            ],
            ..Default::default()
        };
        let pane = crate::pane::Pane::spawn(opts.create_engine(EngineKind::from_env()), opts)
            .expect("the shell starts");
        pane.engine().feed(format!("{text}\r\n").as_bytes());
        pane
    }

    fn sources(panes: &[crate::pane::Pane], dir: &std::path::Path) -> Vec<CaptureSource> {
        panes
            .iter()
            .map(|p| CaptureSource {
                handle: p.handle(),
                pid: p.pid(),
                cwd: Some(dir.to_path_buf()),
            })
            .collect()
    }

    /// Two real panes: each leaf gets its own pane's text and probe
    /// answer; a probe that answers after the budget is not waited for
    /// and counts as no Claude.
    #[test]
    fn capture_reads_each_pane_and_keeps_to_the_probe_budget() {
        let dir =
            std::env::temp_dir().join(format!("kimbo-next-closed-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let panes = vec![pane_with(&dir, "pane-one"), pane_with(&dir, "pane-two")];

        let leaves = capture_leaves(sources(&panes, &dir), CLAUDE_PROBE_BUDGET, fast_probe);
        assert_eq!(leaves.len(), 2);
        for (leaf, (pane, text)) in leaves
            .iter()
            .zip(panes.iter().zip(["pane-one", "pane-two"]))
        {
            let bytes = String::from_utf8_lossy(&leaf.scrollback);
            assert!(bytes.contains(text), "{bytes:?}");
            assert_eq!(leaf.claude_resume, Some(format!("id-{}", pane.pid())));
            assert_eq!(leaf.cwd.as_deref(), Some(dir.as_path()));
        }
        assert!(!String::from_utf8_lossy(&leaves[0].scrollback).contains("pane-two"));

        let started = Instant::now();
        let leaves = capture_leaves(sources(&panes, &dir), CLAUDE_PROBE_BUDGET, slow_probe);
        let took = started.elapsed();
        assert!(took < Duration::from_millis(1000), "took {took:?}");
        assert!(leaves.iter().all(|l| l.claude_resume.is_none()));
        assert!(String::from_utf8_lossy(&leaves[1].scrollback).contains("pane-two"));
        drop(panes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
