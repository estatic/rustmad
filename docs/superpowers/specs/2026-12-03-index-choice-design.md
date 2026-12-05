# Index backend choice — design (short)

Status: draft, waiting for user approval.

## Intent

The user chooses the search index backend. Weak hardware (no 8+ GB RAM) runs the disk
index; strong hardware can run Qdrant. The index is mostly built on strong hardware; in an
emergency a weak machine reads a ready index. Read latency of seconds is acceptable.

## Decisions (user)

- The choice is made at install time.
- The choice can be changed later through a migration (installer run on an existing install).
- Speed of the disk index is not a blocker.

## Facts from the live run (aaael, 2026-12-03)

- library: 8 429 621 points, 4096 groups. recall@10: nprobe 16 → 0.668, 32 → 0.782,
  64 → 0.850, 128 → 0.922 (gate 0.9). Cold read 1.7 s/query at nprobe 16, warm 33 ms.

## Design

1. **Installer** (FreeBSD jails, Docker Compose, local services): question
   "Search index: disk (low memory, default) / Qdrant (fast, needs RAM)". Flag
   `--index=disk|qdrant`. Disk: no Qdrant service, `[index] backend = "disk"`.
   Qdrant: as today. Report shows the choice.
2. **Change on an existing install:** installer run with another `--index` value runs the
   migration, then writes `[index] backend` and restarts the core only after the gate passes.
   - Qdrant → disk: `migrate-index --from-qdrant` (vectors copied, no re-embedding).
   - Disk → Qdrant: new `migrate-index --to-qdrant` — int8 vectors dequantized into Qdrant,
     payload and BM25 sparse vectors rebuilt from the stored text; no re-embedding.
   - Gate fails → no switch, report says so. Old index is kept until the user deletes it.
3. **nprobe by default** = max(16, groups / 32) (128 for 4096 groups). `[index] nprobe`
   overrides. The migration gate and the service use the same value.
4. **Catch-up:** `migrate-index` on a finished collection copies the points added to the
   source after the migration (needed on aaael: Qdrant got new points after 2026-12-03 08:04).
5. **Settings page:** shows the backend (read only) and the command to change it.

## Approaches considered

- Choice at install + migration on change (chosen by the user).
- Switch from the UI with background migration — rejected: a long job with no installer
  control over services (Qdrant service must be added or removed).
- Full re-embedding on every switch — rejected as default: hours of LLM time; kept as fallback.

## Not in scope

- Portable prebuilt index (build on strong hardware, copy to weak) — separate step later.
- Compact 1-bit codes for speed — not needed now.

## Left to the builder

- Branch `disk-index` is 27 commits behind `main`: rebase first.
- Dialog texts in English (installer language rule).
