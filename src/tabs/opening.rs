//! Opening tabs and splitting panes: spawning the shells and putting their
//! views in place.

use super::resuming::saved_session;
use super::Tabs;
use super::{Tab, TabsHost};
use crate::claude::resume::resume_command;
use crate::look::{self, Look};
use crate::pane::Pane;
use crate::panes::{predicted_grid, PaneGroup, PaneId, PaneSlot, SplitDirection, SplitId};
use crate::term_view::{spawn_pane_preloaded, spawn_pane_with, TerminalView};
use gpui::prelude::*;
use gpui::{Context, Window};
use kimbo_claude::SessionId;
use kimbo_config::look::TerminalFont;
use kimbo_core::saved_run::SavedRun;
use kimbo_core::workspace::TabId;
use std::path::PathBuf;

/// A tab built by [`Tabs::build_tab`], not yet in the row, and its panes
/// in leaf order.
pub(super) struct BuiltTab {
    pub(super) tab: Tab,
    pub(super) ids: Vec<PaneId>,
}

/// How a pane of a tab built by [`Tabs::build_tab`] starts.
pub(super) struct LeafStart {
    pub(super) dir: Option<PathBuf>,
    /// What its engine is fed first.
    pub(super) preload: Option<Vec<u8>>,
    /// The session Claude continues in it at once.
    pub(super) claude: Option<SessionId>,
}

/// The last path component of the shell (`/bin/zsh` is `zsh`), from
/// `$SHELL` when the launch names none.
pub(super) fn shell_name(shell: Option<&str>) -> String {
    let shell = shell
        .map(str::to_owned)
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/zsh".into());
    std::path::Path::new(&shell)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(shell)
}

