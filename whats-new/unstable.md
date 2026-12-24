Notes Kimbo 2 shows after an update on the unstable channel. Kimbo reads
this file from main on GitHub, so a change here reaches people within a
few minutes, with no release.

How it works:
- Each version gets a section that starts with "## <version>", optionally
  followed by " · <date>". Versions without a section show nothing.
- Kimbo shows every section newer than the version the person ran before,
  up to the version they run now, newest first.
- Inside a section: paragraphs, "###" subheadings, "-" bullets, **bold**,
  `code`, [links](https://example.com) and images on their own line, like
  ![What it shows](images/picture.png). Image paths are relative to this
  folder; put the files in images/.
- A line of its own that starts with "Kimbo:" is what Kimbo says about
  the version, like "Kimbo: I got a new look!". It is the heading of the
  bubble next to Kimbo and is not shown as text. With Kimbo turned off,
  or with no such line, the heading is "What's new in Kimbo".
- The bubble shows the newest section's first 3 bullets, or its first
  paragraph when it has no bullets. Read all notes shows every section
  in full, pictures included. So put the most important points first.
- Everything above the first "##" heading, like this text, is ignored.

## 2.3.3
Kimbo: Picking up where you left off works again!

- After a restart, click the message about your Claude sessions to resume them. That click used to crash Kimbo.

## 2.3.2
Kimbo: I can hold the page while you type!

- Type `kimbo show plan.md` and the file opens beside your terminal. Claude can do it too: Settings, Advanced has an instruction to copy for it.
- Read any text file here, with line numbers. Right-click its name and choose "Read in Kimbo". In Claude, hold Shift for the right click.

## 2.3.1
Kimbo: Looking for a setting? Just ask me!

- Settings has a search. Press ⌘F there and type what you look for, also words like "dark mode" or "mute". Enter takes you to it.
- A Markdown file now acts like a pane: ⌘W or Escape closes it, and ⌘ with an arrow key moves between it and your terminal.

## 2.3.0
Kimbo: I learned to read! Show me a Markdown file.

- ⌘-click a Markdown file and it opens beside your terminal. It updates by itself while Claude writes it.
- Click into the page to select and copy text, search with ⌘F or change the text size with ⌘+ and ⌘-. Escape closes it.
- Prefer your own app? Turn it off in Settings, General, Files.

## 2.2.2
Kimbo: I tidied up behind the scenes.

- New tabs and splits always open in the folder your shell is really in. Text in the terminal can no longer choose it.
- Closing a busy pane now cleans up after itself completely.

## 2.2.1
Kimbo: You decide how your sessions come back!

- Choose what happens to your Claude sessions after a restart: Kimbo asks, resumes them automatically, or says nothing. It is in Settings, Claude Code.

## 2.2.0
Kimbo: I keep an eye on all your agents now!

This version is about working with several agents at once.

- Press ⌘J to go to the next agent that waits for you, in any tab or window.
- After a restart, one click brings your Claude sessions back, each in its old pane.
- Tabs show what Codex, Copilot CLI, OpenCode and other agents are doing, not only Claude Code.
- Messages from Claude are clearer, and you get none for the pane you are looking at.

## 2.1.2
Kimbo: I fixed a lot of small things!

- Links work better: ⌘-click opens files from Claude's rows, git diffs and `ls --hyperlink`, and never starts a program.
- Find begins at the newest text, covers the whole history and stays current. ⌘G and ⌘⇧G go through the matches.
- The menu bar and the command palette have more of what Kimbo can do, and ⌘H hides Kimbo.
- You decide whether programs may copy to the clipboard, in Settings, General. Kimbo tells you when a pane you are not looking at copies something.
- Kimbo looks for updates once a day while it is open.
- Many fixes for safety and stability. Your tabs and their history can be read only by your user account.

If Claude notifications were on and the path of your home folder has a space, turn them off and on again once in Settings, Claude Code.

## 2.1.1
Kimbo: I take proper naps now!

- Kimbo lies still while asleep, so an idle window uses much less CPU and battery.
- Kimbo falls asleep after two minutes without typing, now also when a command or Claude woke it up in between.
- Prefer a Kimbo that keeps moving? Turn off "Rest when idle" in Settings, Kimbo.

## 2.1.0
Kimbo: I learned some new things!

This version adds a few things people expect from a good terminal, and makes Kimbo smaller and faster.

- ⌘+ and ⌘- change the size of the terminal text, and ⌘0 brings it back.
- Kimbo asks before it pastes several lines into a program that would run each of them right away.
- Programs can send you notifications, for example when a build is done. A click brings you to the right pane.
- Option can work as Alt for shortcuts in the shell, Vim and Emacs. Turn it on in Settings, General.
- Large output comes in about 45 % faster, long histories use less memory, and the app is about 15 % smaller.

## 2.0.1
Kimbo: I fixed a few things!

This version fixes problems from the first weeks of Kimbo 2 and makes it lighter while Claude works.

- Long Claude sessions use much less CPU, and so does the pulsing dot of a busy tab.
- Neovim, bat, delta and other tools show their full colours without any setup.
- ⌘⇧↑ and ⌘⇧↓ jump between prompts in zsh and bash with Kimbo's own shell integration.
- Tabs in the background use less memory after a while.
- Closing a brand-new tab no longer asks about a running program when there is none.

## 2.0.0
Kimbo: We made it to stable!

Kimbo 2 is out of preview. This is the same app as the last unstable build, with a few finishing touches.

- Renaming a tab edits the name right where it is, with no extra box.
- The selected card in Settings has a thinner ring.

## 2.0.0-unstable.7 · 2026-12-17
Kimbo: I got a new look!

Kimbo and the app icon have a new neutral look, and themes bring their colours to the whole window again.

- Kimbo and the app icon are now black and grey, matching the app. The dark icon no longer looks smaller in a dark Dock.
- Themes colour the tabs and the lines between areas again. With Jack-o'-Lantern, the active tab's name is orange.
- The outline around the focused pane is softer, so bright accents no longer shout.
- What's new now shows up as a small bubble next to Kimbo, and you can keep working while it is up. Read all notes shows everything you missed.
- Shortcut key caps are easier to read.

## 2.0.0-unstable.6
Kimbo now tells you what changed after an update, right here.

- The breathing dot on a tab is smooth and stays centred.
- Settings, Workspaces no longer shows a "U" square before every folder.
