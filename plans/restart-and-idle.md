# Faster restarts, then less idle CPU

Goal (the user, 2026-12-29: "Yes" to "should I start on the slower restarts, then idle CPU?"): undo what 0.6.5 lost against `ff404207` in the client benchmarks (S5), and be first again. Earlier: "we want all our performance to be the _BEST_".

Where it stands (published, pinned to 4 cores):

- Restart until every torrent is ready: 0.20 → 0.24 s with no torrents, 0.31 → 0.39 s with 1,000 (Transmission 0.34 s), 0.97 → 1.37 s with 10,000 (still fastest).
- Idle CPU, percent of a core: 0.087 → 0.094, 0.31 → 0.35, 2.12 → 2.29.

## Decisions

- Restarts first, then idle CPU.
- Memory must not go up: glibc stays at four memory pools, although more would save some CPU while starting.
- Measure one change at a time, with old and new taking turns.

## How it is measured

Outside the bench harness, on the build host: `~/apitorrent-restart/restart.py` starts a binary on a kept state (0, 1,000, or 10,000 torrents of 64 KiB), asks the API every 5 ms, and stops it. With `taskset` to 4 cores, `old` is `ff404207` and `new` is 0.6.5, both taken from the benchmark images. It shows the same loss as the harness; its times are shorter, as there is no container to start and the disk cache is warm.

| Torrents | old | new |
|---|---|---|
| 0 | 29 ms | 40 ms |
| 1,000 | 96 ms | 134 ms |
| 10,000 | 733 ms | 984 ms |

## Steps

1. [x] Reproduce it outside the harness.
2. [x] Find what takes longer (see Findings).
3. [x] The local key is written without waiting for the disk.
4. [x] Restoring doesn't ask the database about each torrent again.
5. [x] Restoring doesn't walk every torrent for each torrent, and doesn't tell the engine what is the default anyway.
6. [x] The system's certificates are read once at a start (they serve for 10 s), with sessions kept apart per client as before.
7. [x] Idle: the plugin watchdog sleeps until a turn can be over its limit.
8. [x] Idle: saving asks and writes only what changed, and doesn't go to another thread and back for each torrent.
9. [x] Idle: seeding time is counted every 5 s unless a seed limit is in effect, and saved every 5 minutes, on stop, and before a backup. Looking for finished torrents no longer builds a set of all torrents every second.
10. [x] Checks and push (`3a7f521e`).
11. [x] `it_runs_for_new_and_finished_torrents` failed on macOS in two of the three CI runs since `3a7f521e`: `ran 3 of 4 times`. See "The missing finish" below. Fixed in `08a2bd4c` (not by this thread), where every CI job passed. The second gap is closed after that, with a test that hears the changes late.
12. [x] S5 measured again with the harness, with 0.6.7, on 2026-12-31 from 12:30 to 1:34 AM PST. All 24 rounds passed, and the pinning and the mount were undone. Restarts: 0.20, 0.32, and 0.86 s with 0, 1,000, and 10,000 torrents; idle CPU 0.022, 0.22, and 1.72%. Memory with 1,000 torrents rose from 43.5 to 47.1 MiB (see 2026-12-31 under Findings). The published text says that S5 is from 0.6.7 and the rest of apitorrent's results from 0.6.5.
13. [x] At most 50 announces at once for each tracker and kind of torrent (`engine::turns`). See 2026-12-31 under Findings.

## Findings

2026-12-29:

- **No torrents, +11 ms:** `make_local_key` (new with `ready-to-restart`) writes its file with `fsync`, which took 7 to 15 ms, on the way to opening the API. The key is new at every start, so nothing is lost if the write doesn't survive a power cut.
- **10,000 torrents, +270 ms, all of it in `Core::restore`** (567 → 836 ms by the log): `shelve` (piece hashes leave memory, `3b75bca6`) asks the database whether it has the torrent, each time on another thread and back. The restore has just read these rows from there.
- Older than 0.6.5: `sync_file_handling` walks all torrents to find the entries of one, for every torrent restored, so that part grows with the square of their number.
- Older than 0.6.5: the system's certificates are read and parsed five times at every start, about 1.6 ms each.
- New but not on the critical thread: before every announce, `Uplink::sources` opens two UDP sockets to learn the address packets leave from.
- Four memory pools instead of glibc's default cost about 0.1 s of CPU with 10,000 torrents on 4 cores, and next to no time.

Later on 2026-12-29:

