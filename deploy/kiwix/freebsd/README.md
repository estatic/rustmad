# Kiwix — FreeBSD template (backends `sylve` and `jail`)

The `kiwix-serve` service serves the ZIM library. rustmad-core reads its catalog (`GET /library`) and links to articles (`GET /library/<book>/<path>` → 302 to Kiwix).

Russian version: [docs/ru/deploy/kiwix/freebsd/README.md](../../../docs/ru/deploy/kiwix/freebsd/README.md).

The `www/kiwix-tools` package has no rc script. The service script is `rc.d/kiwix_serve` (on `daemon(8)`, with restart).

## Files

| File | Where in the jail |
|---|---|
| `rc.d/kiwix_serve` | `/usr/local/etc/rc.d/kiwix_serve` (mode 755) |
| `kiwix-sync.sh` | `/usr/local/libexec/kiwix-sync.sh` |

## Recipe

The installer (`installer/install.sh`) does these steps. By hand: create the jail in Sylve (backend `sylve`) or with `jail(8)` (backend `jail`). Below, `<J>` is the jail name in the kernel (from `jls`).

1. Install the package:
   ```sh
   doas pkg -j <J> install -y kiwix-tools
   ```
2. Create the service user and folders:
   ```sh
   doas jexec <J> pw useradd kiwix -d /var/db/kiwix -s /usr/sbin/nologin
   doas jexec <J> install -d -o kiwix /var/db/kiwix /var/db/kiwix/zim
   ```
3. Put ZIM files into `/var/db/kiwix/zim` (or mount a host folder with `nullfs`, read-only).
4. Build the library:
   ```sh
   doas jexec -U kiwix <J> sh -c 'for f in /var/db/kiwix/zim/*.zim; do kiwix-manage /var/db/kiwix/library.xml add "$f"; done'
   ```
5. Install the service script and turn the service on:
   ```sh
   doas cp rc.d/kiwix_serve <jail root>/usr/local/etc/rc.d/kiwix_serve
   doas chmod 755 <jail root>/usr/local/etc/rc.d/kiwix_serve
   doas jexec <J> sysrc kiwix_serve_enable=YES kiwix_serve_port=8080
   doas jexec <J> service kiwix_serve start
   ```
6. Check: `curl http://<jail IP>:8080/catalog/v2/entries?count=-1` — an Atom feed with the books.
7. In `rustmad.toml`: `kiwix_url = "http://<jail IP>:8080"`.

A new ZIM: step 4 for one file. `--monitorLibrary` re-reads `library.xml` itself; no restart is needed.

## Service check

- `service kiwix_serve status` — the pid of the supervising `daemon(8)`.
- `GET /services` in rustmad-core: `kiwix` is `up`.

## Library shared with rustmad

ZIM files uploaded through the rustmad UI reach Kiwix without ssh.

1. The rustmad library is mounted read-only into the Kiwix jail at `/var/db/kiwix/shared` (nullfs). The installer records the mount in `/var/db/rustmad-installer/shares`; at boot the host script `rc.d/rustmad_shares` mounts it before the jails start (see [installer/README.md](../../../installer/README.md)).
2. `kiwix-sync.sh` → `/usr/local/libexec/kiwix-sync.sh` in the Kiwix jail. The jail cron (`/etc/cron.d/kiwix-sync`):
   ```
   * * * * * kiwix /usr/local/libexec/kiwix-sync.sh
   ```
   The script registers new `.zim` files with the standard `kiwix-manage` (full metadata). A book with the same file name already in `library.xml` is skipped. `kiwix-serve --monitorLibrary` picks up the changes itself.
3. Test the script without Kiwix: `sh deploy/kiwix/freebsd/test-kiwix-sync.sh`.

Permissions: uid 1001 is `rustmad` in the rustmad jail and `kiwix` in the Kiwix jail, so Kiwix reads the folder as its owner. When you re-create the jails, check the uids or give the folder `o+rx`.

The Docker and local modes use the same sync script through `deploy/docker/kiwix-entrypoint.sh`.
