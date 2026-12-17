# Kimbo Themes

Kimbo ships with four built-in themes (Kimbo Dark, Kimbo Light, Kimbo Classic Dark and Kimbo Classic Light) and installs community themes from [lucatescari/kimbo-themes](https://github.com/lucatescari/kimbo-themes) with one click.

## Managing themes

Open **Settings** (⌘,) and go to **Appearance**.

- **Theme** lists the built-in themes and every theme you installed or imported. Click a card to use it. Search by name, author or colour, or filter to dark or light themes.
- **Community gallery** lists the community themes you have not installed yet. Click **Install** to install and use one. **Create theme…** and **Import from file** are here too.

To remove a theme you installed, point at its card and click the ×, then click again to confirm. The built-in themes cannot be removed.

Installed themes are saved as JSON files in `~/Library/Application Support/kimbo/themes/`.

## The theme format

A theme is a JSON file with a name, a base, an author, a version and a set of colour tokens:

```json
{
  "name": "My Theme",
  "base": "dark",
  "author": "your-github-username",
  "version": "1.0.0",
  "tokens": {
    "bg": "#1a1025",
    "fg": "#f5e6d8",
    "accent": "#ff7518",
    "cursor": "#ff7518",
    "selection": "#5a2e3a",
    "chrome": "#130b1c",
    "tab": "#2b1628",
    "tab-fg": "#ff8c2e",
    "tab-fg-2": "#9a6f6a",
    "border": "#5c2c1c",
    "red": "#e05a6a",
    "green": "#a3d977",
    "yellow": "#f5b461",
    "blue": "#9c8cf0",
    "magenta": "#c77dd9",
    "cyan": "#7fd1c7"
  }
}
```

| Field | Notes |
|---|---|
| `name` | Shown on the card. |
| `base` | `"dark"` or `"light"`. Tokens you leave out are worked out from this base. If it is missing, Kimbo picks it from how light `bg` is. |
| `author` | Your GitHub username, without `@`. The card links to your profile. |
| `version` | Free form; semver is a good choice. |
| `tokens` | The colours, as `#RRGGBB` or `#RRGGBBAA`. Every token is optional, but set at least `bg` and `fg`: the rest is worked out from them, and the community repository requires both. |

You only need to set the colours you care about. Kimbo works out every token you leave out from `bg`, `fg` and the base, the same way it builds its own themes, so a theme with just `bg`, `fg`, `accent` and the six ANSI hues already looks complete. The card's accent swatch is `accent`, so set it to the colour your theme should be remembered by.

## Tokens

### Surfaces

| Token | Colours | When left out |
|---|---|---|
| `bg` **(set this)** | Terminal and window ground | Kimbo Dark or Light's ground |
| `chrome` | Title, tab and status bars | `bg`, a step lighter (dark) or darker (light) |
| `surface` | Dialogs, palette, find bar | `bg`, a step lighter (dark) or darker (light) |
| `raised` | Fields, key caps, code | `bg`, a step lighter (dark) or darker (light) |
| `hover` | Hover, selected row, active tab | `bg`, a step lighter (dark) or darker (light) |
| `active` | Pressed, track, toggle off | `bg`, a step lighter (dark) or darker (light) |
| `tab` | Active tab fill | `hover` |

### Lines

| Token | Colours | When left out |
|---|---|---|
| `line` | Hairline dividers | `fg` at 7 % |
| `line-strong` | Control and dialog edges | `fg` at 13 % |
| `border` | Chrome hairlines, pane dividers and the active tab outline | `line` |

### Text

| Token | Colours | When left out |
|---|---|---|
| `fg` **(set this)** | Text and icons | Kimbo Dark or Light's text |
| `fg-2` | Secondary text | `fg` mixed toward `bg` |
| `fg-3` | Labels, meta, placeholders | `fg` mixed toward `bg` |
| `tab-fg` | Active tab name | `fg` |
| `tab-fg-2` | Other tab names | `fg-2` |

### Accent

| Token | Colours | When left out |
|---|---|---|
| `accent` | Primary fill (same as ink) | `fg` |
| `on-accent` | Text on accent | whichever of `bg`, `surface`, `fg` reads best on `accent` |

### Find

| Token | Colours | When left out |
|---|---|---|
| `match` | Find matches | `fg` at 14 % (dark) or 9 % (light) |
| `match-current` | Current match (inverted) | `fg` |
| `on-match-current` | Text on the current match | whichever reads best on `match-current` |

### Overlays

| Token | Colours | When left out |
|---|---|---|
| `scrim` | Behind dialogs, 6 px blur | Kimbo Dark or Light's |
| `shadow` | Colour of the floating-layer shadow | Kimbo Dark or Light's |

### Terminal

| Token | Colours | When left out |
|---|---|---|
| `cursor` | Block cursor fill (text under it uses bg) | `fg` |
| `selection` | Terminal selection, drawn over the cell | `fg` at 20 % (dark) or 12 % (light) |

### ANSI colours

| Token | Colours | When left out |
|---|---|---|
| `black` | ANSI 0 | a grey from `fg` and `bg` |
| `red` | ANSI red, errors | Kimbo Dark or Light's |
| `green` | ANSI green, success | Kimbo Dark or Light's |
| `yellow` | ANSI yellow, hashes | Kimbo Dark or Light's |
| `blue` | ANSI blue, folders | Kimbo Dark or Light's |
| `magenta` | ANSI magenta | Kimbo Dark or Light's |
| `cyan` | ANSI cyan, HEAD | Kimbo Dark or Light's |
| `white` | ANSI 7 | a grey from `fg` and `bg` |
| `bright-black` | ANSI 8 | a grey from `fg` and `bg` |
| `bright-red` | ANSI 9 | the normal colour |
| `bright-green` | ANSI 10 | the normal colour |
| `bright-yellow` | ANSI 11 | the normal colour |
| `bright-blue` | ANSI 12 | the normal colour |
| `bright-magenta` | ANSI 13 | the normal colour |
| `bright-cyan` | ANSI 14 | the normal colour |
| `bright-white` | ANSI 15 | a grey from `fg` and `bg` |

The full list, with the Kimbo Dark and Light values, is in [`theme-tokens.json`](../theme-tokens.json).

## Themes in the old format

Themes made for Kimbo 1 use a `colors` map with VS Code style keys and a `type` field instead of `base`. Kimbo still reads them, so themes you already have keep working, but the community repository only accepts the new format. The old keys map to tokens like this:

| Old key | Token |
|---|---|
| `terminal.background` | `bg` |
| `titleBar.background` | `chrome` |
| `terminal.foreground` | `fg` |
| `panel.activeBorder` | `accent` |
| `terminal.cursor` | `cursor` |
| `terminal.selectionBackground` | `selection` |
| `tab.activeBackground` | `tab` |
| `tab.activeForeground` | `tab-fg` |
| `tab.inactiveForeground` | `tab-fg-2` |
| `panel.border` | `border` |
| `terminal.ansiBlack` | `black` |
| `terminal.ansiRed` | `red` |
| `terminal.ansiGreen` | `green` |
| `terminal.ansiYellow` | `yellow` |
| `terminal.ansiBlue` | `blue` |
| `terminal.ansiMagenta` | `magenta` |
| `terminal.ansiCyan` | `cyan` |
| `terminal.ansiWhite` | `white` |
| `terminal.ansiBrightBlack` | `bright-black` |
| `terminal.ansiBrightRed` | `bright-red` |
| `terminal.ansiBrightGreen` | `bright-green` |
| `terminal.ansiBrightYellow` | `bright-yellow` |
| `terminal.ansiBrightBlue` | `bright-blue` |
| `terminal.ansiBrightMagenta` | `bright-magenta` |
| `terminal.ansiBrightCyan` | `bright-cyan` |
| `terminal.ansiBrightWhite` | `bright-white` |
| `tab.inactiveBackground` | not used |

## Testing a theme locally

Go to **Settings**, **Appearance** and click **Import from file**, then pick your JSON file. Or copy it into the themes folder:

```bash
mkdir -p ~/Library/Application\ Support/kimbo/themes
cp my-theme.json ~/Library/Application\ Support/kimbo/themes/
```

Restart Kimbo and the theme is listed under **Theme**. Import from file needs no restart.

## Publishing a theme

Community themes live in [lucatescari/kimbo-themes](https://github.com/lucatescari/kimbo-themes).

1. Fork the repository.
2. Add `themes/<your-theme-slug>.json`. The file name, lowercase with hyphens, becomes the theme's slug in the app.
3. Open a pull request. CI checks your theme and fails if a field is missing, a token is unknown or a colour is malformed.
4. After the merge, a GitHub Action rebuilds `index.json`. Do not edit it by hand.

Kimbo fetches `index.json` when you open the gallery, so new themes show up without an app update.

## Offline

If Kimbo cannot reach the community index (offline, or GitHub is rate limiting), the gallery says "Community themes unavailable (offline?)". Installed and built-in themes keep working. If your settings name a theme that is not installed, Kimbo uses Kimbo Dark and leaves your setting as it is.
