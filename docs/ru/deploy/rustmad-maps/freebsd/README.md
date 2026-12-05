# rustmad-maps на FreeBSD (jail)

Компонент карт в своём jail. Ставит `installer/install.sh --services=maps`.
Нужны ядро и брокер MQTT: `--mqtt-host` или `[mqtt]` в `rustmad.toml`.

- `provision.sh` собирает `rustmad-maps` из этого репозитория и CLI VersaTiles
  (`cargo install --locked versatiles@5.16.0`), ставит `maps.toml` (640 `root:rustmad`),
  скачивает файлы клиента (`rustmad-maps fetch-assets`: MapLibre, стили, шрифты; проверка
  sha256) и включает службу `rustmad_maps`. Службу он не запускает.
- Затем установщик регистрирует компонент в ядре (`component_register maps`; токен — в
  `/usr/local/etc/rustmad/maps.token`, 600 `rustmad`), запускает `rustmad_maps` и
  перезапускает ядро.
- Данные: `/var/db/rustmad-maps` (`catalog.json`, `selection.json`, `state.json`,
  `tiles/<регион>.pmtiles`, `pbf/` и `graph/` со слоем «Маршруты», `assets/`). Порт 8096 (к нему ходит ядро; браузер — через
  ядро по `/c/maps/…`).

Управление: `service rustmad_maps status|restart`; журнал — syslog (тег `rustmad_maps`).
