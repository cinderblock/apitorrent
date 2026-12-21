# Memory breakdown

## Goal

The status bar's memory hover shows where all of the process's memory goes, on any
machine the daemon runs on, instead of a large "Everything else". Per the user
(2026-12-20), quoting the first answer:

- Plugins: count each plugin's memory. Consider combining runtimes, or optionally.
- Allocator: measure the memory the allocator keeps after it's freed.
- Per-torrent state: count it, as part of its space.
- Connections and the DHT: break them down.
- Program code and the database cache: measure them. Are we holding more than we need?
  950 MiB is a lot.

## Environment

- Worktree `C:\Users\camer\.t3\worktrees\apitorrent\memory-breakdown`, branch
  `memory-breakdown` from `origin/master` 915688c.
- Feature it extends: `GET /api/v1/s/{space}/memory` (`crates/apitorrent-core/src/memory.rs`,
  `crates/apitorrent-types/src/memory.rs`, `web/src/components/MemoryStatus.tsx`,
  `memory.ts`).
- The seedbox: Linux, glibc, ~670 torrents, two spaces. CI
  deploys it after master moves. Reading the seedbox needs a yes; the UI itself is the
  measurement tool once deployed.
- The build host (Linux, `rbuild`) can run `cargo test`/`clippy` and the `scale` example, to
  measure on glibc without the seedbox.

## Design

Split the resident memory the OS reports into parts that are each measured, not guessed:

1. **OS** (seam: `process_memory()`): resident total, and the part backed by files
   (program code, libraries, mapped files) vs private memory.
   - Linux: `/proc/self/status` `RssAnon`, `RssFile`, `RssShmem` (counters, no page walk).
   - Windows: `GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2`
     (`WorkingSetSize`, `PrivateWorkingSetSize`).
   - Elsewhere: total only (`memory-stats`), split marked as unavailable.
2. **Rust heap**: a counting global allocator (wraps the system allocator) in both
   binaries: bytes in live allocations. Sharded counters, so threads don't contend.
3. **C libraries** that allocate outside Rust's allocator, each asked directly:
   - V8 (plugins): `HeapStatistics` per isolate.
   - SQLite: `sqlite3_memory_used()`.
4. **Allocator spare** = private − Rust heap − V8 − SQLite. That's freed memory the
   allocator still holds, thread stacks, and small C allocations.
5. **Rust heap by owner**, from `heap_bytes()` estimates on the structures that scale:
   per torrent (pieces, metadata, live state, its peer connections) → its space; DHT;
   rest of the heap = live heap − counted.

## Steps

1. [x] Plan (this file). Map heap-holding structures (explorer agent).
2. [x] `apitorrent-memory`: `process()` with Linux and Windows backends; `Counting`
   allocator in apitorrentd, the desktop app and the `scale` example; `heap::` estimators.
3. [x] Plugins' memory, per instance (`PluginService::memory`), V8 sampled per turn.
4. [x] SQLite memory.
5. [x] Engine/core estimates: torrent state and connections (actor, once a tick), core
   records and store summaries, DHT (`DhtStats::heap_bytes`), uTP (driver), blocklists.
   Also: a connection's write buffer shrinks back to 64 KiB when it goes idle.
6. [x] API type (`MemoryUsage.server: Vec<MemoryPart>`) and core assembly; tests.
7. [x] Web hover: spaces table (columns with data), thin segmented bar of five groups,
   server parts grouped with swatches.
8. [x] Checks on the build host; measured with the `scale` example (700 torrents) on glibc.
9. [x] Fixed the picker's fixed 56 KiB per torrent.
10. [x] Pushed 9607df5. The seedbox runs 9607df5 since
    2026-12-20 2:13 PM PST; the desktop app since 2:17 PM PST.
11. [x] Read the seedbox's new hover (the user's yes, 2026-12-20; numbers under Findings).
12. [x] v2 piece table only for torrents with v2 hashes (1fff9b64). On the seedbox since
    2026-12-20 7:25 PM PST, in the desktop app since 7:30 PM PST. Its effect on the seedbox
    isn't measured yet: read the hover again.
13. [ ] **Current:** Decide the allocator and plugin runtime questions with the user, from the seedbox's
    numbers (Open questions 1–2).

## Findings

Structure map from an explorer pass (2026-12-20); file:line in the engine unless noted.

