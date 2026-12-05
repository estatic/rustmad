# Установщик rustmad (PLAN-v4)

Одна команда на хосте FreeBSD поднимает службы rustmad в джейлах, пишет `rustmad.toml` и печатает отчёт.

## Запуск

Запускайте на хосте FreeBSD из клона репозитория, от пользователя с `doas` или от root:

```sh
sh installer/install.sh                 # установка: диалоги bsddialog
sh installer/install.sh status          # службы, среды, адреса
sh installer/install.sh add kiwix       # добавить службу
sh installer/install.sh remove kiwix    # удалить службу (подтверждение — имя службы)
```

Без диалогов:

```sh
sh installer/install.sh --yes --backend=sylve --index=qdrant --services=qdrant,kiwix,sausagewiki,core \
    --provider-url=http://10.10.0.143:11434 --provider-model=qwen3:8b
sh installer/install.sh remove kiwix --yes --confirm=kiwix
```

| Флаг | Смысл |
|---|---|
| `--backend=sylve\|jail` | бэкенд; по умолчанию `sylve`, если Sylve установлен и запущен |
| `--services=a,b` | службы: `qdrant`, `llm`, `kiwix`, `sausagewiki`, `core` |
| `--index=disk\|qdrant` | поисковый индекс ([docs/ru/disk-index.md](../disk-index.md)): `disk` — мало памяти, поиск медленнее; `qdrant` — быстро, нужно несколько ГБ RAM. Без флага — вопрос; при `--yes` — текущий индекс, иначе `disk`. Смена на готовой системе запускает переезд (ниже) |
| `--provider=local` | локальная LLM (`ollama` в своём джейле) вместо внешней |
| `--provider-url=`, `--provider-model=` | внешний провайдер LLM (OpenAI-совместимый) |
| `--zeroclaw-url=` | адрес ZeroClaw; токен — только `ZEROCLAW_TOKEN` в окружении или диалог |
| `--no-reuse` | не переиспользовать найденные службы, создать свои |
| `--lang=ru\|en\|pl\|de` | язык приложения (`[ui] lang`); без флага — первый вопрос установки; при `--yes` — прежний из `rustmad.toml`, иначе `ru`. pl и de пока с английскими текстами |
| `--yes`, `--confirm=<svc>` | без диалогов; удаление при `--yes` требует `--confirm` |

Коды выхода: 0 — успех, 1 — ошибка, 2 — ошибка аргументов, 3 — отказ по защите данных.

## Службы и зависимости

Порядок установки: `qdrant` → `llm` → `kiwix` → `sausagewiki` → `core`. `core` требует `qdrant` только при `--index=qdrant`. Nginx (TLS, `*.home`) ставится в джейл `core`.

### Смена поискового индекса

Запустите установщик с другим `--index` на хосте с ядром. Установщик не ждёт: в джейле ядра он
запускает в фоне `rustmad-core migrate-index --from-qdrant|--to-qdrant --switch` (лог
`/var/db/rustmad/migrate.log`); миллионы точек — от часов до суток. Порог качества пройден —
команда пишет `[index] backend`, ядро перезапускается; не пройден — ядро остаётся на старом
индексе. `--index=qdrant` сначала создаёт джейл Qdrant и направляет на него `qdrant_url` и останавливает ядро на время переезда (дисковый индекс — один процесс на базу): поиск недоступен до конца переезда.
`--index=disk` джейл Qdrant не удаляет: в отчёте он помечен как неиспользуемый. `status`
показывает текущий индекс.

Существующую службу установщик находит по имени: своя среда `rustmad-<svc>` или прежнее имя (`qdrant`, `kiwix`, `sausagewiki`, `rustmad`). Найденную он предлагает переиспользовать.

ZeroClaw установщик не создаёт. Он только спрашивает адрес и токен работающего ZeroClaw.

## Бэкенды

