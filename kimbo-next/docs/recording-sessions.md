# Recording sessions for kimbo-vt

kimbo-vt is tested against Ghostty on real sessions of the programs you use
every day. You record a session with `vt-record`, scrub it, and send the
scrub summary for approval. Only an approved, scrubbed recording is ever
committed.

The repository is public. A raw recording holds everything the session
showed: your user name, paths, host name, project ids, emails, file
contents. Treat it like a screenshot of your screen.

## The rules

1. Raw recordings live only in `kimbo-next/recordings/local/`. That folder
   is git-ignored. `vt-record` refuses to write a recording anywhere else in
   the repository, or in any other git work tree.
2. Every recording is scrubbed before anyone else sees it.
3. You approve each scrubbed file by name before it is committed. Nothing
   is committed without that.
4. `vt-record` never commits or moves anything. After your approval, the
   controller (the person or agent running the kimbo-vt plan) moves the
   scrubbed file into the repository.

## 1. Build the tool once

From the repository root:

```sh
cd kimbo-next
cargo build --release -p vt-record
```

The binary is `kimbo-next/target/release/vt-record`. To call it from any
folder, add an alias to your `~/.zshrc` (put in your own checkout path):

```sh
alias vt-record="<repo>/kimbo-next/target/release/vt-record"
export KVT_LOCAL="<repo>/kimbo-next/recordings/local"
```

## 2. Record a session

Open the terminal you normally use, at the size you normally use. Then:

```sh
vt-record record --out "$KVT_LOCAL/<name>.kvtrec" -- <command> [args...]
```

The command runs in a new PTY at your terminal's current size. You use it
as usual; everything it prints is shown and recorded. When it exits, the
recording ends. The recorder never overwrites an existing recording, so
pick a new name each time.

What is recorded: the program's output and every resize of the window.
What is not recorded: your keystrokes. Characters that the program echoes
back (what you type at a prompt) are output, so they are recorded.

The program sees `TERM=xterm-256color` and `TERM_PROGRAM=kimbo`, as it would
inside Kimbo.

### Tips for useful recordings

- Resize the window a few times during each session, wider and narrower.
  Resizes are where terminal engines differ most.
- Keep each session short: one to five minutes of normal use.
- Work in a folder whose names and contents you do not mind being seen,
  for example a scratch clone of an open source project.
- Do not open files with secrets (`.env`, credentials, private keys).
- Password prompts do not echo, so a typed password is not recorded. A
  password pasted at a prompt that does echo is.
- Do not run `env`, `printenv`, `set` or `export` without arguments while
  recording. They print every environment variable, tokens included.

### The programs to record

One file per program. Suggested names and commands:

| Program | Name | Command after `--` |
| --- | --- | --- |
| zsh with oh-my-zsh | `zsh-omz` | `zsh -l` (use the shell, then `exit`) |
| Claude Code | `claude-code` | `claude` |
| Codex | `codex` | `codex` |
| Antigravity CLI | `antigravity` | the command you start it with |
| gcloud | `gcloud` | `zsh -l`, then run a few `gcloud` commands, then `exit` |
| firebase | `firebase` | `zsh -l`, then run a few `firebase` commands, then `exit` |
| vim | `vim` | `vim <some file>` |
| htop | `htop` | `htop` (quit with `q`) |
| less | `less` | `less <some long file>` |
| git | `git` | `zsh -l`, then `git log`, `git diff`, `git status`, then `exit` |

Example:

```sh
cd ~/scratch/some-open-source-project
vt-record record --out "$KVT_LOCAL/vim.kvtrec" -- vim README.md
```

### What each program shows that the scrubber cannot know

Watch for these while you record, and write each one down; you pass them
to the scrubber with `--extra` in the next step.

- Claude Code: your organization name and plan on the welcome screen, the
  names of projects and files it reads, anything it prints from them.
- Codex and Antigravity CLI: the account or workspace name on the start
  screen, project and file names.
- git: other authors' names and emails in `git log`, private repository
  and branch names, file names. The account and repository in github.com,
  gitlab.com and bitbucket.org remote URLs are replaced on their own.
- gcloud: in `gcloud projects list` and `gcloud config list`, every project
  id and project number, configuration names, service account names, and
  the region names of private resources. Only the active project is found
  on its own.
- firebase: in `firebase projects:list`, every project id and number and
  every display name. Project ids in hosting addresses (`*.web.app`,
  `*.firebaseapp.com`) are replaced on their own.
