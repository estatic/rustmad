# Sausagewiki — FreeBSD template (backends `sylve` and `jail`)

Sausagewiki is an editable wiki (Rust, SQLite, GPLv3). rustmad-core proxies it at `/wiki/*`. There is no linking: the wiki is a separate program in its own jail.

Russian version: [docs/ru/deploy/sausagewiki/freebsd/README.md](../../../docs/ru/deploy/sausagewiki/freebsd/README.md).

FreeBSD has no package. Build from source: https://github.com/maghoff/sausagewiki (checked at commit `b034dcf`, 2023-06-21, Rust 1.98).

## Security

- **Sausagewiki has no authentication.** Whoever reaches the port can edit the wiki.
- The service listens on `127.0.0.1` by default. Set the jail IP explicitly (`sausagewiki_address`).
- Close the port to everyone except rustmad-core (pf).
- Do not turn on `--trust-identity`. rustmad-core does not forward `X-Identity`, `Authorization`, `Cookie`.

## Requirements

- The jail base **matches the host version** (now 15.1-RELEASE). `pkg` installs packages for the host version; on a 15.0 base `cargo` does not start (`FBSD_1.9 required`).
- For the build: 2 cores, 2 GB of memory, about 3 GB of disk. You can remove `rust` after the build.

## Files

| File | Where in the jail |
|---|---|
| `rc.d/sausagewiki` | `/usr/local/etc/rc.d/sausagewiki` (mode 755) |

## Recipe

`<J>` is the jail name in the kernel (from `jls`), `<R>` is the jail root.

1. Install Rust and create the users:
   ```sh
   doas pkg -j <J> install -y rust
   doas jexec <J> pw useradd sausagewiki -d /var/db/sausagewiki -s /usr/sbin/nologin
   doas jexec <J> pw useradd builder -m -s /bin/sh
   ```
2. Put the source into `<R>/home/builder/src-sw` and build as `builder` (slow; use `daemon`):
   ```sh
   doas jexec <J> daemon -o /home/builder/build.log -u builder \
       sh -c "cd /home/builder/src-sw && HOME=/home/builder cargo build --release"
   ```
3. Install the binary and the service script:
   ```sh
   doas install -m 755 <R>/home/builder/src-sw/target/release/sausagewiki <R>/usr/local/bin/sausagewiki
   doas install -d <R>/usr/local/etc/rc.d
   doas install -m 755 rc.d/sausagewiki <R>/usr/local/etc/rc.d/sausagewiki
   ```
4. Turn the service on at the jail IP:
   ```sh
   doas jexec <J> sysrc sausagewiki_enable=YES sausagewiki_address=<jail IP> sausagewiki_port=8080
   doas jexec <J> service sausagewiki start
   ```
   The database `wiki.db` is created in `/var/db/sausagewiki/` by itself.
5. Remove the build tools: `doas pkg -j <J> delete -y rust`, `doas rm -rf <R>/home/builder/src-sw/target`.
6. Check: `curl http://<jail IP>:8080/` — the wiki home page.
7. In `rustmad.toml`: `wiki_url = "http://<jail IP>:8080"`. Then `/wiki/` in rustmad-core opens the wiki.

## Backup

All state is one file, `/var/db/sausagewiki/wiki.db` (SQLite). A ZFS snapshot of the jail or `sqlite3 wiki.db .backup` is enough.
