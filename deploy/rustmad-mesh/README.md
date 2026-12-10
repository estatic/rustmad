# rustmad-mesh — deploy files

The mesh BBS service. User guide: [docs/mesh-bbs.md](../../docs/mesh-bbs.md).

- `freebsd/provision.sh` — builds the binary in the jail, installs `mesh.toml` (640 root:rustmad) and the rc.d script; `installer/install.sh` calls it.
- `freebsd/rc.d/rustmad_mesh` — the service (`daemon`, syslog tag `rustmad_mesh`).
- Docker: `deploy/docker/mesh.Dockerfile`.

Example `mesh.toml`:

```toml
listen = "0.0.0.0:8098"
base_url = "http://mesh.example:8098"     # address the core uses for this component
token_file = "/usr/local/etc/rustmad/mesh.token"
state_dir = "/var/db/rustmad-mesh"         # settings.json, bbs.log

[core]
url = "https://rustmad.home"
token_file = "/usr/local/etc/rustmad/mesh-core.token"   # same token as [mesh] token_file of the core
ca_file = "/usr/local/etc/rustmad/home.crt"             # only for a self-signed https core

[node]
transport = "http"
http_url = "http://meshtastic.local"

[mqtt]                                     # optional: presence and events
host = "mqtt.example"
user = "rustmad"
password = "..."
```

## USB serial

```toml
[node]
transport = "serial"
serial_path = "/dev/cuaU0"     # FreeBSD; /dev/ttyACM0 or /dev/ttyUSB0 on Linux
```

The service opens the device at 115200 baud in raw mode and reopens it after
every link loss. The user `rustmad` needs read and write access to it.

In a jail the device is hidden by devfs. The jail needs a devfs ruleset that
unhides `cuaU*` (and gives group `rustmad` access), and `devfs_ruleset` of the
jail must name that ruleset. Jails here are managed only through Sylve: it is
not yet checked whether Sylve can set a devfs ruleset for a jail. Do not edit
`/etc/devfs.rules` or the jail config by hand. Until this is settled, use the
HTTP link or run the service on a host that has the device.
