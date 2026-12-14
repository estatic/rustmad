# rustmad FreeBSD installer

One command on a FreeBSD host brings up the rustmad services in jails, writes `rustmad.toml` and prints a report. For Docker Compose and local services see [docs/install.md](../docs/install.md).

Russian version: [docs/ru/installer/README.md](../docs/ru/installer/README.md).

## Running

Run it on a FreeBSD host from a clone of the repository, as a user with `doas` or as root:

```sh
sh installer/install.sh                 # install: bsddialog dialogs
sh installer/install.sh status          # services, environments, addresses
sh installer/install.sh add kiwix       # add a service
sh installer/install.sh remove kiwix    # remove a service (confirm with the service name)
```

Without dialogs:

```sh
sh installer/install.sh --yes --backend=sylve --index=qdrant --services=qdrant,kiwix,sausagewiki,core \
    --provider-url=http://10.10.0.143:11434 --provider-model=qwen3:8b
sh installer/install.sh remove kiwix --yes --confirm=kiwix
```

| Flag | Meaning |
|---|---|
| `--backend=sylve\|jail` | backend; default `sylve` if Sylve is installed and running |
| `--services=a,b` | services: `qdrant`, `llm`, `kiwix`, `sausagewiki`, `core`, `sync` ([node sync](../docs/sync.md)) |
| `--index=disk\|qdrant` | search index ([docs/disk-index.md](../docs/disk-index.md)): `disk` — low memory, slower search; `qdrant` — fast, several GB of RAM. Without the flag — a dialog; with `--yes` — the current index, else `disk`. A change on an existing core starts the migration (see below) |
| `--provider=local` | local LLM (`ollama` in its own jail) instead of an external one |
| `--provider-url=`, `--provider-model=` | external LLM provider (OpenAI-compatible) |
| `--zeroclaw-url=` | ZeroClaw address; the token only via `ZEROCLAW_TOKEN` in the environment or the dialog |
| `--no-reuse` | do not reuse services found on the host; create new ones |
| `--lang=ru\|en\|pl\|de` | application language (`[ui] lang`); without the flag — the first install question; with `--yes` — the previous value from `rustmad.toml`, else `en`. pl and de show English texts for now |
| `--yes`, `--confirm=<svc>` | no dialogs; removal with `--yes` needs `--confirm` |

Exit codes: 0 — success, 1 — error, 2 — argument error, 3 — refused to protect data.

The installer messages are in English.

## Services and dependencies

Install order: `qdrant` → `llm` → `kiwix` → `sausagewiki` → `core`. `core` needs `qdrant` only with `--index=qdrant`. Nginx (TLS, `*.home`) goes into the `core` jail.

### Changing the search index

Run the installer with the other `--index` on a host with the core. The installer does not
wait: in the core jail it starts `rustmad-core migrate-index --from-qdrant|--to-qdrant --switch`
in the background (log `/var/db/rustmad/migrate.log`); millions of points take hours to days.
When the quality gate passes, the command writes `[index] backend` and the core restarts; when
it fails, the core stays on the old index. `--index=qdrant` creates the Qdrant jail first and
points `qdrant_url` at it, and stops the core for the migration (the disk index is one process per database): search is offline until the migration ends. `--index=disk` never removes a Qdrant jail: the report marks it
unused. `status` shows the current index.

The installer finds an existing service by name: its own environment `rustmad-<svc>` or a legacy name (`qdrant`, `kiwix`, `sausagewiki`, `rustmad`). It offers to reuse what it finds.

The installer does not create ZeroClaw. It only asks for the address and token of a running ZeroClaw.

## Backends

- **`sylve`** — a jail through the Sylve HTTP API (`https://127.0.0.1:8181/api`), visible in the Sylve UI. Sylve user: `rustmad`. The password is read from `~/.config/rustmad/sylve.pass` (variable `RUSTMAD_SYLVE_PASS_FILE`). The FreeBSD base is picked by the host version. If it is missing, download `base.txz` in Sylve: Utilities → Downloads.
- **`jail`** — a native jail: ZFS `<pool>/rustmad/<svc>`, `/etc/jail.conf.d/rustmad-<svc>.conf`, vnet + epair on the host bridge, DHCP. Sylve does not see such a jail. The installer restores the original `jail_enable` value when the last rustmad jail is removed.

## Data protection and secrets

- Only environments the installer created are removed: the name `rustmad-*` and an entry in the journal `/var/db/rustmad-installer/created`. Otherwise — refusal with code 3.
- The Sylve password and JWT never appear in process arguments: the request body is a file with mode 600, the header goes through `curl`'s stdin.
- The `rustmad.toml` tokens are created once (`openssl rand -hex 32`). Master copy: `~/.config/rustmad/rustmad.toml` (600). In the jail it is installed as `root:rustmad 640`. The report does not print the values.
- Templates do not write into the jail root from the host. All file operations run inside the jail (`jexec`); files go through stdin. Reason: a Rust build runs third-party code as the `builder` user.
- Qdrant, Kiwix, Sausagewiki and the local ollama listen on the LAN without authentication. The installer sets up no packet filter.

## Components and MQTT

Component protocol: [docs/component-contract.md](../docs/component-contract.md). Functions: `lib/components.sh`.

