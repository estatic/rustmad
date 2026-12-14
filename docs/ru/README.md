# Документация rustmad на русском языке

Основная документация проекта — на английском (корень репозитория и `docs/`). Здесь — русские версии. Путь файла здесь повторяет путь английского оригинала.

| Документ | Английский оригинал |
|---|---|
| [Контракт компонентов](component-contract.md) | `docs/component-contract.md` |
| [Дисковый индекс и переезд с Qdrant](disk-index.md) | `docs/disk-index.md` |
| [Поиск в сети и импорт](web-import.md) | `docs/web-import.md` |
| [Безопасность и TLS](security-tls.md) | `docs/security-tls.md` |
| [Качество поиска](search-quality.md) | `docs/search-quality.md` |
| [Установщик FreeBSD](installer/README.md) | `installer/README.md` |
| [Kiwix на FreeBSD](deploy/kiwix/freebsd/README.md) | `deploy/kiwix/freebsd/README.md` |
| [Sausagewiki на FreeBSD](deploy/sausagewiki/freebsd/README.md) | `deploy/sausagewiki/freebsd/README.md` |
| [rustmad-core на FreeBSD](deploy/rustmad-core/freebsd/README.md) | `deploy/rustmad-core/freebsd/README.md` |
| [Mesh BBS](mesh-bbs.md) | `docs/ru/mesh-bbs.md` |
| [Синхронизация нод](sync.md) | `docs/sync.md` |
| [rustmad-maps на FreeBSD](deploy/rustmad-maps/freebsd/README.md) | `deploy/rustmad-maps/freebsd/README.md` |
| [Прокси nginx с TLS](deploy/proxy/freebsd/README.md) | `deploy/proxy/freebsd/README.md` |
| [ZeroClaw на FreeBSD](agent/README.md) | `agent/README.md` |
| [Скил оператора](agent/skills/ops.md), [скил библиотеки](agent/skills/library.md) | `agent/skills/` |
| [Шрифт темы terminal](themes/terminal/FONT.md) | `themes/terminal/FONT.md` |

Правило: меняете английский документ — обновите и русский (или отметьте в начале русского, что он отстаёт).

Скилы ассистента ZeroClaw берутся из `agent/skills/` (английские). Язык ответа задаёт первая строка сообщения `[reply language: …]`, поэтому ассистент отвечает по-русски и с английским скилом.
