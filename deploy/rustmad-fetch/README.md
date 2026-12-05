# rustmad-fetch — the download queue

Every download of rustmad runs here, one at a time
([design](../../docs/superpowers/specs/2026-12-02-fetch-design.md),
[MQTT topics](../../docs/component-contract.md)). It comes with any component: the
installer adds it in every mode.

- Docker: service `fetch` (`deploy/docker/fetch.Dockerfile`), storage = the install's `data/`.
- Local: `target/release/rustmad-fetch <dir>/fetch.toml`, storage = `<dir>/data`.
- FreeBSD: jail `rustmad-fetch` (`freebsd/provision.sh`), each component's data folder is
  mounted read-write (nullfs) at `/var/db/rustmad-fetch/data/<component>`; the `rustmad`
  user has the same uid in both jails.

`fetch.toml`: `requesters` lists the components that may ask (others are refused);
`[[credentials]]` holds logins for ftp/sftp/scp/http hosts (secrets in files, mode 600;
`schemes` names plain-text schemes such as `ftp` explicitly).
