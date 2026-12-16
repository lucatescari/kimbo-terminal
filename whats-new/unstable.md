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
- Everything above the first "##" heading, like this text, is ignored.

## 2.0.0-unstable.6
Kimbo now tells you what changed after an update, right here.

- The breathing dot on a tab is smooth and stays centred.
- Settings, Workspaces no longer shows a "U" square before every folder.
