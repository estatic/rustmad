# Sausagewiki — шаблон для FreeBSD (бэкенды `sylve` и `jail`)

Sausagewiki — правимая вики (Rust, SQLite, GPLv3). rustmad-core проксирует её на `/wiki/*`. Линковки нет: вики — отдельная программа в своём джейле.

Пакета во FreeBSD нет. Собираем из исходников: https://github.com/maghoff/sausagewiki (проверено на коммите `b034dcf`, 2023-06-21, Rust 1.98).

## Безопасность

- **У Sausagewiki нет аутентификации.** Кто достучался до порта — тот правит вики.
- Служба слушает `127.0.0.1` по умолчанию. IP джейла задай явно (`sausagewiki_address`).
- Закрой порт для всех, кроме rustmad-core (pf). Правило ставит установщик (Фаза 4).
- Флаг `--trust-identity` не включай. rustmad-core не пересылает `X-Identity`, `Authorization`, `Cookie`.

## Требования

- База джейла **совпадает по версии с хостом** (сейчас 15.1-RELEASE). `pkg` ставит пакеты для версии хоста; на базе 15.0 `cargo` не запускается (`FBSD_1.9 required`).
- Для сборки: 2 ядра, 2 ГБ памяти, ~3 ГБ диска. После сборки `rust` можно удалить.

## Файлы

| Файл | Куда в джейле |
|---|---|
| `rc.d/sausagewiki` | `/usr/local/etc/rc.d/sausagewiki` (права 755) |

## Рецепт

`<J>` — имя джейла в ядре (из `jls`), `<R>` — корень джейла.

1. Поставь Rust и создай пользователей:
   ```sh
   doas pkg -j <J> install -y rust
   doas jexec <J> pw useradd sausagewiki -d /var/db/sausagewiki -s /usr/sbin/nologin
   doas jexec <J> pw useradd builder -m -s /bin/sh
   ```
2. Положи исходники в `<R>/home/builder/src-sw` и собери от `builder` (долго, используй `daemon`):
   ```sh
   doas jexec <J> daemon -o /home/builder/build.log -u builder \
       sh -c "cd /home/builder/src-sw && HOME=/home/builder cargo build --release"
   ```
3. Поставь бинарник и скрипт службы:
   ```sh
   doas install -m 755 <R>/home/builder/src-sw/target/release/sausagewiki <R>/usr/local/bin/sausagewiki
   doas install -d <R>/usr/local/etc/rc.d
   doas install -m 755 rc.d/sausagewiki <R>/usr/local/etc/rc.d/sausagewiki
   ```
4. Включи службу на IP джейла:
   ```sh
   doas jexec <J> sysrc sausagewiki_enable=YES sausagewiki_address=<IP джейла> sausagewiki_port=8080
   doas jexec <J> service sausagewiki start
   ```
   База `wiki.db` создаётся сама в `/var/db/sausagewiki/`.
5. Убери инструменты сборки: `doas pkg -j <J> delete -y rust`, `doas rm -rf <R>/home/builder/src-sw/target`.
6. Проверь: `curl http://<IP джейла>:8080/` — главная страница вики.
7. В `rustmad.toml`: `wiki_url = "http://<IP джейла>:8080"`. Тогда `/wiki/` в rustmad-core открывает вики.

## Резервная копия

Всё состояние — один файл `/var/db/sausagewiki/wiki.db` (SQLite). Снимок ZFS джейла или `sqlite3 wiki.db .backup` достаточно.