- **`sylve`** — джейл через HTTP API Sylve (`https://127.0.0.1:8181/api`), виден в UI Sylve. Пользователь Sylve — `rustmad`. Пароль читается из `~/.config/rustmad/sylve.pass` (переменная `RUSTMAD_SYLVE_PASS_FILE`). База FreeBSD подбирается по версии хоста. Если её нет — скачайте `base.txz` в Sylve: Utilities → Downloads.
- **`jail`** — нативный джейл: ZFS `<пул>/rustmad/<svc>`, `/etc/jail.conf.d/rustmad-<svc>.conf`, vnet + epair на мосту хоста, DHCP. В Sylve такой джейл не виден. Исходное значение `jail_enable` установщик возвращает, когда удалён последний джейл rustmad.

## Защита данных и секреты

- Удаляются только среды, которые создал установщик: имя `rustmad-*` и запись в журнале `/var/db/rustmad-installer/created`. Иначе — отказ с кодом 3.
- Пароль Sylve и JWT не попадают в аргументы процессов: тело запроса — файл 600, заголовок — stdin `curl`.
- Токены `rustmad.toml` создаются один раз (`openssl rand -hex 32`). Мастер-копия: `~/.config/rustmad/rustmad.toml` (600). В джейл она ставится как `root:rustmad 640`. Отчёт значения не печатает.
- Шаблоны не пишут в корень джейла с хоста. Все файловые операции идут внутри джейла (`jexec`), файлы — через stdin. Причина: сборка Rust запускает чужой код от пользователя `builder`.
- Qdrant, Kiwix, Sausagewiki и локальная ollama слушают LAN без аутентификации, как и сейчас. Фильтра пакетов установщик не ставит.

## Компоненты и MQTT

Протокол компонентов: `docs/component-contract.md`. Функции — `lib/components.sh`.

- `--mqtt-host=HOST` — раздел `[mqtt]` в `rustmad.toml` (host, port 1883, user `rustmad`, password). Пароль: `MQTT_PASSWORD` из окружения, прежний из `rustmad.toml`, диалог без эха или новый (`openssl rand`). Пароль не печатается.
- `--mqtt-jail=JAIL` (только вместе с `--mqtt-host`) — `mqtt_account`: пользователь `rustmad` в `password_file` брокера и ACL `user rustmad` / `topic readwrite rustmad/#`, затем `service mosquitto reload`. Брокер общий (мост в Home Assistant): чужие строки не меняются, свои добавляются один раз. Без флага — вопрос в диалоге (по умолчанию «нет»); при `--yes` брокер не меняется.
  - Пароль идёт в джейл через stdin; хэш делает `mosquitto_passwd -U` во временном файле. В argv пароля нет.
  - Нет `password_file` или `acl_file` в `mosquitto.conf` — отказ: настройки брокера установщик не меняет.
- `component_register <id> <base_url>` (вызывает установщик службы компонента, например `maps`): новый токен (`openssl rand -hex 32`), запись в `/usr/local/etc/rustmad/components.toml` джейла ядра (640 `root:rustmad`; прежняя запись `<id>` заменяется), токен — в файл компонента (`COMPONENT_JAIL`, `COMPONENT_TOKEN_FILE`, 600). Токен не печатается и не попадает в argv. Ядро читает реестр при старте: после записи — перезапуск `rustmad`.
- Служба `maps` (`--services=maps`; нужен `--mqtt-host` или `[mqtt]` в `rustmad.toml`, иначе отказ до создания jail): jail с `rustmad-maps` и CLI VersaTiles (шаблон `deploy/rustmad-maps/freebsd/provision.sh`), `maps.toml` с `token_file`, `component_register maps http://<jail>:8096` (токен — в jail карт), затем `service rustmad_maps start` и перезапуск ядра. nginx даёт `/c/maps/public/` (тайлы) больший burst.
- `component_unregister <id>` — запись убрать; пустой сохранённый манифест (`mosquitto_pub -r -n -t rustmad/components/<id>/manifest`) из джейла брокера, пароль — в файле настроек `mosquitto_pub` (`XDG_CONFIG_HOME`), не в argv.

