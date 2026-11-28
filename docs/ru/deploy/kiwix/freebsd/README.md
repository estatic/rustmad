# Kiwix — шаблон для FreeBSD (бэкенды `sylve` и `jail`)

Служба `kiwix-serve` раздаёт библиотеку ZIM. rustmad-core читает её каталог (`GET /library`) и даёт переход к статьям (`GET /library/<книга>/<путь>` → 302 на Kiwix).

Пакет `www/kiwix-tools` не ставит rc-скрипт. Скрипт службы — `rc.d/kiwix_serve` (на `daemon(8)`, с перезапуском).

## Файлы

| Файл | Куда в джейле |
|---|---|
| `rc.d/kiwix_serve` | `/usr/local/etc/rc.d/kiwix_serve` (права 755) |

## Рецепт

Джейл создаётся по рецепту `research/10-sylve-jail-automation.md` (бэкенд `sylve`) или через `jail(8)` (бэкенд `jail`). Ниже `<J>` — имя джейла в ядре (из `jls`).

1. Поставь пакет:
   ```sh
   doas pkg -j <J> install -y kiwix-tools
   ```
2. Создай пользователя службы и каталоги:
   ```sh
   doas jexec <J> pw useradd kiwix -d /var/db/kiwix -s /usr/sbin/nologin
   doas jexec <J> install -d -o kiwix /var/db/kiwix /var/db/kiwix/zim
   ```
3. Положи ZIM в `/var/db/kiwix/zim` (или подключи каталог хоста через `nullfs`, только чтение).
4. Собери библиотеку:
   ```sh
   doas jexec -U kiwix <J> sh -c 'for f in /var/db/kiwix/zim/*.zim; do kiwix-manage /var/db/kiwix/library.xml add "$f"; done'
   ```
5. Поставь скрипт службы и включи её:
   ```sh
   doas cp rc.d/kiwix_serve <корень джейла>/usr/local/etc/rc.d/kiwix_serve
   doas chmod 755 <корень джейла>/usr/local/etc/rc.d/kiwix_serve
   doas jexec <J> sysrc kiwix_serve_enable=YES kiwix_serve_port=8080
   doas jexec <J> service kiwix_serve start
   ```
6. Проверь: `curl http://<IP джейла>:8080/catalog/v2/entries?count=-1` — лента Atom с книгами.
7. В `rustmad.toml`: `kiwix_url = "http://<IP джейла>:8080"`.

Новый ZIM: шаг 4 для одного файла. `--monitorLibrary` перечитывает `library.xml` сам, перезапуск не нужен.

## Проверка службы

- `service kiwix_serve status` — pid надзирающего `daemon(8)`.
- `GET /services` в rustmad-core: `kiwix` — `up`.

## Общая библиотека с rustmad (v3 G.4)

ZIM, загруженные через UI rustmad, попадают в Kiwix без ssh.

1. Библиотека rustmad смонтирована в джейл Kiwix только для чтения (строка в `/etc/fstab` хоста, `late`):
   ```
   /zroot/sylve/jails/115/var/db/rustmad/library  /zroot/sylve/jails/113/var/db/kiwix/shared  nullfs  ro,late  0  0
   ```
2. `kiwix-sync.sh` → `/usr/local/libexec/kiwix-sync.sh` в джейле Kiwix. Cron джейла (`/etc/cron.d/kiwix-sync`):
   ```
   * * * * * kiwix /usr/local/libexec/kiwix-sync.sh
   ```
   Скрипт регистрирует новые `.zim` штатным `kiwix-manage` (полные метаданные). Книга с тем же именем файла, уже записанная в `library.xml`, пропускается. `kiwix-serve --monitorLibrary` подхватывает изменения сам.
3. Проверка скрипта без Kiwix: `sh deploy/kiwix/freebsd/test-kiwix-sync.sh`.

Права: uid 1001 — `rustmad` в джейле rustmad и `kiwix` в джейле Kiwix, поэтому Kiwix читает каталог как владелец. При пересоздании джейлов проверьте uid или дайте каталогу `o+rx`.
Бэкапы: `/etc/fstab.bak-pre-g4`, `library.xml.bak-pre-g4`.
