# rustmad-maps on FreeBSD (jail)

Russian version: [docs/ru/deploy/rustmad-maps/freebsd/README.md](../../../docs/ru/deploy/rustmad-maps/freebsd/README.md).

The maps component in its own jail. Installed by `installer/install.sh --services=maps`
(needs the core and an MQTT broker: `--mqtt-host` or `[mqtt]` in `rustmad.toml`).

- `provision.sh` builds `rustmad-maps` from this repository and the VersaTiles CLI
  (`cargo install --locked versatiles@5.16.0`), installs `maps.toml` (640 `root:rustmad`),
  downloads the client assets (`rustmad-maps fetch-assets`: MapLibre, styles, fonts, checked
  by sha256) and enables the service `rustmad_maps`. It does not start it.
- The installer then registers the component in the core (`component_register maps`; the
  token goes into `/usr/local/etc/rustmad/maps.token`, 600 `rustmad`), starts `rustmad_maps`
  and restarts the core.
- Data: `/var/db/rustmad-maps` (`catalog.json`, `selection.json`, `state.json`,
  `tiles/<region>.pmtiles`, `pbf/` and `graph/` with the "Routing" layer, `assets/`). Port 8096 (the core reaches it; browsers go through
  the core at `/c/maps/…`).

Manage: `service rustmad_maps status|restart`; logs in syslog (tag `rustmad_maps`).
