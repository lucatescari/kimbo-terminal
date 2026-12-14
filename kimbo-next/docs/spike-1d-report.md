# Spike 1d report: input and accessibility in the GPUI app

Branch `feat/spike-1d-input`, on top of the spike 1b merge. Spike 1d checks
that kimbo-next handles the ways Kimbo users type, before phase 2 builds on
it: Option for characters, dead keys, an input method (IME) such as
Japanese, and VoiceOver reading the window. It is a spike, not parity. The
look will be replaced by the owner's new design.

## Verdict

Everything the tests can reach works and is pinned by a test that was seen
to fail first. What the tests cannot reach is a real Japanese or Chinese
input method and real VoiceOver. Those are covered only by the hand
checklist at the end, so spike 1d is not closed until the owner has run it.

## What works

- **Option types characters by default**, as Kimbo does today. On a Swiss
  German layout Option+G gives `@`, Option+7 `|`, Option+5 and 6 `[ ]`,
  Option+8 and 9 `{ }`. Option as Meta (ESC prefix) is still available per
  side through `OptionAsAlt`, but it is no longer the default. The old
  default (`Both`) made those characters impossible to type.
- **Dead keys compose.** A dead key shows its accent as marked text, and the
  next key sends the composed character once (`^` then `e` sends `ê`).
- **Input method text.** Unfinished text is drawn at the cursor, underlined,
  in the theme foreground, and is not sent to the program. Committed text
  reaches the program as UTF-8, once. The candidate window opens at the
  cursor cell.
- **Compositions end cleanly.** Losing focus, hiding the view (switching
  tabs) or pressing a ⌘ key drops the marked text without sending anything.
  The input context is not told on focus loss (see open item 2).
- **VoiceOver names.** The three window buttons are labelled Close,
  Minimize and Zoom, and the terminal is a labelled element named Terminal.
  Pressing Close through the accessibility action closes the window.

## What the tests prove and how

All input is driven in-process. Tests call the `NSTextInputClient` methods
on the window's view (what an input method calls), and they build key events
with `CGEventCreateKeyboardEvent`, wrap them with `+[NSEvent
eventWithCGEvent:]` and deliver them with `-[NSApplication sendEvent:]`
inside the app. Nothing is posted to the system, no System Events or
AppleScript is used, and the input source is never switched, so a live Kimbo
beside the tests is not disturbed. This is the owner's ruling P3.

The program under test is `stty raw -echo; exec cat > out`, so the file
`out` holds exactly the bytes the program received through the PTY.

| Suite | Tests | What it proves |
|---|---|---|
| `tests/term_input.rs` | 21 | Option types its character by default (Option+G sends `0x40`) and still sends ESC prefixes when set to Both. Task 1 failed before the fix with "the program received 1b67, expected 40". |
| `tests/term_ime.rs` | 19 | Marked text is shown, underlined, at the cursor cell and never sent. Commit sends UTF-8 once. The candidate window rect is inside the window and at the cursor cell. A real dead key composes (`ê`). A dead key then Return sends the accent and `\r`. Output arriving while composing leaves the marked text in place. Plain keys arrive exactly once. Kitty all-keys mode still encodes text keys. Ctrl+C while composing sends one `03`. ⌘T and ⌘W while composing open a tab and close it. Switching tabs ends a composition. |
| `tests/accessibility.rs` | 1 | Walks the window's accessibility tree in-process: AXButton Close, Minimize, Zoom and an element named Terminal. Pressing Close closes the window. |

How each was shown to fail first, in short:

- Without the handler: marked text was None, commit sent nothing, the
  candidate rect was {0,0,0,0}.
- Without the `key_down` guard: Return and Escape reached the program while
  text was marked.
- Marked text not drawn, or pinned to cell (0,0): the underlined cells were
  `[]` or `[0, 1]`, expected `[3, 4]`.
- Text keys still encoded in `key_down`: the program received `^e` instead
  of `ê`.
- No discard on focus loss or hide: marked text survived a tab switch.
- No ⌘ monitor: ⌘T and ⌘W timed out.
- No labels: the tree held one unnamed AXGroup.