## Поиск в сети (SearXNG)

- `--searxng-url=URL` — раздел `[web] searxng_url` в `rustmad.toml`; повтор без флага сохраняет адрес; `off` — раздел убрать. Кавычка или обратная черта в адресе — отказ (код 2).
- `lib/searxng.sh`: `searxng_settings <образец> <адрес> <порт>` — настройки из образца пакета (`/usr/local/etc/searxng.yml.sample`; `use_default_settings` в пакете FreeBSD не работает): адрес, порт, новый `secret_key` (не печатается), `limiter: false`, формат `json`. Пакет SearXNG (`py312-searxng-devel`) ставится вручную в джейл ZeroClaw с согласия пользователя: это сторонний код.

## Тесты

```sh
sh installer/tests/run.sh
```

Тесты — `sh`-скрипты с поддельными программами в `PATH` и драйвером `mock`. Хост не нужен. Тесты проходят в `/bin/sh` FreeBSD и в bash. Проверка стиля: `cd installer && shellcheck -s sh install.sh lib/*.sh lib/backend/*.sh tests/*.sh`.

## Решения (PLAN-v4)

- Функции драйверов принимают имя среды (`rustmad-<svc>`), не имя службы: так отказ в удалении чужого `qdrant` выражается проверкой имени.
- Sylve: база FreeBSD — по версии хоста (первой в списке стоит 15.0, cargo на хосте 15.1 в ней не работает). Остановка сразу после старта отвечает 409 — драйвер ждёт и повторяет. Sylve оставляет epair удалённого джейла на мосту — драйвер удаляет его по описанию `(<имя>) (<ctid>)`. Для `core` и `llm` лимиты Sylve сняты.
- jail: исходное `jail_enable` запоминается и возвращается, когда уходит последняя среда rustmad; при `jail_enable=YES` и пустом `jail_list` — отказ. `bpf` открывается только для своей среды (`exec.created`): правило devfs 5 на FreeBSD 15 его скрывает, и DHCP не работает.
- Журнал установщика пишется до создания среды: прерванное создание можно удалить.
- Общая библиотека ядра монтируется только в свой джейл Kiwix. `/etc/fstab` не используется: путь внутри джейла можно подменить ссылкой, а `fstab` монтирует без проверки и при сбое останавливает загрузку. Монтирования записаны в журнал `/var/db/rustmad-installer/shares`. При загрузке их выполняет скрипт хоста `rc.d/rustmad_shares` (`/usr/local/libexec/rustmad-shares.sh`) до запуска джейлов, с проверкой `realpath` источника и назначения. Сбой пишется в syslog и загрузку не останавливает.
- Остаточный риск: при установке (джейлы уже работают) между проверкой `realpath` и `mount` есть короткое окно. Подмена пути в этом окне требует уже взломанной и активной службы джейла.
- Шаблоны запускаются с чистым окружением (`env -i`); токен ZeroClaw не экспортируется.
- Локальная ollama слушает LAN без пароля — как нынешние Ollama и Qdrant (фильтр пакетов пользователь не ставит).

## Отложено

- Отчёт пишет «создана» до ответа службы (Kiwix поднимается ~2 с).
- Пароль Sylve с табуляцией или переводом строки ломает JSON входа; поля пароля Sylve в TUI нет.
- Пробелы в путях строки `fstab` не экранируются.
- Бэкенд jail: ожидание 120 с для чужого джейла без конфига; `_free_epair` не видит epair в чужих конфигах; epair остаётся, если старт упал после prestart.
- `add kiwix|sausagewiki` после установки core не обновляет `rustmad.toml`; `remove qdrant|llm` не проверяет зависимость core; при `--yes` найденные рабочие службы переиспользуются без вопроса.
- Повторный запуск шаблона sausagewiki ставит и удаляет rust без нужды.
