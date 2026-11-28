# Font of the terminal theme

Russian version: [docs/ru/themes/terminal/FONT.md](../../docs/ru/themes/terminal/FONT.md).

The theme uses the **system monospace stack**:
`"IBM Plex Mono", "DejaVu Sans Mono", "Courier New", monospace`.

No font file is bundled (to keep binaries out of the repository for now).

## TODO: bundle a font (full offline independence)

For full independence (no system fonts), put a free monospace font and its license here, then add `@font-face` to `theme.css`:

- **IBM Plex Mono** — SIL Open Font License 1.1 (OFL). https://github.com/IBM/plex
- Alternative — **int10h VGA** (CC BY-SA), a more "pixel" retro look.

`@font-face` (example):

```css
@font-face {
  font-family: "IBM Plex Mono";
  src: url("IBMPlexMono-Regular.woff2") format("woff2");
  font-weight: 400;
  font-display: swap;
}
```

Contrast: `--fg` #4aff7a on #000 — ratio > 10:1 (WCAG AA/AAA). Focus is visible (`:focus-visible`). CRT effects can be turned off and respect `prefers-reduced-motion`.
