# rustmad-core — шаблон для FreeBSD (бэкенды `sylve` и `jail`)

rustmad-core — REST API rustmad: поиск (`/search`), импорт ZIM (`/ingest`), библиотека (`/library` → Kiwix), вики (`/wiki/*` → Sausagewiki), состояние служб (`/services`).

Пакета нет. Собираем из этого репозитория в джейле (проверено: FreeBSD 15.1, Rust 1.98, сборка ~2,5 мин на 2 ядрах).

## Требования

- База джейла совпадает по версии с хостом (15.1). Иначе `pkg` ставит несовместимый `rust`.
- Сборка: 2 ядра, 2 ГБ памяти, ~2 ГБ диска. Работа: 1 ядро и 512 МБ хватает; память растёт с пачкой импорта.
- Из джейла доступны Qdrant, Kiwix, Sausagewiki и провайдер эмбеддингов (Ollama слушает LAN, не только localhost).

## Безопасность

- **Задай `api_token`.** Без токена API открыт всем, кто достучится до порта (проверка `Host` защищает только от DNS rebinding в браузере).
- Конфиг с токеном: владелец `root`, группа `rustmad`, права `640`.
- Токен клиента храни вне git (например, `~/.config/rustmad/api.token`, права `600`).

## Файлы

| Файл | Куда в джейле |
|---|---|
| `rc.d/rustmad` | `/usr/local/etc/rc.d/rustmad` (755) |
| `rustmad.toml.sample` | `/usr/local/etc/rustmad/rustmad.toml` (root:rustmad 640) |

## Рецепт

`<J>` — имя джейла в ядре (из `jls`), `<R>` — корень джейла.

1. Пользователи, каталоги, Rust:
   ```sh
   doas pkg -j <J> install -y rust
   doas jexec <J> pw useradd rustmad -d /var/db/rustmad -s /usr/sbin/nologin
   doas jexec <J> pw useradd builder -m -s /bin/sh
   doas jexec <J> install -d -o rustmad -m 750 /var/db/rustmad /var/db/rustmad/library
   ```
2. Исходники: `git archive --prefix=rustmad/ -o rustmad-src.tgz HEAD`, распакуй в `<R>/home/builder/`. Сборка:
   ```sh
   doas jexec <J> daemon -o /home/builder/build.log -u builder \
       sh -c "cd /home/builder/rustmad && HOME=/home/builder cargo build --release -p rustmad-core"
   ```
3. Установка:
   ```sh
   doas install -m 755 <R>/home/builder/rustmad/target/release/rustmad-core <R>/usr/local/bin/rustmad-core
   doas install -d -m 755 <R>/usr/local/etc/rustmad <R>/usr/local/etc/rc.d
   doas install -o root -g $(doas jexec <J> id -g rustmad) -m 640 rustmad.toml <R>/usr/local/etc/rustmad/rustmad.toml
   doas install -m 755 rc.d/rustmad <R>/usr/local/etc/rc.d/rustmad
   doas jexec <J> sysrc rustmad_enable=YES
   doas jexec <J> service rustmad start
   ```
4. Убери инструменты сборки: `doas pkg -j <J> delete -y rust`, `doas rm -rf <R>/home/builder/rustmad/target`.
5. Положи ZIM в `/var/db/rustmad/library` (тот же файл — в Kiwix, см. `deploy/kiwix/freebsd`).

## Проверка

```sh
T=$(cat ~/.config/rustmad/api.token); A=http://<IP джейла>:8090
curl -H "Authorization: Bearer $T" $A/services
curl -X POST -H "Authorization: Bearer $T" -H 'content-type: application/json' \
     -d '{"path":"<файл>.zim","collection":"library"}' $A/ingest     # → {"job_id": ...}
curl -H "Authorization: Bearer $T" $A/ingest/<job_id>             # прогресс
curl -G -H "Authorization: Bearer $T" --data-urlencode 'q=<вопрос>' $A/search
```

Журнал службы: `/var/log/messages` джейла, тег `rustmad`.
