# Maps: graph build within a memory budget — design

## Why

A routing graph for 12 regions (9.6 GB of PBF) killed the Docker container (5.8 GB VM)
without a message, and on the jail host it grew past 20 GB of the process's own memory
(30 GB by `procstat`). The Sylve jail limit (`rctl memoryuse:deny`) did not stop it;
the host came close to an OOM that could hit other services (a 16 GB VM, databases).
Measured on Slovakia (333 MB PBF): 460 MB after the two passes, 736 MB at the peak
(arc split + CSR), router 574 MB — about 2.2 × the PBF size at the peak.

The user's direction: heavy processing runs on strong hardware; weak systems use
ready data. So the build must (1) never endanger the host and say why it stopped,
(2) use clearly less memory. Unbounded-data builds on weak hardware are not a goal now.

## Goals

1. The graph build cannot take the host down: it runs in a child process with a hard
   memory limit; when the limit is hit, only the child dies.
2. The user sees the reason: job `failed` with "graph: not enough memory (limit X GB,
   estimated need ~Y GB)" — not a silent stop.
3. A build that cannot fit is refused before it starts (estimate from PBF sizes).
4. The build itself uses about half the memory (dense arrays instead of hash maps).
5. After the build, the service does not keep the build memory (the child exits; the
   service loads the saved graph).
6. The node pass reports progress (today the bar stands still for minutes).

## Non-goals

- External sort / disk spill (approach B) — later, if weak hardware must build.
- A change of the saved graph format: `graph::save` output stays byte-identical.
- Installer changes beyond writing the memory limit into `maps.toml`.

## Approaches (chosen by the user: guard first, then A)

- **Guard: child process + `RLIMIT_AS`** (chosen). Works the same on FreeBSD and Linux,
  in a jail, in Docker; does not depend on Sylve's rctl rules. Cost: one more process
  start and a graph load after the build.
- Guard via rctl rules from the installer: rejected — Sylve owns the rules, the `deny`
  action is not enforced for anonymous memory, Docker has no rctl.
- **A: dense arrays** (chosen): sorted `Vec<i64>` of node ids + parallel arrays instead
  of `HashMap<i64, _>`; road refs as `u32` node indices; arcs without their own geometry
  `Vec` (a range into the refs). About 2 × less, low risk, same output.
- B: external sort with temp files — bounded memory for any size; ~3 × the work of A.

## Design

### Child process

- `rustmad-maps build-graph --mem-limit <bytes> --out <dir> <pbf>...` — reads the PBFs,
  builds the graph and the CCH order (`Router::new(g, None)`), `graph::save` into
  `<out>`. Before the work it sets `RLIMIT_AS` to `--mem-limit` (libc `setrlimit`).
  Progress goes to stdout as lines `progress <0..1>`; errors to stderr; exit 0 on
  success.
- Allocation failure in the child aborts it (Rust prints "memory allocation of N bytes
  failed"). The parent maps: exit by a signal or stderr with "memory allocation" →
  reason "not enough memory"; other non-zero exits → the last stderr line.
- The child gets `--out <maps dir>`; `graph::save` already writes `graph.new/` and swaps
  it over `graph/`, so the old graph stays until the new one is complete. On exit 0 the
  parent loads it with `graph::load` + `Router::new(g, Some(order))` + blockages and
  swaps the router.
- The test seam `with_graph_build` stays as is (tests do not spawn the binary).

### Memory limit and estimate

- `maps.toml`: `graph_memory_gb` (float, optional). Default: 75 % of the physical
  memory (`hw.physmem` on FreeBSD, `MemTotal` on Linux). The installer writes it from
  the jail memory limit (90 % of `SYLVE_MEMORY`) when it creates the maps jail.
- Estimate: `need = sum(PBF bytes) × GRAPH_BYTES_PER_PBF_BYTE` (constant measured after
  A on Slovakia, rounded up with a margin). `need > limit` → `failed` at once with the
  reason; nothing is spawned.

### Dense build (graph.rs `build`)

Same two passes over the elements, same output:

1. Ways: keep only car roads (the `road()` filter first, then dedupe by way id — the
   dedupe set holds road ids only). Refs go into one flat `Vec<i64>`; a road keeps a
   range into it.
2. Node table: copy of the refs, `sort_unstable` + `dedup` → `ids`. Use counts become a
   `Vec<u8>` parallel to `ids` (binary search); the flat refs become `Vec<u32>` indices.
3. Nodes pass: binary search the id; fill `lat/lon: Vec<f32>` (NaN = no coordinates);
   barriers in a small map keyed by index. Progress during this pass.
4. Split: graph node of an index via `Vec<u32>` (`u32::MAX` = none). Arcs keep a range
   into the index refs and a reverse flag; geometry is written only when the CSR is
   emitted (arcs sorted by tail with a stable sort, as today).

Places and names stay as they are.

## Verification

- All existing graph/route/job tests pass unchanged.
- Equivalence: the graph files of Slovakia built by the old and the new code are
  byte-identical (`graph_mem` probe, then `cmp`).
- Memory: the probe on Slovakia shows the new peak; the factor for the estimate comes
  from it. Target: peak ≤ 1.2 × PBF size.
- Child: a test with a tiny `--mem-limit` gets the "not enough memory" reason; a
  normal run produces a loadable graph.
- On the jail: the 12-region build either finishes within the limit or fails with the
  reason; the host is not at risk.
