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
