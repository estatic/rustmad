# Шрифт темы terminal

Сейчас тема использует **системный моноширинный стек**:
`"IBM Plex Mono", "DejaVu Sans Mono", "Courier New", monospace`.

Бинарный файл шрифта не бандлится (чтобы не тащить бинарь в репозиторий на этом шаге).

## TODO: бандл шрифта (оффлайн-автономность)

Для полной автономии (без системных шрифтов) положить сюда свободный моноширинный шрифт и его лицензию, затем добавить `@font-face` в `theme.css`:

- **IBM Plex Mono** — лицензия SIL Open Font License 1.1 (OFL). https://github.com/IBM/plex
- Альтернатива — **int10h VGA** (CC BY-SA), более «пиксельный» ретро-вид.

`@font-face` (пример):

```css
@font-face {
  font-family: "IBM Plex Mono";
  src: url("IBMPlexMono-Regular.woff2") format("woff2");
  font-weight: 400;
  font-display: swap;
}
```

Контраст: `--fg` #4aff7a на #000 — коэффициент > 10:1 (WCAG AA/AAA). Фокус виден (`:focus-visible`). Эффекты ЭЛТ отключаемы и уважают `prefers-reduced-motion`.