- htop: other users' names and the full command lines of every process,
  which can contain paths, hosts and tokens. Sort or filter so that mostly
  your own harmless processes show.
- vim and less: everything in the file you open.

## 3. Scrub it

```sh
vt-record scrub "$KVT_LOCAL/<name>.kvtrec" --out "$KVT_LOCAL/<name>.scrubbed.kvtrec" \
  --extra <project-id> --extra "<client name>"
```

Repeat `--extra` for every string the scrubber cannot know about: project
ids and numbers, client and company names, private repository names,
names of colleagues. `--extra` matches ignore upper and lower case.

The scrubber finds on its own, from your environment at scrub time:

- your user name, home folder, host names (also the one in a shell's
  working directory report), your full name, and your git and gcloud
  identities;
- the active gcloud and firebase projects;
- by shape: email addresses, tokens (`ya29.`, `AIza`, `AKIA`, `eyJ`, `sk-`,
  `ghp_` and similar), long base64 and hex strings (keys, hashes, ids),
  project ids after `--project`, `projects/` and similar and in firebase and
  App Engine addresses, IP addresses (except `127.0.0.1`, `0.0.0.0` and
  `::1`), MAC addresses, and the account and repository in git hosting URLs;
- window titles, link addresses and clipboard contents that a program sends
  to the terminal. A clipboard payload is always replaced in full.

The literals it detects (and your `--extra` values) are also found when
they are not whole on screen:

- cut off, for example a long user name shortened to fit htop's USER
  column, as long as at least four characters show;
- partly typed, while the shell redraws what you are typing;
- wrapped onto the next row, also inside a box drawn by Claude Code or
  Codex, with or without a border or gutter;
- percent-encoded in a link or working directory address (`Jane%20Doe`).

Matching ignores upper and lower case for the letters A to Z only. For
other letters (`ö`, `É`), name every spelling you use with `--extra`.

Every replacement has the same length and width as the original, so the
recording still lines up column for column. Long hashes (git commit ids,
for example) are replaced too; that is expected.

At the end the scrubber checks its own output for every literal it looked
for, whole, cut off, wrapped and encoded. If one is still there, it prints
`self-check FAILED`, writes nothing and exits with an error. Send that
output as it is; do not try to work around it.

The scrubber never overwrites a file. To scrub again (with more
`--extra` values), delete the old `.scrubbed.kvtrec` first.

The scrubber cannot know everything on screen. Before you send anything,
search the scrubbed file for words you are worried about:

```sh
grep -a -i -c "<word>" "$KVT_LOCAL/<name>.scrubbed.kvtrec"
```

A count of 0 means the word is not in the file. If it is there, scrub the
raw recording again with `--extra "<word>"`.

To check that your recordings replay (raw and scrubbed, locally, nothing is
uploaded):

```sh
cd kimbo-next
cargo test -p vt-reference --test recordings
```

## 4. Send for approval

Send, for each file:

1. The file name, for example `vim.scrubbed.kvtrec`.
2. One line on what the session shows, for example "vim on README.md of a
   scratch clone, three resizes".
3. The complete output of the `vt-record scrub` command: the list of
   literals it searched for, the replacements by category, the first 20
   masked originals and the `self-check passed` line.
4. The `--extra` values you used, masked the same way the summary masks
   them (first and last character, `***` between).

Do not send the recording itself. It stays in `recordings/local/` until you
approve it.

## 5. After approval

You approve each file by name, for example "approved: vim.scrubbed.kvtrec".
The controller then:

1. moves that scrubbed file from `kimbo-next/recordings/local/` to
   `kimbo-next/crates/kimbo-vt/tests/recordings/`, dropping `.scrubbed`
   from the name;
2. runs the replay tests on it;
3. commits it, naming your approval in the commit message.

`vt-record` never does this step and refuses to write into
`crates/kimbo-vt/tests/recordings/`. A raw, unscrubbed recording is never
committed. You can delete the files in `recordings/local/` at any time.

## When a recording differs from Ghostty

The replay test fails with the frame and the lines where kimbo-vt and
Ghostty differ. A recording is evidence and is never edited to make a test
pass. The difference is fixed in kimbo-vt, or written up in
`crates/kimbo-vt/tests/differences.toml` with a reason and status `pending`
for your review, like every other difference. An entry for a recording has
`kind = "recording"`, the file name as `input`, the step that differs as
`step`, and the exact difference lines; one entry per differing step.