The two mutation checks (not drawn, pinned to cell 0,0) were run on the
drawing and rect code and failed on the right assertion.

The test Mac uses the Swiss German layout, where Option+E is not a dead
key. The dead key test therefore reads the current layout with
`UCKeyTranslate` and picks one that composes with E (on this Mac `^`, giving
`ê`). On US or ABC layouts it picks Option+E and gets `é`.

All `term_ime` tests also pass on the alacritty engine
(`KIMBO_NEXT_ENGINE=alacritty cargo test --features engine-alacritty --test
term_ime`, 18 of 18).

### Gate

In `kimbo-next/`: `cargo fmt --all --check` and both clippy runs (workspace,
and `--features engine-alacritty`) are clean. `cargo test` was green after
fix round 1 (191 tests). After the VoiceOver task one full parallel run
failed `pane::flood_keeps_memory_bounded_and_ui_responsive` once under load
from the other suites. It passed alone and in a full `--no-fail-fast` rerun
(17 of 17 in pane). This branch is based on the spike 1b merge and lacks the
optimized-engine CI fix (PR #66), which is why the flood test can fail under
load here. It is not related to this work.

## What gpui 0.3.0 gave and what it lacked

Gave:

- Routing of keys through `NSTextInputContext` for composing, for
  non-printing keys and for printable keys when an input method is active.
- The `EntityInputHandler` trait with the marked text, commit and rect
  methods the input method calls.
- AccessKit, with `role` and `aria_label` on elements, and a Click action
  when an element has `on_click`.

Lacked, with the workaround:

- **`ElementInputHandler` leaked the view.** It holds the view strongly, and
  the platform window keeps the last handler after the window closes. With
  it, `tabs::close_window_closes_every_tab` failed because the shells kept
  running. The app uses its own `TerminalInputHandler` with a weak
  reference, and that existing test now pins this.
- **`prefers_ime_for_printable_keys` is not on `EntityInputHandler`.**
  gpui maps it to `accepts_text_input` and documents `false` for terminals.
  Since fix round 1, plain text keys propagate from `key_down` to the input
  context anyway, so the flag no longer decides those. The custom handler
  returns `true` because it still matters in two cases: kitty flag 8
  (`key_down` encodes and sends first) and Option as Meta keys while an
  input method is active.
- **No hook to end a composition on a ⌘ key or on focus change.** With
  marked text, the input context swallowed ⌘T and ⌘W and returned YES
  without handing the key back. The app installs an in-app local key
  monitor (`src/platform/command_keys.rs`, `block2` dependency added) that
  discards the composition before any ⌘ key. Focus loss and hiding are
  handled in the view (`on_focus_out`, `set_visible(false)`).
- **AccessKit names as `accessibilityTitle`.** AccessKit's macOS backend
  exposes a label as `accessibilityTitle`, not `accessibilityLabel`. The
  tree hangs off `NSWindow.contentView` (an AccessKit subclass of
  `NSView`), not off gpui's own view, and it is built lazily on the first
  query. The Terminal role maps to `AXTextArea`.

## Decisions made

- **Option types characters by default** (ruling P1). It matches Kimbo
  today and the Swiss layout needs Option for `@ | [ ] { }`. The cost is
  that users who want Meta must set it, and there is no settings UI yet.
- **A ⌘ key while composing discards the unfinished word** (ruling P4). It
  sends nothing to the shell, and the user retypes the word. Committing it
  instead is a one-line change.
- **Held keys repeat instead of opening the accent menu.**
  `apple_press_and_hold_enabled` returns false, as in a terminal.
- **Printable keys go through the input context**, which sends them with
  `insertText:`. Option as Meta and kitty flag 8 change the encoding, so
  those keys are still encoded and sent directly.
- **Marked text is drawn even when the program hides the cursor**, as
  iTerm2 and Ghostty do.
- **No ⌘V while composing test** (ruling P2). It would write the user's real
  clipboard, so paste during composition is checked by hand only. ⌘W is
  pinned, ⌘V is not.
- **CGEvent-built events delivered inside the process count as in-process
  input** (ruling P3). If that were ruled out, the tests would fall back to
  `NSTextInputClient` calls only, and the dead key and ⌘ tests would lose
  their realistic route.

## Open items for phase 2

1. Any printable key that an active input method hands back through
   `doCommandBySelector:` (for example a `DefaultKeyBinding.dict` entry on
   Option+letter) is lost: `key_down` lets it propagate and gpui returns
   NO.
2. The view drops marked text on focus loss, but the input context is not
   told. A pending dead key can survive a tab switch made without a key.
   (See "Compositions end cleanly" above, which depends on this.)
3. Held-key repeat has no test.
4. Ctrl+C while composing sends a raw `03`, even in kitty mode.
5. Real input method Return and Escape behaviour is on the hand checklist
   only. The tests run on the plain layout, where the layout's own context
   types Return and Escape.
6. Marked text wider than the rest of the row is clipped at the right
   edge, not wrapped.
7. If an input method hands back keys and never clears its marked text,
   `key_down` keeps dropping non-printing keys until the next commit or
   unmark.
8. Accessibility checks only role, name and press for the traffic lights,
   not their frames. Minor test follow-ups: split the
   `string()` bool flag, and make the tree walk cap report when it cuts off.
9. VoiceOver reads the window controls but not terminal text. Reading
   output aloud is phase 2.
10. Option as Meta has no setting yet, and left and right Option are not
    told apart (gpui 0.3.0 does not report it).
11. Option as Meta while an input method is active: gpui sends Option+key
    to the input method first, so the Meta encoding can be bypassed.

## Owner checklist (by hand, about 5 minutes)

This runs kimbo-next, not your Kimbo. Start it with:

```sh
cd kimbo-next
cargo run --release
```

It starts your login shell, so commands really run. Quit with ⌘Q when done.
Do not run it while a test or benchmark is running. You need the Swiss
German layout and the Japanese Hiragana input source enabled in System
Settings, Keyboard.

1. **Swiss German, Option.** Switch to Swiss German. Type Option+G, then
   Option+7, Option+5, Option+6, Option+8, Option+9 and Option+Shift+7.
   Expect `@ | [ ] { }` and `\`, each once, with no ESC prefix. Then `#`
   (Option+3).
2. **Dead keys.** On Swiss German (checked with UCKeyTranslate on the
   layout): `^` is the key right of `'` (`^` then `e` gives `ê`), `` ` ``
   is Shift plus that key (then `a` gives `à`), `´` is Option plus that
   key (then `e` gives `é`), and `¨` is the plain key right of `ü` (then
   `a` gives `ä`). While the accent is
   pending it should show underlined at the cursor, and nothing appears in
   the shell until the second key.
3. **Held keys.** Hold down `a`: it repeats and no accent menu opens.
4. **Japanese.** Switch to Japanese (Hiragana). Type `nihon`. Expect
   underlined `にほん` at the cursor and nothing typed into the shell yet.
   Press Space: the candidate window opens next to the cursor cell (for
   example 日本). Press Return: the chosen word is committed once. Type
   `nihon` again and press Escape while composing: the text disappears and
   nothing reaches the shell. Check that the shell was not sent an extra
   Return or Escape.
5. **⌘T while composing.** With `nihon` underlined, press ⌘T. Expect a new
   tab, and the unfinished word is gone (discarded, not typed). Go back to
   the first tab: no stale underlined text, and Return runs an empty prompt.
6. **Paste while composing (not covered by a test).** With text marked,
   press ⌘V. Note what happens: the unfinished word should not leak into
   the shell.
7. **VoiceOver.** Press ⌘F5 to turn it on. Move to the window buttons with
   VO+Right. Expect "Close, button", "Minimize, button", "Zoom, button", and listen
   for a single Close button (no duplicate from the hidden native buttons).
   Move to the terminal. Expect "Terminal". Activate Close with VO+Space
   only if you are ready to close the window. Press ⌘F5 to turn VoiceOver
   off.

If any item fails, note the number and what you saw.
