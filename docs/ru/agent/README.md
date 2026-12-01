# Развёртывание ZeroClaw (ИИ-ассистент rustmad) — Фаза 3

ZeroClaw — агентный runtime (Rust). Он подключается к rustmad-core по MCP (http) и к внешней Ollama как к провайдеру LLM. ZeroClaw идёт нативно на FreeBSD (сборка из исходников; `rc.d` вручную). Источник: `zeroclaw-labs/zeroclaw`, `docs/book/src/setup/freebsd.md`.

## Что с чем соединяется

- ZeroClaw → MCP `https://rustmad.home/mcp` (rustmad-core; нужен `Authorization: Bearer <api_token>`).
- ZeroClaw → LLM `http://10.10.0.143:11434` (Ollama, провайдер `ollama.home`).
- Инструменты: `rustmad__library_search/get/list/ingest` (см. `skills/library.md`).
- Агенты: `assistant` (публичный чат), `navigator` (переключатель «Навигатор» в чате: маршруты и места, только чтение; `skills/navigator.md`), `operator` (`/ui/ops`; `skills/ops.md`). Навыки ставятся вручную: `zeroclaw skills bundle add nav`, затем `skills/navigator.md` → `<nav bundle>/rustmad-navigator/SKILL.md`.

## Шаги (в джейле FreeBSD)

1. Создать джейл (база 15.1):
   - через Sylve API (`research/10`), пользователь Sylve `rustmad`; ИЛИ
   - нативно на хосте: `dist/freebsd/zeroclaw-jail-setup.sh` из репозитория ZeroClaw (не виден в UI Sylve).
2. В джейле: `pkg install -y rust git`.
3. Сборка: `git clone https://github.com/zeroclaw-labs/zeroclaw.git && cd zeroclaw && cargo build --release` → `target/release/zeroclaw`. Долго (большой воркспейс).
4. Установить бинарник: `install -m 755 target/release/zeroclaw /usr/local/bin/zeroclaw`.
5. Сервисный пользователь: `pw useradd zeroclaw -m -s /usr/sbin/nologin`.
6. Конфиг: положить `zeroclaw.toml` → `~zeroclaw/.zeroclaw/config.toml`. Заполнить `@@CHAT_MODEL@@` из `curl http://10.10.0.143:11434/api/tags`.
7. Токен MCP (в секреты, не в файл):
   `doas -u zeroclaw zeroclaw config set mcp.servers.rustmad.headers.Authorization` → ввести `Bearer <api_token rustmad-core>`.
   (api_token rustmad-core лежит в джейле rustmad: `/usr/local/etc/rustmad/rustmad.toml`, ключ `api_token`.)
8. `rc.d` (из `docs/book/src/setup/freebsd.md`, лучше `dist/freebsd/zeroclaw-hardened.rc`), `daemon --host 0.0.0.0` для доступа из LAN. `sysrc zeroclaw_enable=YES zeroclaw_runas=zeroclaw`, `service zeroclaw start`.

## Проверка

- `zeroclaw --version`; `service zeroclaw status`.
- Шлюз: `fetch -qo - http://127.0.0.1:42617/health` → `"status":"ok"`.
- Инструменты видны: в логах/конфиге агент `assistant` подключает bundle `library`.
- Сквозной RAG (Задача 3.3): задать вопрос по проиндексированной «Физике» → ответ со ссылкой на источник.

## Примечания

- Если rustmad-core с токеном — `Authorization` обязателен, иначе MCP вернёт 401/403 (защита хоста). Токен — в секретах ZeroClaw (шифруется).
- Провайдер и модель сменные: вместо Ollama можно указать llama.cpp/LM Studio/DeepSeek (OpenAI-совместимый) или локальный джейл `llm`.
