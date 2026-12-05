# Disk index instead of Qdrant

Russian version: [docs/ru/disk-index.md](ru/disk-index.md).

## What it is

The core searches by meaning and by words in files on disk. No separate service is needed.

- Vectors — IVF groups in `<dir>/<collection>/lists/` (int8, each vector with its own scale). A search reads `nprobe` groups (default max(16, groups / 32): 128 for 4096 groups) with `pread`, no mmap.
- Payload, vector location, source series — redb `meta.redb` (32 MB cache).
- Words — tantivy in `bm25/` (BM25, the same stemming as `lexical.rs`).
- Hybrid — RRF, as with Qdrant: first place in one list gives 0.5.
- At most 4 searches at once. When idle, the core does no work.

The `[index]` section in `rustmad.toml` selects the backend:

```toml
[index]
backend = "qdrant"            # "qdrant" (default) | "disk"
dir = "/var/db/rustmad/index"
# nprobe = 128               # optional; default max(16, groups / 32)
```

Environment variables: `RUSTMAD_INDEX_BACKEND`, `RUSTMAD_INDEX_DIR`.

The Docker Compose and local modes of `rustmad-install` use `backend = "disk"` from the start.

## Migration from Qdrant

1. Check the free space for the core: about 20–25 GB per 8.4 million chunks.
Before you start: wait until no indexing job runs (a running job fails with "index migration in progress"), and plan for several hours on millions of points.

2. Start the migration. The core service can keep running (backend `qdrant`):

   ```sh
   rustmad-core migrate-index --from-qdrant /usr/local/etc/rustmad/rustmad.toml
   ```

   One collection: `--collection library`. Without the flag — the core collections `library` and `wiki` (those that exist), under these names; other collections of a shared Qdrant are not touched. A Qdrant alias (`library` → `library_h`) works: the disk collection gets the alias name.
3. During the migration the file `<dir>/MIGRATING` exists. The core does not write to Qdrant:
   indexing, file deletion and web import answer "index migration in progress" (HTTP 503).
   Auto-indexing waits; files stay in the queue. Search works through Qdrant.
4. A failure in the middle (disconnect, restart): run the same command again.
   The migration resumes where it stopped. The `MIGRATING` flag stays until the next run.
   To give up the migration, delete `<dir>/MIGRATING` — writes to Qdrant are allowed again.
5. Progress: the log gets a line at every whole percent, with the time left
   (`migrate-index: library: 37% (3119000/8429621), about 2 h 10 min left`). The file
   `<dir>/migrate.progress.json` holds the same numbers; the core shows them on the Status page
   under "Background tasks" (no update for 10 min → "stalled").
6. A run on a finished migration catches up: it copies the points added to Qdrant since and
   deletes on disk the points removed from Qdrant (report line `caught up +N, −M`). Payload
   changes of points present on both sides are not copied.
7. `--switch`: when every collection passes the gate, the command writes `[index] backend = "disk"`
   into the config itself. Then restart the core.

### Report

For each collection the command prints a line:

```
migrate-index: library: points 8400000, recall@10 0.953 (gate 0.9), hybrid top-10 overlap with Qdrant 0.712 — passed
```

- `recall@10` — the share of the exact top-10 (brute force over the full Qdrant vectors) that the disk index's meaning search finds. Average over 50 queries from `crates/rustmad-core/data/index-check-queries.txt`. Gate: 0.9.
- Hybrid top-10 overlap is for information only. Word ranking differs (standard tantivy BM25), so a full match is not expected.
- Exit 0 — all collections passed the gate. Exit 1 — not: the `MIGRATING` flag is removed, no switch.

### Check without migrating

A finished index keeps the exact top-10 of the check queries. The command measures
recall@10 at several `nprobe` values and changes nothing (no Qdrant needed, only the
embedding provider):

```sh
rustmad-core check-index --collection library --nprobe 16,32,64,128 /usr/local/etc/rustmad/rustmad.toml
```

Put the chosen value into `[index] nprobe` in `rustmad.toml`.

## Switch

1. In `rustmad.toml`: `[index] backend = "disk"` (or run the migration with `--switch`).
2. Restart the core: `service rustmad restart`.
3. The core removes `MIGRATING` and writes only to the disk index. Status: the `index` line shows "disk".

## Rollback (disk → Qdrant)

```sh
rustmad-core migrate-index --to-qdrant --switch /usr/local/etc/rustmad/rustmad.toml
service rustmad restart
```

No re-embedding: the int8 vectors are restored (cosine to the original ≈ 0.999) and the BM25
sparse vectors are rebuilt from the stored text. An old Qdrant collection is brought to the
disk index state: missing points copied, extra points deleted. Gate: recall@10 of the Qdrant
search ≥ 0.9. A failure in the middle resumes on the next run; the `MIGRATING` flag in the disk
index dir blocks writes meanwhile.

Without `--to-qdrant`: set `[index] backend = "qdrant"` and restart — Qdrant then holds the data as of the first migration.
3. Keep the Qdrant service until you are sure you do not need the rollback.

## Rebuilding the groups

When a collection has doubled in size, train the centroids again:

```sh
rustmad-core rebuild-index [--collection library] /usr/local/etc/rustmad/rustmad.toml
```

Stop the core before the command: redb opens a collection database in one process only.
The rebuild reads a sample of 200 000 vectors (about 600 MB of memory while it runs).

A new collection trains itself after 50 000 points. A group with more than 20 % deleted points is compacted on delete.

## Memory benchmark

```sh
cargo test --release -p rustmad-core --test index_disk -- --ignored disk_rss_bench --nocapture
```

200 000 points, dim 768, 1000 hybrid searches. Peak RSS after the first 100 searches and after 1000 must not grow by more than 50 MB.
