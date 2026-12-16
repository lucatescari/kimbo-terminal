# Third-party notices

Kimbo Next bundles the fonts below (`assets/fonts/`, compiled into the
binary). Each licence text sits next to its font. It also contains code
ported from the projects listed under Code.

## Geist and Geist Mono

- Upstream: https://github.com/vercel/geist-font (v1.10.0, `fonts/Geist/ttf`, `fonts/GeistMono/ttf`)
- Files and SHA-256:
  - Geist-Regular.ttf `85a1c6b18a6b0a06dfe9fd4f6d6a5d4979f74ec861eaef4bc7868b5492b8a117`
  - Geist-Medium.ttf `3a3b36f0d0b981f4857f7f00eeef4a5ee123605575d362ab31ee7c19e3d11f2f`
  - Geist-SemiBold.ttf `b9f52322d6d20a7ff1e7fe1310ff12ec851aebb83d24f8b4f1d4149298f489b2`
  - GeistMono-Regular.ttf `5a0de4b3d54ab272f76a1d8c84b7fb24c67bbec6591d5300e61c7bc10094b6c8`
  - GeistMono-Medium.ttf `6fa6a795c17a11bcbef410f52a853e8503f8e25d92762d202d907c54f5c0c0fb`
  - GeistMono-SemiBold.ttf `fd16d1b58c2178315d110eb399a92cb02bac80f8250e0b58a605fe96ee257364`
  - GeistMono-Italic.ttf `c249093c0f30720afc801c9e8ca1e8c718809cf56860875a590ad69bc803dfbb`
  - GeistMono-SemiBoldItalic.ttf `3a4aecac72eb96ae776d41d7ed4bd2369d0e356e9c2d9bd3896353c09d1767b5`
- Licence: SIL Open Font License 1.1, full text in `assets/fonts/Geist-OFL.txt` (SHA-256 `021caa749f89fecd7c2e40a50499de29e84d2bc19251659b47d499c2fbfffc17`).

## JetBrainsMono Nerd Font Mono

- Upstream: JetBrains Mono (https://github.com/JetBrains/JetBrainsMono) patched by Nerd Fonts (https://github.com/ryanoasis/nerd-fonts), as bundled by the Tauri app (`src-ui/public/fonts/`).
- File: JetBrainsMonoNerdFontMono-Regular.ttf, SHA-256 `f01031f40e48dc29e1112e6b0b0450a2c6cd097f3f35cfff05c55cb311f8034c`
- Also the fallback for Private Use Area glyphs (Nerd Font icons).
- Licence: SIL Open Font License 1.1, full text in `assets/fonts/JetBrainsMonoNerdFont-OFL.txt` (SHA-256 `30f0c136e3c88e422d0791acd97238870f9054a9729bc34cf2ff0d4ed8cac4ad`).

## Lucide icons

- Upstream: https://lucide.dev (`lucide-static` 1.93.0, https://github.com/lucide-icons/lucide)
- Used in: `assets/icons/info.svg`, `circle-check.svg`, `circle-alert.svg` and `shield-alert.svg`, the toast icons. Copyright (c) Lucide Contributors. The stroke width is changed to 1.5 and the colour left to the app.
- Licence: ISC (https://github.com/lucide-icons/lucide/blob/main/LICENSE).

## Code

### gpui text input example

- Upstream: gpui 0.3.0 (https://github.com/zed-industries/zed, `crates/gpui/examples/input.rs`), Copyright the Zed Industries authors.
- Used in: `src/palette/field.rs`, the command palette's query field, ported and cut to one line (the changes are listed in the file's header).
- Licence: Apache License, Version 2.0 (https://www.apache.org/licenses/LICENSE-2.0).