impl Tabs {
    /// Opens a tab after the others, in front, running the window's
    /// [`crate::TerminalLaunch`], coloured by `look`. On error (the shell
    /// could not start) nothing changes.
    pub fn new_tab<H: TabsHost>(
        &mut self,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<()> {
        self.new_tab_at(None, look, window, cx)
    }

    /// [`Tabs::new_tab`] in `cwd` (`None`: the launch's default folder).
    pub fn new_tab_at<H: TabsHost>(
        &mut self,
        cwd: Option<PathBuf>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<()> {
        self.new_tab_with_command(cwd, None, look, window, cx)
    }

    /// [`Tabs::new_tab_at`], its shell running `command` first (a Claude
    /// fork's `claude agents`, say).
    pub fn new_tab_with_command<H: TabsHost>(
        &mut self,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<()> {
        let (pane, font, shell) = spawn_pane_with(window, look, cx, cwd.clone(), None, command)?;
        self.shell_name = shell_name(shell.as_deref());
        let id = self.tabs.new_id();
        let pane_id = PaneId::next();
        let shell = self.shell_name.clone();
        let slot = Self::make_slot(id, pane_id, pane, shell, &font, look, window, cx);
        let tab = Tab {
            id,
            panes: PaneGroup::new(pane_id, slot),
            title: None,
            opened_in: cwd,
            user_name: None,
            title_override: None,
            badge: None,
            bell_panes: Vec::new(),
            rest: super::Rest::default(),
            reader: None,
            hibernate_took: None,
        };
        self.place(tab, self.tabs.len(), window, cx);
        Ok(())
    }

    /// Opens a tab in front from a saved `entry`: its split tree with the
    /// saved directions and ratios, each leaf's shell in its saved folder
    /// ([`leaf_dir`]: missing or not a folder gives `home`), fed its saved
    /// scrollback from own `sessions/` ([`scrollback_file::read_within`], which
    /// checks size and CRC; a missing or damaged file gives a pane without
    /// it) then the restored separator ([`replay_bytes`]). The saved
    /// focused leaf is focused, and the tab keeps its user name, title
    /// override and saved name. Returns, per leaf whose file was read, the
    /// pane and that file's name and raw length (the session saver keeps
    /// naming it until the pane's next save). `budget` is the scrollback
    /// still allowed at this launch: each file read takes its length off,
    /// and a file that would pass it is not replayed, so a session that
    /// names many large files cannot hold the launch up. On error (a
    /// shell that does not start) nothing is added; the panes started so
    /// far end. `panes_left` is the panes this launch may still spawn
    /// ([`crate::session::restore::MAX_RESTORED_PANES`] in all): the tree
    /// keeps only its first `panes_left` leaves ([`keep_leaves`]), which
    /// are taken off it; with none left it is an error and nothing spawns.
    /// `starts_left` is how many saved Claude sessions may still start by
    /// themselves; the others wait for the user.
    #[expect(
        clippy::too_many_arguments,
        reason = "a restored tab is built from its session entry, budgets, look and window context"
    )]
    pub fn restore_tab<H: TabsHost>(
        &mut self,
        entry: &crate::session::TabEntry,
        data: &crate::data::DataPaths,
        home: Option<&std::path::Path>,
        budget: &mut usize,
        panes_left: &mut usize,
        starts_left: &mut usize,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<Vec<(PaneId, String, usize)>> {
        use crate::session::restore::{
            keep_leaves, leaf_dir, note_pane_cap, replay_bytes, RESTORED_SEPARATOR,
        };
        use crate::session::scrollback_file;
        use crate::session::ShapeNode;
        let saved_leaves = entry.tree.leaves().len();
        let Some(shape) = keep_leaves(&entry.tree, panes_left) else {
            note_pane_cap();
            anyhow::bail!("no pane left under the launch's pane cap");
        };
        if shape.leaves().len() < saved_leaves {
            note_pane_cap();
        }
        // The header's raw length is checked against the budget before
        // each file is read and decoded.
        let mut leaves = Vec::new();
        let mut files = Vec::new();
        for leaf in shape.leaves() {
            let ShapeNode::Leaf {
                cwd,
                scrollback,
                claude,
            } = leaf
            else {
                continue;
            };
            let raw = scrollback
                .as_deref()
                .filter(|_| *budget > 0)
                .and_then(|name| scrollback_file::read_within(data, name, *budget))
                .filter(|raw| raw.len() <= *budget);
            if let Some(raw) = &raw {
                *budget -= raw.len();
            }
            files.push(scrollback.clone().zip(raw.as_ref().map(Vec::len)));
            let starts = saved_session(leaf).filter(|_| *starts_left > 0);
            if starts.is_some() {
                *starts_left -= 1;
            }
            leaves.push(LeafStart {
                dir: leaf_dir(cwd.as_deref(), home),
                preload: replay_bytes(raw, RESTORED_SEPARATOR, claude.as_deref()),
                claude: starts,
            });
        }
        let mut built = self.build_tab(
            &shape,
            leaves,
            entry.focused_leaf,
            entry.name.clone(),
            entry.user_name.clone(),
            entry.title_override.clone(),
            look,
            window,
            cx,
        )?;
        built.note_sessions(&shape);
        let adopted = built
            .ids
            .iter()
            .zip(files)
            .filter_map(|(id, file)| file.map(|(name, len)| (*id, name, len)))
            .collect();
        let at = self.tabs.len();
        self.place(built.tab, at, window, cx);
        Ok(adopted)
    }

    /// Reopens `closed` at `min(index, len)`, in front: its split tree
    /// with the saved ratios, each leaf's shell in its folder ([`leaf_dir`]:
    /// gone gives `home`), fed its scrollback through the same safe path a
    /// restore takes ([`replay_bytes`] with the reopened separator and the
    /// Claude resume hint). The focused leaf is focused and the names come
    /// back. On error (a shell that does not start) nothing is added.
    pub fn insert_tab_at<H: TabsHost>(
        &mut self,
        closed: &crate::session::closed::ClosedTab,
        index: usize,
        home: Option<&std::path::Path>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<()> {
        use crate::session::closed::REOPENED_SEPARATOR;
        use crate::session::restore::{leaf_dir, replay_bytes};
        let leaves = closed
            .leaves
            .iter()
            .map(|leaf| {
                let cwd = leaf.cwd.as_ref().map(|c| c.display().to_string());
                LeafStart {
                    dir: leaf_dir(cwd.as_deref(), home),
                    preload: replay_bytes(
                        Some(leaf.scrollback.clone()),
                        REOPENED_SEPARATOR,
                        leaf.claude_resume.as_deref(),
                    ),
                    claude: None,
                }
            })
            .collect();
        let mut built = self.build_tab(
            &closed.shape,
            leaves,
            closed.focused_leaf,
            closed.name.clone(),
            closed.user_name.clone(),
            closed.title_override.clone(),
            look,
            window,
            cx,
        )?;
        built.note_sessions(&closed.shape);
        let at = index.min(self.tabs.len());
        self.place(built.tab, at, window, cx);
        Ok(())
    }

    /// A tab built from `shape`, one pane per leaf, in leaf order. Not yet in the
    /// row ([`Self::place`]). On error the panes started so far end.
    #[expect(
        clippy::too_many_arguments,
        reason = "a tab is built from its saved shape, leaves, names and window context"
    )]
    pub(super) fn build_tab<H: TabsHost>(
        &mut self,
        shape: &crate::session::ShapeNode,
        leaves: Vec<LeafStart>,
        focused_leaf: usize,
        name: Option<String>,
        user_name: Option<String>,
        title_override: Option<String>,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<BuiltTab> {
        anyhow::ensure!(
            leaves.len() == shape.leaves().len(),
            "one pane per leaf of the tree"
        );
        let id = self.tabs.new_id();
        let mut spawned = Vec::new();
        let mut first_dir = None;
        let mut shell_label = None;
        for (i, leaf) in leaves.into_iter().enumerate() {
            let LeafStart {
                dir,
                preload,
                claude,
            } = leaf;
            if i == 0 {
                first_dir = dir.clone();
            }
            let command = claude.as_ref().map(resume_command);
            let (pane, font, shell) =
                spawn_pane_preloaded(window, look, cx, dir.clone(), None, preload, command)?;
            let pane_id = PaneId::next();
            let label = shell_name(shell.as_deref());
            shell_label.get_or_insert(label.clone());
            spawned.push((pane_id, pane, font, label, dir, claude));
        }
        anyhow::ensure!(!spawned.is_empty(), "the tab has no pane");
        let ids: Vec<PaneId> = spawned.iter().map(|(id, ..)| *id).collect();
        let focused = ids[focused_leaf.min(ids.len() - 1)];
        let focused_dir = spawned
            .iter()
            .find(|(pid, ..)| *pid == focused)
            .and_then(|(.., dir, _)| dir.clone());
        let mut slots = std::collections::HashMap::new();
        for (pane_id, pane, font, label, _, claude) in spawned {
            let mut slot = Self::make_slot(id, pane_id, pane, label, &font, look, window, cx);
            slot.resume = claude.map(|session| SavedRun::offered(session).started());
            slots.insert(pane_id, slot);
        }
        let mut next = ids.iter().copied();
        let tree =
            crate::panes::PaneTree::from_shape(shape, |_| next.next().expect("one pane per leaf"));
        if let Some(label) = shell_label {
            self.shell_name = label;
        }
        // The saved name labels the tab until a program sets a title,
        // unless it is just the focused folder's name (which the label
        // follows by itself as the shell moves).
        let folder = focused_dir
            .as_ref()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let title =
            name.filter(|n| !n.is_empty() && Some(n) != folder.as_ref() && *n != self.shell_name);
        Ok(BuiltTab {
            tab: Tab {
                id,
                panes: PaneGroup::restored(tree, slots, focused),
                title,
                opened_in: first_dir,
                user_name,
                title_override,
                badge: None,
                bell_panes: Vec::new(),
                rest: super::Rest::default(),
                reader: None,
                hibernate_took: None,
            },
            ids,
        })
    }

    /// Puts a built tab at `at` (at most the end) and brings it to front.
    pub(super) fn place<H: TabsHost>(
        &mut self,
        tab: Tab,
        at: usize,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let at = self.tabs.insert(at, tab);
        self.dim_unfocused(at, cx);
        self.activate(at, window, cx);
    }

    /// The view and head data for a pane just spawned as `pane_id` in tab
    /// `tab`, running `shell` (its basename), subscribed to its events.
    #[expect(
        clippy::too_many_arguments,
        reason = "a pane slot is built from its ids, pane, shell, font, look and window context"
    )]
    pub(super) fn make_slot<H: TabsHost>(
        tab: TabId,
        pane_id: PaneId,
        pane: Pane,
        shell: String,
        font: &TerminalFont,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> PaneSlot {
        let pid = pane.pid();
        // The launch folder at once; the poll
        // follows later changes.
        let start_cwd = pane.start_cwd();
        let link_cwd = start_cwd.clone();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(pane, look, font, window, cx);
            view.set_link_cwd(link_cwd);
            view
        });
        let events = cx.subscribe_in(&view, window, move |this, view, event, window, cx| {
            let window_active = window.is_window_active();
            this.tabs_mut()
                .on_terminal_event(tab, pane_id, event, window_active, cx);
            this.on_pane_event(pane_id, view, event, window, cx);
        });
        PaneSlot {
            view,
            shell,
            pid,
            osc7: None,
            polled: start_cwd,
            badge: None,
            command_running: false,
            unseen: Default::default(),
            resume: None,
            flash: None,
            _events: events,
        }
    }

    /// Splits the focused pane of the tab in front in `direction`: it keeps
    /// the first half, a new pane (its own shell, started in the focused
    /// pane's folder at the grid its half will hold) takes the second and
    /// the focus. On error (no tab, or the shell could not start) nothing
    /// changes.
    pub fn split_active<H: TabsHost>(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<PaneId> {
        let ix = self.tabs.active();
        let tab = self
            .tabs
            .get(ix)
            .ok_or_else(|| anyhow::anyhow!("no tab to split"))?;
        let target = tab.panes.active();
        let cwd = tab.panes.cwd(target, cx);
        let new = self.split_pane(ix, target, direction, cwd, None, window, cx)?;
        self.tabs[ix].focus(new);
        self.dim_unfocused(ix, cx);
        self.focus_active(window, cx);
        cx.notify();
        Ok(new)
    }

    /// Splits pane `pane` (in whichever tab holds it) in `direction`: a
    /// new pane in `cwd` running `command` first takes the second half,
    /// The focus stays where it was, and so do the
    /// tab in front and the keys. On error (no such pane, or the shell
    /// could not start) nothing changes.
    pub fn split_leaf_with_command<H: TabsHost>(
        &mut self,
        pane: PaneId,
        direction: SplitDirection,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<PaneId> {
        let ix = self
            .tab_of_pane(pane)
            .ok_or_else(|| anyhow::anyhow!("no such pane"))?;
        let focused = self.tabs[ix].panes.active();
        let new = self.split_pane(ix, pane, direction, cwd, command, window, cx)?;
        self.tabs[ix].panes.focus(focused);
        self.dim_unfocused(ix, cx);
        cx.notify();
        Ok(new)
    }

    /// Puts a new pane (its own shell in `cwd`, running `command` first,
    /// at the grid its half will hold) in the second half of pane
    /// `target` of tab `ix`, split in `direction`; the group focuses it.
    #[expect(
        clippy::too_many_arguments,
        reason = "a split takes its target, direction, launch and window context"
    )]
    pub(super) fn split_pane<H: TabsHost>(
        &mut self,
        ix: usize,
        target: PaneId,
        direction: SplitDirection,
        cwd: Option<PathBuf>,
        command: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> anyhow::Result<PaneId> {
        let tab = self
            .tabs
            .get(ix)
            .ok_or_else(|| anyhow::anyhow!("no tab to split"))?;
        let tab_id = tab.id;
        let grid = tab.panes.view(target).and_then(|view| {
            let view = view.read(cx);
            view.fits_bounds()
                .then(|| view.grid_area())
                .flatten()
                .map(|area| predicted_grid(area, view.cell_size(), direction))
        });
        let look = look::current(cx).clone();
        let (pane, font, shell) = spawn_pane_with(window, &look, cx, cwd, grid, command)?;
        let new = PaneId::next();
        let shell = shell_name(shell.as_deref());
        let slot = Self::make_slot(tab_id, new, pane, shell, &font, &look, window, cx);
        // A tab in the back (a Claude branch whose job ended after the
        // user moved on): the new pane is hidden like the rest of it, and
        // shows when the tab comes back.
        if ix != self.tabs.active() {
            slot.view.update(cx, |view, cx| view.set_visible(false, cx));
        }
        let panes = &mut self.tabs[ix].panes;
        if !panes.split(target, direction, new, SplitId::next(), slot) {
            anyhow::bail!("the pane is not in its tab");
        }
        Ok(new)
    }
}
