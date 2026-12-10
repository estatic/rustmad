# ZIM catalog: add books from the Library tab

The Library tab has a button **+ Add books**. It opens a panel where you pick a source, see
its ZIM books with sizes, tick the books you want and press **Download**. The server
downloads them through the download queue (`rustmad-fetch`), so you do not need to copy
large files by hand.

## Sources

| Source | What it shows |
|---|---|
| Kiwix (catalog) | The Kiwix OPDS catalog (`[zim] kiwix_catalog_url`, all entries). The **Mirror** list picks the server the files come from; `download.kiwix.org` sends you to the nearest mirror itself. |
| Collections | Ready-made sets (Medicine, Survival and household, Tools and repair, Wikipedia RU without pictures). Each book is taken from the Kiwix catalog in its newest date. The sets live in `deploy/zim/collections.toml` and are built into the core. |
| Own source | Press **+ Own source**: an OPDS catalog address, or a folder address with `.zim` files (an HTML file list, as on the mirrors or your NAS). Only the administrator adds or deletes sources. |

The list of a source is kept for 24 hours (`zim-catalog/` in the state folder). **Refresh the
list** reads it again. Without a network the panel shows the last list and its date.

## Marks

- **already in the library** — the library has this book with the same or a newer date.
- **newer version available** — the library has only an older date of this book. The old
  file stays; delete it on the Files page when the new one is ready.
- **no size** — the catalog gives no size: the book cannot be downloaded.

## Download

- The server takes the address, size and title of each book from the source list, not from
  the browser.
- Before it queues anything it checks the free space: the sum of the sizes plus 1 GiB must
  fit, otherwise it says how much is missing.
- The line under the panel shows each download: state, percent, speed, time left, and a
  **Cancel** button. It stays visible when the panel is closed.
- When a download is done the book is a new file of the library. **Index after download**
  starts its indexing; when auto-indexing is on in Settings every new book is indexed anyway.
  Kiwix adds the book within a minute (`kiwix-sync`).

## Install

- **FreeBSD jails.** `fetch` writes into the core library through a nullfs rw share
  (`/var/db/rustmad/library` → `/var/db/rustmad-fetch/data/core/library`). The core and fetch
  users can have different uids: the library folder gets group `rustmad-dl` (the fetch gid,
  the core user is a member) and mode 2770. The installer does this when it installs `fetch`.
- **Docker Compose.** The `fetch` service mounts the `core-data` volume at
  `/var/db/rustmad-fetch/core` (`[sections] core` in `fetch.toml`).
- **Local services.** `[sections] core` in `fetch.toml` is the install's `data` folder: the
  books land in `data/library`.

Without `fetch` (no component that needs it) the panel shows "The download queue is offline."
