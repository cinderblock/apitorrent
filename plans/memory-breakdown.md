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
  `memory-breakdown` from `origin/master` cecb2fc.
- Feature it extends: `GET /api/v1/s/{space}/memory` (`crates/apitorrent-core/src/memory.rs`,
  `crates/apitorrent-types/src/memory.rs`, `web/src/components/MemoryStatus.tsx`,
  `memory.ts`).
- The seedbox: Linux, glibc, ~670 torrents, two spaces. CI
  deploys it after master moves. Reading the seedbox needs no permission (the user,
  2026-12-20); changing it does. The UI itself is the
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
10. [x] Pushed d5cffb3. The seedbox runs d5cffb3 since
    2026-12-20 2:13 PM PST; the desktop app since 2:17 PM PST.
11. [x] Read the seedbox's new hover (the user's yes, 2026-12-20; numbers under Findings).
12. [x] v2 piece table only for torrents with v2 hashes (cef4d678). On the seedbox since
    2026-12-20 7:25 PM PST, in the desktop app since 7:30 PM PST. Measured there: state
    137 → 66 MiB, the process 613 → 494.
13. [x] v1 piece hashes held once (the user's yes, 2026-12-20): `V1Pieces` reads them in
    the raw info dictionary (29eb9357). On the seedbox: metadata 130 → 71 MiB. The process
    was at 323 MiB (102 of it kept by the allocator), but only minutes after a restart
    and with 3 connections, so expect more once it has run for a while.
14. [x] Give freed memory back (the user's yes, 2026-12-21):
    `apitorrent_memory::keep_trimmed`, a thread in the daemon and the desktop app that looks
    once a minute and calls `malloc_trim(0)` when spare memory has grown by 32 MiB since the
    last trim. glibc only (b040a32b). On the seedbox since 2026-12-21 11:30 AM PST: levelled off at
    447 MiB after 1 h 45 (588 before); what the allocator keeps rises and falls, 64-151.
15. [x] Cap glibc at 4 pools (`limit_pools`, 16f7fdd0). On the seedbox since 2026-12-21 3:48 PM PST:
    305-355 MiB from 28 minutes to 2 h 24 after the start, without growing (588 at two hours
    before steps 14 and 15).
16. [x] Slimmer per-torrent state (the user's yes, 2026-12-22; 092bcc56). On the seedbox since
    2026-12-23 1:25 AM PST.
    - The picker's per-piece tables (`PerPiece`) exist only while pieces differ, so a seed has
      none.
    - The part store's slot table lists only the pieces that have a slot.
    - A torrent's three copies of its file table are one; v1-only torrents have no v2 file
      table; paths are kept once, relative to the torrent's folder.
    - Large messages to a torrent's task are boxed, and so is the task's state: each torrent's
      task and queues took about 21 KiB. The hover now counts them as the torrent's state,
      not under "Everything else".
17. [x] Idle torrents leave their piece hashes in the database (`shelf.rs`; the user's yes,
    2026-12-23; 3b75bca6). On the seedbox since 2026-12-23 2:58 PM PST: metadata 71.5 -> 13.4 MiB.
18. [x] Memory while downloading, then while idle with no torrents (the user, 2026-12-23: "we want all
    our performance to be the BEST").
    - [x] Rerun S2, S1 over TCP, S5-0 and S5-10k: the published numbers predate steps 15 to 17.
      Done without CPU pinning, so the published tables stay as they are.
    - [x] Say where the S2 peak goes: pieces in progress, finished pieces waiting to be hashed and
      written, messages waiting for the torrent's task, uTP buffers, or kept by the allocator.
    - [x] Fix the largest first, and rerun after each. Speed must not drop.
    - [x] The 8 MiB that every state gained by 2026-12-21: given back when idle. Downloads still
      peak higher, which stays in ISSUES.md.
    - [x] Compile and link settings (the user, 2026-12-24): thin LTO, as releases use, stays. Fat
      LTO used the same CPU and memory (18 downloads each) for a 5% smaller program that took 18
      minutes to build instead of 11. Not a CPU-specific build (releases run anywhere), and not
      `panic = "abort"` (panics are caught on purpose). Not tried: profile-guided optimization.
      It can't touch the half of a download's CPU time that is the kernel's.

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
  d5cffb3: 613 MiB (was 1.05 GiB on the old build, after a longer run).
  - Default 178 MiB: metadata 81.9, state 86.4, peers 0.4, plugins 9.25.
  - delugex 106 MiB: metadata 47.9, state 50.2, peers 0.1, plugins 7.75.
  - Server-wide plugins 3.13 (RPDL). All plugins together: 20 MiB.
  - Server 56.8: DHT 0.9, uTP 1.1, database 2.6, everything else 52.2.
  - Freed, kept for reuse, and thread stacks 241 (39%). Program and mapped files 27.6.
- State is per-piece tables: about 42 B a piece (metadata: 40). 24 of them are
  `PieceHashes.v2_pieces`, allocated for v1-only torrents too. Estimate for the seedbox, from
  130 MiB of metadata: 3.4 M pieces, so about 78 MiB. Fixed (step 12).
- Still held per piece: `PartFile.table` 4 B, picker `pos` 4 B and `availability` 4 B.
- Allocators, MiB freed but kept, on the build host (24 threads, glibc 2.x, 2026-12-20): 900
  paused torrents with 1000–6400 pieces each, opened in a fresh process, 14 s idle, then
  16 threads building the web list 40 times, 12 s idle. Everything else was equal (about
  225 MiB).

  | Allocator | After start | After the churn |
  | --- | --- | --- |
  | glibc (now) | 67 | 87 |
  | glibc, then `malloc_trim(0)` | – | 25 |
  | glibc with 2 arenas, then `malloc_trim(0)` | – | 5 |
  | mimalloc 3 | 68 | 56 (263 during) |
  | mimalloc 3, no huge pages | 27 | 26 (144 during) |
  | jemalloc | 26 | 31 (70 during) |

  In the `scale` run (2000 tiny torrents) mimalloc kept 85 and glibc 20. So mimalloc out of
  the box is no better, and the earlier advice to switch was wrong.
- Against other clients, 2026-12-21:
  - The benchmark suite's idle test (S5, 1,000 seeding torrents of 64 KiB, no peers,
    anonymous memory, median of 5): apitorrent 106 -> 73.9 MiB with the picker, v2 table
    and piece hash fixes (5bfc3f3 -> ee04e23f). Others: Transmission 16.5, rTorrent 30.0,
    rqbit 54.0, qBittorrent 58.3, Deluge 111. With 10,000: 906 -> 449 MiB, between
    rqbit (432) and Deluge (511); qBittorrent 536, rTorrent 268, Transmission 135. Both are
    before steps 14 and 15.
  - The seedbox, 9:27 AM PST, 2 h after a restart: 588 MiB. Default 93.2, delugex 56.6, plugins
    3.4, server 58.2, program 32.8, freed but kept 344 (it was 102 MiB just after the
    previous restart). Anonymous: 555 MiB for 899 torrents, 48 connections. The two Deluge daemons
    there: 249 MiB together (with swap) for 950 torrents, about 340 connections. So the
    allocator is what puts apitorrent above them: without that part it is about 211 MiB.

- What a trim costs (the build host at load 32 on 24 threads, 900 torrents, 12 threads allocating
  non-stop): 1-44 ms per trim, off the runtime. The longest stall in the other threads was
  17-35 ms with a trim and 18-33 ms without, so too noisy to see any effect of the trim.
  Kept memory 88 -> 26 MiB, and 26-29 after more churn.
- Fewer glibc pools (the build host, 900 torrents; MiB kept after churn, then after a trim):
  default 88 / 25, 8 pools 75 / 11, 4 pools 11 / 6, 2 pools 68 / 5. The seedbox had 53 pools.
  Engine throughput test, medians of three passes, busy machine (load 15-18), MiB/s:
  default TCP 479, 435, 708 (4 leechers 1075, 836, 1482), uTP 140, 134, 161; 4 pools TCP 529,
  552, 569 (975, 993, 1273), uTP 124, 155, 161. No consistent difference; too noisy for a
  small one. The seedbox uses no transparent huge pages (`madvise`), so those play no part.
- Spare memory is counted as private minus Rust's live allocations, so V8, SQLite and
  stacks are in it. What a trim leaves becomes the floor, so those don't cause trims.

- The seedbox, 2026-12-22, from a backup of its database: 903 torrents, 36,698 files, 3.07 M
  pieces, 2.5 MB of relative paths, no v2. Of the 68 MiB of state, the tables of 14 bytes a
  piece are about 43 MiB (estimate), and per-file data about 18 MiB (estimate: 3 x 24 bytes of
  layout, 56 of hash table, two full paths and the slot).

- The seedbox after step 16, 903 torrents: from 30 minutes to 2 h after the start, 214-319 MiB, half
  the samples under 258 (305-355 before). It swings by up to 100 MiB within minutes. The hover
  at 3:22 AM PST, 256.5 MiB in all: state 24.9 (was 67.6, without the tasks and queues),
  metadata 71.5, everything else 30.4 (was 55.9), kept by the allocator 78.8, program 34.7.

- Piece hashes on disk (step 17): only the `pieces` string leaves memory (3.07 M pieces x 20
  bytes = 58.6 of the seedbox's 71.5 MiB). `Info::paths` is called under locks and on async threads,
  so it must never read the database, and names had to stay. A `Weak` to an `Arc<[u8]>` keeps
  the whole allocation, hence the `RawInfo` box.
- The seedbox after step 17, 903 torrents, resident memory every 30 s:
  - Before, 1 h 43 to 2 h 03 after a start: median 233 MiB (205-252, 40 samples).
  - After, over 2 h 26 and two starts: median 169 MiB (139-194, 296 samples). Only 13 of them
    are at the same age as the "before", because another deploy restarted it: median 162.
  - The breakdown at 5:30 PM PST, 182.1 MiB in all: metadata 13.4, state 24.1, connections 0.6,
    plugins 14.3, everything else 27.9, kept by the allocator 60.1, program 37.4, database 2.6,
    DHT 1.0, uTP 0.8.

- Downloading, from the code and the published benchmarks (2026-12-23; nothing measured yet):
  - Published peaks: 177 MiB with four seeders (S2; Transmission 10.2, Deluge 42.5), 33 to 43 with
    one seeder.
  - A piece stays in memory until every block has arrived, then is hashed and written whole
    (`on_piece`, `verify_and_write` in `torrent.rs`). The only cap is the session's budget for
    pieces in progress, 256 MiB. Finished pieces wait for tokio's blocking pool with no limit
    of their own.
  - Other places that can hold data: 4096 messages from peers per torrent (up to 64 MiB of
    blocks), 500 requests per peer (8 MiB), and uTP's reorder buffers (4 MiB window).
  - Writing blocks to disk as they arrive would need the least memory, but unverified data
    would then be in the user's files. Try tighter limits first.

- Downloading, measured (2026-12-23 and 24; S2 without CPU pinning, so not comparable with the
  published numbers; six runs each):
  - The peak was 181 to 214 MiB, median 188, and 66 to 138 MiB of it was 40 to 69 pieces partly
    here. Fast peers shared every piece, so each waited in memory for the slowest peer. Pieces
    being written (0 or 1) and queued messages (0 to 2) were nothing.
  - Now a fast peer leads pieces of its own (`pick_leading` in `picker.rs`), and leaves alone what
    a slow one is sending. Peak 48 to 52 MiB, median 50, with 4 pieces partly here.
  - What is left is mostly kept by the allocator. Giving each large buffer back at once
    (`mmap_threshold` 256 KiB) took typical use from about 42 to 28 MiB, for about 5% more CPU.
  - Runs differed by up to 4 s only after the last byte: the torrent's task flushed the whole
    download to disk before it said so (`piece_gained`). It races with the flusher of completed
    files, so it didn't happen every time, and older builds have it too. Flushed beside the task,
    every one of 36 downloads says it is finished within 0.8 s of the last byte.
  - 18 downloads with all of it: peak 40 to 55 MiB, median 50. The host was busy (8 cores of
    another job), and TCP lost packets in about half the runs. The rest took 42.9 to 43.9 s.
- A server that just started holds 4.0 MiB of live heap and 14.2 MiB that the allocator kept.
  Building the routes builds the whole OpenAPI document and drops it, a likely source. Trims came
  only past 32 MiB of spare memory, so none ever ran. They now also come at 4 MiB when quiet.
- Before step 18 and after it (2026-12-25; harness, no CPU pinning, anonymous memory):
  - No torrents (S5-0, two runs before and three after, one of those with the host busy): 17 to
    18 MiB throughout before; now the same for two minutes, then 9 to 10 MiB. Three servers of
    each build outside the harness, after seven minutes: 23 to 24 MiB before, 14 to 17 MiB now.
  - 10,000 torrents (S5-10k, three runs each): no real change, median peak 291 and 288 MiB.
  - One seeder (S1 over TCP, six runs each): no real change, median peak 29 and 32 MiB (28 to 36
    in all), with the same CPU time.
  - Tried and dropped: one trim as soon as the server listens. A minute later it still held about
    21 MiB, and S1 peaked the same. So most of what a start leaves is freed after that, or can't
    be returned yet.

## Open questions

None.

Answered:

- Plugin runtimes stay separate (all of the seedbox's plugins take under 20 MiB).
- Idle torrents' metadata goes on disk, for everyone (the user, 2026-12-23: "metadata on disk
  is fine"). They also asked about a "low RAM" option instead: advised against for this, since
  it costs one small read when a torrent wakes. An option is for real trade-offs, like smaller
  download buffers.

## Not to do

- Don't change anything on the seedbox without a yes. Reading is fine.
- Don't charge shared memory twice: a swarm in two spaces holds its pieces once.
