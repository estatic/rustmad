# proxy — nginx с TLS перед rustmad (PLAN-v2 E.2)

Одна точка входа по HTTPS для трёх служб:

| Домен | Служба | Адрес за proxy |
|---|---|---|
| `https://rustmad.home` | rustmad-core (UI, API, MCP) | `127.0.0.1:8090` (в том же джейле; `listen = "127.0.0.1:8090"` в rustmad.toml — прямой порт из LAN закрыт) |
| `https://kiwix.home` | Kiwix | `10.10.0.212:8080` |
| `https://wiki.home` | Sausagewiki | `10.10.0.226:8080` |

nginx работает в джейле rustmad (`$JAIL`, its IP). Все три имени указывают на этот IP.

Что делает конфиг:
- http (80) → 301 на https;
- https без известного имени (в том числе по IP) → соединение закрывается (`444`);
- предел 10 запросов/с на IP (запас 60) → `429`;
- ответы чата идут потоком (`proxy_buffering off`), долгие запросы ждут до 600 с.

Сертификат самоподписанный (решение пользователя). Один сертификат на три имени (SAN), EC P-256, 825 дней.

## Установка

С хоста Sylve. В джейле нет `pkg`, поэтому пакет ставится с хоста в корень джейла:

```sh
P=$(jls -j "$JAIL" path)
doas mkdir -p $P/root/proxy
# скопировать nginx.conf и gen-cert.sh в $P/root/proxy
doas env ASSUME_ALWAYS_YES=yes pkg -r $P install -y nginx
doas jexec "$JAIL" sh /root/proxy/gen-cert.sh          # /usr/local/etc/nginx/tls/home.{crt,key}
doas jexec "$JAIL" install -m 644 /root/proxy/nginx.conf /usr/local/etc/nginx/nginx.conf
doas jexec "$JAIL" nginx -t
doas sysrc -j "$JAIL" nginx_enable=YES
doas jexec "$JAIL" service nginx start </dev/null >/dev/null 2>&1
```

Ядро проверяет заголовок `Host`. Добавьте имя в `/usr/local/etc/rustmad/rustmad.toml` и перезапустите `rustmad`:

```toml
allowed_hosts = ["10.10.0.138", "rustmad.home"]
```

## Доверие к сертификату

Клиент без доверия к сертификату получит ошибку TLS. Публичная часть: `/usr/local/etc/nginx/tls/home.crt`. Её можно раздавать. Ключ `home.key` не покидает джейл.

- **Джейл FreeBSD (ZeroClaw).** Положить сертификат в `/usr/local/share/certs/<имя>.pem` и выполнить `certctl rehash`. Каталог `/usr/local/etc/ssl/certs` certctl не читает (проверено, FreeBSD 15.1).
- **Linux.** `/usr/local/share/ca-certificates/rustmad-home.crt` + `update-ca-certificates` (Debian) или `trust anchor home.crt` (Arch, Fedora).
- **Браузер.** Один раз принять исключение для каждого домена или импортировать `home.crt` в хранилище браузера.
- **curl без DNS:** `curl --cacert home.crt --resolve rustmad.home:443:10.10.0.138 https://rustmad.home/`.

## Домены в OPNsense Unbound

Services → Unbound DNS → Overrides → Host Overrides. Добавить три записи:

| Host | Domain | Type | Value |
|---|---|---|---|
| `rustmad` | `home` | A | `10.10.0.138` |
| `kiwix` | `home` | A | `10.10.0.138` |
| `wiki` | `home` | A | `10.10.0.138` |

Затем **Apply**. Проверка: `drill rustmad.home @10.10.0.1` (или `dig`).

Через API OPNsense (ключ и секрет пользователя API, права Unbound):

```sh
for h in rustmad kiwix wiki; do
  curl -sk -u "$KEY:$SECRET" -H 'Content-Type: application/json' \
    -d "{\"host\":{\"enabled\":\"1\",\"hostname\":\"$h\",\"domain\":\"home\",\"rr\":\"A\",\"server\":\"10.10.0.138\",\"description\":\"rustmad proxy\"}}" \
    https://10.10.0.1/api/unbound/settings/addHostOverride
done
curl -sk -u "$KEY:$SECRET" -X POST https://10.10.0.1/api/unbound/service/reconfigure
```

Пока записей нет, джейл ZeroClaw резолвит имена через `/etc/hosts`:
`10.10.0.138 rustmad.home kiwix.home wiki.home`.

## Проверка

```sh
for u in https://rustmad.home/ https://kiwix.home/ https://wiki.home/; do
  curl -s --cacert home.crt -o /dev/null -w "%{http_code} $u\n" $u
done
curl -s -o /dev/null -w "%{http_code} %{redirect_url}\n" http://rustmad.home/   # 301 → https
```