- **Restarts, medians of nine on 4 cores, taking turns, `ff404207` / 0.6.5 / now:** no torrents 31 / 44 / 28 ms; 1,000: 100 / 146 / 113 ms; 10,000: 808 / 1,303 / 700 ms. With 1,000 it is still 13 ms behind `ff404207`.
- **Memory (anonymous), `ff404207` / 0.6.5 / now:** 1,000 torrents 54 / 47 / 46 MiB; 10,000: 339 / 263 / 266 MiB.
- **Tried and dropped:** restoring up to eight torrents side by side (slower on 4 cores, 132 against 109 ms and 645 against 593 ms; faster only on 24 cores, for much more CPU), and holding every torrent back until all are restored (150 to 159 ms, and 728 to 781 ms).
- **Left as it is:** the look at the own address before each announce. It keeps an old public address from being told over a VPN that has just come up.
- **Idle:** the plugin watchdog woke 50 times a second, in old versions too. A full save sent every torrent to other threads and back twice. With 10,000 torrents, most of the rest was counting seeding time and building a set of all torrents, both every second.
- **Found on the way:** a plugin whose code ran too long after an `await` was stopped, but its run never ended, so callers waited and it wasn't shown as failed. It now ends with the watchdog's reason, and a test covers it.
- **Idle CPU over 60 s with a tracker that answers, percent of a core, `ff404207` / 0.6.5 / now:** no torrents 0.058 / 0.061 / 0.018; 1,000: 0.130 / 0.159 / 0.063; 10,000: 0.75 / 0.77 / 0.37 in one run and 1.06 / 1.26 / 0.51 in another. The process now wakes 6 to 13 times a second, instead of 56 with no torrents. (Without a tracker, failing announces are most of the cost, in every version.)

2026-12-30:

- **The missing finish:** a torrent whose data is already there could be dated as finished before its first summary was published, so nobody was told it had finished. And the task that turns changes into events began watching a new torrent when it got the change, which could be after the torrent finished. Both gaps are older than the faster restarts, which probably made them more likely. Now a torrent is dated only once it has been published, and a change says when it was made. The macOS test passed 30 of 30 times on two cores.
- **Don't run all of `apitorrent-server`'s tests at once on the build host:** they are 56 programs, 71 GB together. Its disk was down to 12 GB. Run its unit tests, and leave the rest to CI or do a few at a time.
- The fuzz job passed in the CI runs for `34cada1d`, so no rerun is needed.

2026-12-31, the memory with 1,000 torrents (43.5 to 47.1 MiB in the harness):

- **It isn't more data.** What the server has in use is the same in 0.6.5 and 0.6.7 (15.8 MB for the torrents, 11 MB for the rest of the heap). The difference is memory that was freed but that glibc still holds after the trim, most likely because something small is still in use on the same pages.
- **It comes from the faster restart** (`3a7f521e`). Medians of 20 starts on 4 cores, 1 s after the start / settled after the trim: 0.6.5 50.4 / 39.2 MiB, the commit before it 51.4 / 39.3, `3a7f521e` 54.3 / 40.0, 0.6.7 54.0 / 39.8. Some starts end at 42 to 43 MiB, which 0.6.5 never did. The harness showed a bigger rise (3.6 MiB) than these tests (about 1 MiB), and that part isn't explained.
- **It only shows** when a tracker answers the announces and there is more than one memory pool. With one pool, both versions use 44 MiB after the start.
- **Tried, settled median (mean) with the code of 0.6.10:** as it is 39.7 (40.0); at most 50 announces at once 38.8 (39.2); two pools 36.8 (36.8); one pool 34.7 (35.0).
- **Two pools cost restarts:** 10,000 torrents were ready in 1.10, 1.02, and 1.08 s with two, against 1.00, 0.92, and 0.96 s with four (three passes, taking turns). With 1,000 the difference was at most 15 ms, either way. Transfers over loopback were too noisy to tell. So four pools stay.
- **Then done, the limit on announces at once** (the user, 2026-12-31: "sure, i trust your rec"), step 13. Seeds and torrents that want peers each have a line of 50 at each tracker. A turn ends with the answer or after 1 s, because with a tracker that is down, 10,000 torrents would otherwise wait over an hour and a half before the last one tries its next tracker. A `stopped` goes at once and takes what is still in line out of it, so no late `started` follows it.
- **Real restarts on 4 cores, a tracker that answers after 50 ms, without / with the limit (medians of five and three):** 1,000 torrents ready in 0.32 / 0.19 s, at most 577 / 50 announces at once, the tracker told of all after 0.27 / 1.1 s, peak memory 117 / 117 MiB. 10,000: ready in 2.46 / 1.28 s, at most 3,660 / 50 at once, all told after 2.6 / 11.2 s, peak 530 / 380 MiB. Other work was running on the machine, and the two took turns. The settled memory wasn't measured again.
- A waiting announce must stay small: the first version kept the whole request's 32 KB for each. Now it is made when its turn comes.
- Not limited: `stopped`. Stopping the server with 10,000 torrents still tells the tracker about all of them at once, because there is little time then.
