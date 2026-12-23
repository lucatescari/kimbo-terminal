//! The app's own actions: what menus, key bindings and views dispatch, and
//! the shell handles. Below every layer, so any view can name them.

use gpui::actions;

actions!(
    kimbo,
    [
        /// Close the window and all its tabs (red light, Window > Close).
        CloseWindow,
        /// Open a tab in front (File > New Tab, ⌘T).
        NewTab,
        /// Close the focused pane; a tab's last pane closes the tab, and
        /// the window with its last tab (File > Close Pane, ⌘W).
        ClosePane,
        /// Close the tab in front with all its panes, and the window with
        /// its last tab (File > Close Tab, ⌘⇧W).
        CloseTab,
        /// The next tab, wrapping (Window > Show Next Tab, ⌘]).
        NextTab,
        /// The previous tab, wrapping (Window > Show Previous Tab, ⌘[).
        PrevTab,
        /// Go to the next pane, in any window, whose agent waits for the
        /// user or finished (Window > Show Waiting Agent, ⌘J).
        GoToWaitingAgent,
        /// Continue the Claude session that ran in the focused pane before
        /// a restart.
        ResumeClaude,
        /// Continue every such session in the window.
        ResumeAllClaude,
        /// Tabs one to nine (⌘1 to ⌘9).
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        /// Minimize the window to the Dock (yellow light, Window > Minimize, ⌘M).
        MinimizeWindow,
        /// Zoom the window (green light, Window > Zoom).
        ZoomWindow,
        /// Enter or leave native fullscreen (Window > Enter Full Screen, ⌃⌘F).
        ToggleFullscreen,
        /// Quit the app (the app menu's Quit item, ⌘Q).
        Quit,
        /// Split the focused pane: a new pane to its right
        /// (View > Split Right, ⌘D).
        SplitRight,
        /// Split the focused pane: a new pane below it
        /// (View > Split Down, ⌘⇧D).
        SplitDown,
        /// Focus the previous pane of the tab in front, in tree order,
        /// wrapping (⌘↑). The direction is ignored: ⌘↑ and ⌘← go back,
        /// ⌘↓ and ⌘→ forward.
        FocusPaneUp,
        /// The next pane, wrapping (⌘↓).
        FocusPaneDown,
        /// The previous pane, wrapping (⌘←).
        FocusPaneLeft,
        /// The next pane, wrapping (⌘→).
        FocusPaneRight,
        /// Paste the clipboard into the focused terminal (⌘V).
        Paste,
        /// Open a new window with no session (File > New Window, ⌘N).
        NewWindow,
        /// Reopen the last closed tab (File > Reopen Closed Tab, ⌘⇧T).
        ReopenClosedTab,
        /// Show or hide the command palette (⌘K).
        ToggleCommandPalette,
        /// Show or hide the projects palette (⌘O).
        ToggleProjects,
        /// Show or hide Settings (Kimbo > Settings..., ⌘,).
        OpenSettings,
        /// Open Settings on Appearance, or switch to it (palette entry).
        OpenSettingsAppearance,
        /// Open Settings on Font, or switch to it (palette entry).
        OpenSettingsFont,
        /// Open Settings on Keybinds, or switch to it (palette entry).
        OpenSettingsKeybinds,
        /// Show or hide the find bar of the focused pane (⌘F).
        Find,
        /// Show the file named under the pointer beside the terminal (the
        /// terminal's context menu).
        ReadInKimbo,
        /// Clear the terminal buffer (⌘L).
        ClearBuffer,
        /// Scroll to the previous shell prompt (⌘⇧↑).
        JumpToPrevPrompt,
        /// Scroll to the next shell prompt (⌘⇧↓).
        JumpToNextPrompt,
        /// Copy the focused terminal's selection (Edit > Copy, ⌘C).
        Copy,
        /// Select the focused terminal's whole buffer (Edit > Select All, ⌘A).
        SelectAll,
        /// Bigger terminal text in every window (View > Bigger Text, ⌘+).
        ZoomIn,
        /// Smaller terminal text (View > Smaller Text, ⌘-).
        ZoomOut,
        /// The text size of the settings again (View > Actual Size, ⌘0).
        ZoomReset,
        /// Show the About panel (Kimbo > About).
        About,
        /// Bring every Kimbo window forward, the one in front staying in
        /// front (Window > Bring All to Front).
        BringAllToFront,
        /// Hide Kimbo's windows (Kimbo > Hide Kimbo, ⌘H).
        Hide,
        /// Hide every other app (Kimbo > Hide Others, ⌥⌘H).
        HideOthers,
        /// Show the hidden apps again (Kimbo > Show All).
        ShowAll,
        /// Look for an update and show the result in Settings, About
        /// (Kimbo > Check for Updates).
        CheckForUpdates,
        /// Show the newest release notes (Help > What's New).
        ShowWhatsNew,
        /// Open Kimbo's website (Help > Kimbo Website).
        OpenWebsite,
        /// Open the list of known issues (Help > GitHub Issues).
        OpenIssues
    ]
);
