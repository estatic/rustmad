# rustmad-core — FreeBSD template (backends `sylve` and `jail`)

rustmad-core is the rustmad core: UI, REST API, MCP, search (`/search`), ZIM import (`/ingest`), library (`/library` → Kiwix), wiki (`/wiki/*` → Sausagewiki), service status (`/services`).

Russian version: [docs/ru/deploy/rustmad-core/freebsd/README.md](../../../docs/ru/deploy/rustmad-core/freebsd/README.md).

There is no package. Build from this repository in the jail (checked: FreeBSD 15.1, Rust 1.98, build about 2.5 min on 2 cores).

## Requirements

- The jail base matches the host version (15.1). Otherwise `pkg` installs an incompatible `rust`.
- Build: 2 cores, 2 GB of memory, about 2 GB of disk. Run: 1 core and 512 MB are enough; memory grows with the ingest batch.
- The jail reaches the index (Qdrant, unless the disk index is used), Kiwix, Sausagewiki and the embedding provider (Ollama must listen on the LAN, not only on localhost).

## Security

- **Set `api_token`.** Without a token the API is open to everyone who reaches the port (the `Host` check only protects against DNS rebinding in a browser).
- The config with the token: owner `root`, group `rustmad`, mode `640`.
- Keep the client token outside git (for example `~/.config/rustmad/api.token`, mode `600`).

## Files

| File | Where in the jail |
|---|---|
| `rc.d/rustmad` | `/usr/local/etc/rc.d/rustmad` (755) |
| `rustmad.toml.sample` | `/usr/local/etc/rustmad/rustmad.toml` (root:rustmad 640) |

## Recipe

`<J>` is the jail name in the kernel (from `jls`), `<R>` is the jail root.

1. Users, folders, Rust:
   ```sh
   doas pkg -j <J> install -y rust
   doas jexec <J> pw useradd rustmad -d /var/db/rustmad -s /usr/sbin/nologin
   doas jexec <J> pw useradd builder -m -s /bin/sh
   doas jexec <J> install -d -o rustmad -m 750 /var/db/rustmad /var/db/rustmad/library
   ```
2. Source: `git archive --prefix=rustmad/ -o rustmad-src.tgz HEAD`, unpack into `<R>/home/builder/`. Build:
   ```sh
   doas jexec <J> daemon -o /home/builder/build.log -u builder \
       sh -c "cd /home/builder/rustmad && HOME=/home/builder cargo build --release -p rustmad-core"
   ```
3. Install:
   ```sh
   doas install -m 755 <R>/home/builder/rustmad/target/release/rustmad-core <R>/usr/local/bin/rustmad-core
   doas install -d -m 755 <R>/usr/local/etc/rustmad <R>/usr/local/etc/rc.d
   doas install -o root -g $(doas jexec <J> id -g rustmad) -m 640 rustmad.toml <R>/usr/local/etc/rustmad/rustmad.toml
   doas install -m 755 rc.d/rustmad <R>/usr/local/etc/rc.d/rustmad
   doas jexec <J> sysrc rustmad_enable=YES
   doas jexec <J> service rustmad start
   ```
4. Remove the build tools: `doas pkg -j <J> delete -y rust`, `doas rm -rf <R>/home/builder/rustmad/target`.
5. Put ZIM files into `/var/db/rustmad/library` (Kiwix sees the same files, see `deploy/kiwix/freebsd`).

## Check

```sh
T=$(cat ~/.config/rustmad/api.token); A=http://<jail IP>:8090
curl -H "Authorization: Bearer $T" $A/services
curl -X POST -H "Authorization: Bearer $T" -H 'content-type: application/json' \
     -d '{"path":"<file>.zim","collection":"library"}' $A/ingest     # → {"job_id": ...}
curl -H "Authorization: Bearer $T" $A/ingest/<job_id>             # progress
curl -G -H "Authorization: Bearer $T" --data-urlencode 'q=<question>' $A/search
```

Service log: the jail's `/var/log/messages`, tag `rustmad`.
