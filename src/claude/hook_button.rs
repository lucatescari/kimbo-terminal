//! The hooks button of the Settings page, in step with the switches there.

use super::claude_install::ClaudeInstaller;

impl ClaudeInstaller {
    /// Installs the hooks, or removes them with `uninstall`. A switch flipped
    /// since the click, when [`Self::syncs_asked`] was `asked`, has the last
    /// word: its own job may have run before this one. Run it inside
    /// [`Self::exclusive`].
    pub fn press_hooks_button(
        &self,
        uninstall: bool,
        asked: u64,
    ) -> Result<(), (&'static str, anyhow::Error)> {
        if uninstall {
            self.uninstall_hooks().map_err(|e| ("uninstall", e))?;
        } else {
            self.install_hooks().map_err(|e| ("install", e))?;
        }
        if self.syncs_asked() == asked {
            return Ok(());
        }
        self.sync_hooks()
    }
}