- Measured outside Rust's allocator: the V8 heap (its page allocator) and V8's C++
  allocations; SQLite (bundled, system malloc; `sqlite3_memory_used` works). Plugin
  `ArrayBuffer`s go through `std::alloc` (plugins `alloc.rs`), so they *are* in the Rust
  count: use V8 `total_physical_size + malloced_memory`, not `external_memory`.
- Plugins: one isolate per instance; a space-aware plugin has one per space (key
  `<id>@<space>`), each on its own thread with a current-thread runtime. No path to the
  isolate from outside: read heap statistics in `drive()` (plugins `runtime.rs` ~281) into
  atomics on `RunShared`.
- `TorrentHandle::memory_used` is a reservation (`pieces_in_progress × piece_length`), and
  covers `buffers`. Don't add buffer capacity again.
- Per-torrent costs that may be waste (to check with numbers):
  - Picker `bucket_start` is a fixed ~56 KiB per torrent, kept for paused and seeding
    torrents (`picker.rs:64,164`).
  - `PieceHashes.v2_pieces` is allocated per piece even for v1 (`verify.rs:48`);
    `PartFile.table` 4 B/piece always (`parts.rs:90`).
  - v1 piece hashes held twice (raw info dict and parsed, metainfo `info.rs`).
  - Tracker URLs copied 5–7×, `Layout` 3–5×.
- Unbounded: `known`/`candidates`/`retry_at`/`seed_addrs` per torrent; `Reputation.trust`;
  `IpFilter.bans` (expired kept); the plugin event inbox (plugins `ops.rs:655`).
- High-water buffers never shrink: peer write `BytesMut` (256–512 KiB per connection,
  `peer.rs:502-550`), MSE `pending` 64 KiB, uTP `VecDeque`s (up to ~5 MiB per connection).
- uTP connection buffers live in the socket's driver, not the torrent: report them
  session-wide.
- DHT `Node` is reachable only via commands or its stats watch: add heap bytes to
  `Node::stats()`.
- Four long-lived SQLite connections, default cache (≤ ~2 MiB each).

- Measured, `scale` example on the build host (Linux, glibc), 700 single-file seeding torrents,
  no peers, plugins or DHT, before the picker fix: 133.6 MiB resident = torrents' state
  41.3 (≈60 KiB each, ≈56 of it the picker's bucket table), metadata 0.8, database 1.1,
  rest of heap 19.9, kept by the allocator 52.6, program 17.9.
- Fixed: the picker's bucket table is allocated only while a torrent has pieces to fetch.
  Same run after: 52.2 MiB resident (torrents' state 3.0, kept by the allocator 9.7).

- The seedbox, read in the web UI 2026-12-20, some time after the 2:13 PM PST restart on
  9607df5: 613 MiB (was 1.05 GiB on the old build, after a longer run).
  - Default 178 MiB: metadata 81.9, state 86.4, peers 0.4, plugins 9.25.
  - delugex 106 MiB: metadata 47.9, state 50.2, peers 0.1, plugins 7.75.
  - Server-wide plugins 3.13 (RPDL). All plugins together: 20 MiB.
  - Server 56.8: DHT 0.9, uTP 1.1, database 2.6, everything else 52.2.
  - Freed, kept for reuse, and thread stacks 241 (39%). Program and mapped files 27.6.
- State is per-piece tables: about 42 B a piece (metadata: 40). 24 of them are
  `PieceHashes.v2_pieces`, allocated for v1-only torrents too. Estimate for the seedbox, from
  130 MiB of metadata: 3.4 M pieces, so about 78 MiB. Fixed (step 12).
- Still held per piece: v1 hashes twice (raw info dict and parsed), about 65 MiB on the seedbox;
  `PartFile.table` 4 B, picker `pos` 4 B and `availability` 4 B.

## Open questions

1. Combine plugin runtimes? Recommendation now: no. All of the seedbox's plugins take 20 MiB,
   so sharing isolates between spaces would save a few MiB and cost isolation.
2. Switch the global allocator? Recommendation now: yes, mimalloc on every platform, with
   `Counting` wrapping it instead of `System`. glibc keeps 241 MiB (39%) on the seedbox.
3. Hold v1 piece hashes once (read them from the raw info dict)? Recommendation: yes,
   about 65 MiB on the seedbox.

## Not to do

- Don't SSH to the seedbox without a yes for that read.
- Don't charge shared memory twice: a swarm in two spaces holds its pieces once.