- `--mqtt-host=HOST` — the `[mqtt]` section in `rustmad.toml` (host, port 1883, user `rustmad`, password). Password: `MQTT_PASSWORD` from the environment, the previous one from `rustmad.toml`, a dialog without echo, or a new one (`openssl rand`). The password is never printed.
- `--mqtt-jail=JAIL` (only with `--mqtt-host`) — `mqtt_account`: the `rustmad` user in the broker's `password_file` and the ACL `user rustmad` / `topic readwrite rustmad/#`, then `service mosquitto reload`. The broker is shared (for example with a Home Assistant bridge): other lines are not changed; own lines are added once. Without the flag — a dialog question (default "no"); with `--yes` the broker is not changed.
  - The password goes into the jail through stdin; `mosquitto_passwd -U` hashes it in a temporary file. The password is not in argv.
  - No `password_file` or `acl_file` in `mosquitto.conf` — refusal: the installer does not change broker settings.
- `component_register <id> <base_url>` (called by a component's service installer, for example `maps`): a new token (`openssl rand -hex 32`), an entry in `/usr/local/etc/rustmad/components.toml` in the core jail (640 `root:rustmad`; an old `<id>` entry is replaced), the token into the component's file (`COMPONENT_JAIL`, `COMPONENT_TOKEN_FILE`, 600). The token is not printed and not in argv. The core reads the registry at start: restart `rustmad` after the write.
- Service `maps` (`--services=maps`, needs `--mqtt-host` or `[mqtt]` in `rustmad.toml`; refused before any jail is created otherwise): jail with `rustmad-maps` and the VersaTiles CLI (template `deploy/rustmad-maps/freebsd/provision.sh`), `maps.toml` with `token_file`, `component_register maps http://<jail>:8096` (the token goes into the maps jail), then `service rustmad_maps start` and a core restart. nginx gives `/c/maps/public/` (tiles) a larger burst.
- `component_unregister <id>` — removes the entry; publishes an empty retained manifest (`mosquitto_pub -r -n -t rustmad/components/<id>/manifest`) from the broker jail; the password is in the `mosquitto_pub` settings file (`XDG_CONFIG_HOME`), not in argv.

## Web search (SearXNG)

- `--searxng-url=URL` — `[web] searxng_url` in `rustmad.toml`; a re-run without the flag keeps the address; `off` removes the section. A quote or backslash in the address — refusal (code 2).
- `lib/searxng.sh`: `searxng_settings <sample> <address> <port>` — settings from the package sample (`/usr/local/etc/searxng.yml.sample`; `use_default_settings` does not work in the FreeBSD package): address, port, a new `secret_key` (not printed), `limiter: false`, the `json` format. The SearXNG package (`py312-searxng-devel`) is installed by hand, with the user's consent, because it is third-party code.

## Tests

```sh
sh installer/tests/run.sh
```

The tests are `sh` scripts with fake programs in `PATH` and a `mock` driver. No host is needed. They pass in FreeBSD `/bin/sh` and in bash. Style check: `cd installer && shellcheck -s sh install.sh lib/*.sh lib/backend/*.sh tests/*.sh`.

## Design decisions

- Driver functions take the environment name (`rustmad-<svc>`), not the service name: so refusing to remove a foreign `qdrant` is a name check.
- Sylve: the FreeBSD base is picked by the host version (the first one in the list is 15.0, and cargo from a 15.1 host does not work in it). A stop right after a start answers 409 — the driver waits and retries. Sylve leaves the epair of a removed jail on the bridge — the driver removes it by its description `(<name>) (<ctid>)`. Sylve limits are lifted for `core` and `llm`.
- jail: the original `jail_enable` is remembered and restored when the last rustmad environment is gone; with `jail_enable=YES` and an empty `jail_list` — refusal. `bpf` is opened only for its own environment (`exec.created`): devfs rule 5 on FreeBSD 15 hides it, and DHCP does not work.
- The installer journal is written before the environment is created: an interrupted creation can be removed.
- The shared core library is mounted only into its own Kiwix jail. `/etc/fstab` is not used: a path inside the jail can be swapped for a link, and `fstab` mounts without checks and stops the boot on failure. Mounts are recorded in the journal `/var/db/rustmad-installer/shares`. At boot the host script `rc.d/rustmad_shares` (`/usr/local/libexec/rustmad-shares.sh`) mounts them before the jails start, with a `realpath` check of source and destination. A failure goes to syslog and does not stop the boot.
- Remaining risk: during install (jails already running) there is a short window between the `realpath` check and `mount`. Swapping the path in that window needs an already compromised, active jail service.
- Templates run with a clean environment (`env -i`); the ZeroClaw token is not exported.
- The local ollama listens on the LAN without a password, like Ollama and Qdrant elsewhere (no packet filter).

## Deferred

- The report says "created" before the service answers (Kiwix takes about 2 s to come up).
- A Sylve password with a tab or a newline breaks the login JSON; the TUI has no Sylve password field.
- Spaces in share paths are not escaped.
- jail backend: a 120 s wait for a foreign jail without a config; `_free_epair` does not see epairs in foreign configs; an epair stays if the start failed after prestart.
- `add kiwix|sausagewiki` after the core install does not update `rustmad.toml`; `remove qdrant|llm` does not check the core dependency; with `--yes` running services found on the host are reused without a question.
- A re-run of the sausagewiki template installs and removes rust without need.
