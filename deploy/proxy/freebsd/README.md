# proxy — nginx with TLS in front of rustmad (FreeBSD)

Russian version: [docs/ru/deploy/proxy/freebsd/README.md](../../../docs/ru/deploy/proxy/freebsd/README.md).

One HTTPS entry point for three services:

| Domain | Service | Address behind the proxy |
|---|---|---|
| `https://rustmad.home` | rustmad-core (UI, API, MCP) | `127.0.0.1:8090` (same jail; `listen = "127.0.0.1:8090"` in rustmad.toml — no direct port on the LAN) |
| `https://kiwix.home` | Kiwix | `<Kiwix jail IP>:8080` |
| `https://wiki.home` | Sausagewiki | `<Sausagewiki jail IP>:8080` |

nginx runs in the rustmad core jail (`$JAIL` below, `<core IP>` its address). All three names point to this IP.

What the config does:
- http (80) → 301 to https;
- https without a known name (including by IP) → the connection is closed (`444`);
- a limit of 10 requests/s per IP (burst 60) → `429`;
- chat answers stream (`proxy_buffering off`); long requests wait up to 600 s;
- the wiki pages get the rustmad menu bar: a `sub_filter` inserts `<script src="https://rustmad.home/static/wiki-bar.js">`, and the core serves the bar in the current language.

The certificate is self-signed. One certificate for the three names (SAN), EC P-256, 825 days.

## Install

From the host. The jail has no `pkg`, so the package is installed from the host into the jail root:

```sh
P=$(jls -j "$JAIL" path)
doas mkdir -p $P/root/proxy
# copy nginx.conf and gen-cert.sh into $P/root/proxy
doas env ASSUME_ALWAYS_YES=yes pkg -r $P install -y nginx
doas jexec "$JAIL" sh /root/proxy/gen-cert.sh          # /usr/local/etc/nginx/tls/home.{crt,key}
doas jexec "$JAIL" install -m 644 /root/proxy/nginx.conf /usr/local/etc/nginx/nginx.conf
doas jexec "$JAIL" nginx -t
doas sysrc -j "$JAIL" nginx_enable=YES
doas jexec "$JAIL" service nginx start </dev/null >/dev/null 2>&1
```

The core checks the `Host` header. Add the name to `/usr/local/etc/rustmad/rustmad.toml` and restart `rustmad`:

```toml
allowed_hosts = ["<core IP>", "rustmad.home"]
```

## Trusting the certificate

A client that does not trust the certificate gets a TLS error. The public part is `/usr/local/etc/nginx/tls/home.crt`; you can hand it out. The key `home.key` never leaves the jail.

- **FreeBSD jail (ZeroClaw).** Put the certificate into `/usr/local/share/certs/<name>.pem` and run `certctl rehash`. certctl does not read `/usr/local/etc/ssl/certs` (checked on FreeBSD 15.1).
- **Linux.** `/usr/local/share/ca-certificates/rustmad-home.crt` + `update-ca-certificates` (Debian) or `trust anchor home.crt` (Arch, Fedora).
- **Browser.** Accept the exception once per domain, or import `home.crt` into the browser store.
- **curl without DNS:** `curl --cacert home.crt --resolve rustmad.home:443:<core IP> https://rustmad.home/`.

## Domains in OPNsense Unbound

Services → Unbound DNS → Overrides → Host Overrides. Add three records:

| Host | Domain | Type | Value |
|---|---|---|---|
| `rustmad` | `home` | A | `<core IP>` |
| `kiwix` | `home` | A | `<core IP>` |
| `wiki` | `home` | A | `<core IP>` |

Then **Apply**. Check: `drill rustmad.home @<router IP>` (or `dig`).

Through the OPNsense API (key and secret of an API user with Unbound rights):

```sh
for h in rustmad kiwix wiki; do
  curl -sk -u "$KEY:$SECRET" -H 'Content-Type: application/json' \
    -d "{\"host\":{\"enabled\":\"1\",\"hostname\":\"$h\",\"domain\":\"home\",\"rr\":\"A\",\"server\":\"<core IP>\",\"description\":\"rustmad proxy\"}}" \
    https://<router IP>/api/unbound/settings/addHostOverride
done
curl -sk -u "$KEY:$SECRET" -X POST https://<router IP>/api/unbound/service/reconfigure
```

Until the records exist, a jail can resolve the names through `/etc/hosts`:
`<core IP> rustmad.home kiwix.home wiki.home`.

## Check

```sh
for u in https://rustmad.home/ https://kiwix.home/ https://wiki.home/; do
  curl -s --cacert home.crt -o /dev/null -w "%{http_code} $u\n" $u
done
curl -s -o /dev/null -w "%{http_code} %{redirect_url}\n" http://rustmad.home/   # 301 → https
```
