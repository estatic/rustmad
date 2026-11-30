# Spike: road graph + CCH for routing (2026-11-30)

Throwaway program (not kept): read a Geofabrik PBF with `osmpbf`, build a directed road
graph, run the `cch` crate. Machine: Linux x86_64, 4 cores.

## Crates

| Crate | Version | Downloads | Notes |
|---|---|---|---|
| `cch` | 0.3.0 | 13 k (12.7 k recent), since 2026-06 | Pure Rust CCH, validated bit for bit against C++ RoutingKit (structure, customization, bundles, queries); `inertial_order`; parallel customization (rayon); mmap bundles; directed weights (`Metric` forward/backward). |
| `routingkit-cch` | 0.1.4 | 1.4 k | FFI wrapper of C++ RoutingKit (needs a C++17 toolchain, OpenMP). |
| `osmpbf` | 0.3.8 | 406 k, since 2017 | PBF reader. |

**Decision:** `cch`. It is RoutingKit's algorithm in Rust with the same results and speed
(their benchmarks), so a separate `routingkit-cch` run was not needed; the C++ wrapper
would bring a C++ toolchain into every build (FreeBSD jail, Docker).

## Croatia (`croatia-latest.osm.pbf`, 203 MB)

Graph without chain compression (every way node is a graph node): 4,897,434 nodes,
9,812,824 arcs, 433,589 routable ways (`highway` = motorway … track, service).

| Step | Time | Peak RSS |
|---|---|---|
| PBF: ways pass + nodes pass | 6.8 s | 0.6 GB |
| `inertial_order` (metric-independent, once) | 102 s | 1.3 GB |
| `Cch::build` | 0.9 s | 1.6 GB |
| `customize` (distance) | 0.11 s | — |
| `customize` (profile ×10 motorway, ×3 primary, 1 % arcs blocked = `INF_WEIGHT`) | 0.07 s | — |
| distance query | ~2.8 ms each | — |
| path query (unpacked node path, ~260 nodes) | ~11 ms each | — |

848 of 1000 random pairs are reachable (islands without ferries, private service roads).

## Consequences for the plan

- Blockages and per-request settings are a re-customization: well under a second.
  No partial-update API is needed.
- Memory and order time grow with the node count. **Compress chains**: only way ends,
  junctions and barrier/bridge/tunnel boundaries become graph nodes; a graph arc keeps its
  geometry (list of coordinates) for drawing. Expect 5–10× fewer nodes.
- A large corridor (Poland 1.9 GB PBF + Croatia) without compression would need ~15 GB
  RAM: compression is required before multi-country graphs; the graph build runs on the
  server, the laptop gets ready files (`cch` bundles are mmap-able).
- `inertial_order` is single-threaded and the slowest step: it runs once per graph build,
  as a background job with progress.
