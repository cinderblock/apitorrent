# Client benchmarks

## Goal

Reproducible, fair benchmarks of apitorrent against other BitTorrent clients, run on a
server, with published reports (method, configs, raw data, variance) that hold up on
r/rust and Show HN. Asked for by the user 2026-12-07 ("do it. use Neon to help design the
tests and write the reports"). Nothing in the launch copy waits on this.

## Environment

- Worktree: `C:\Users\camer\.t3\worktrees\apitorrent\t3-client-benchmarks-a8b6c22a7717651c`,
  branch `t3/client-benchmarks`. Repo is public.
- Existing benchmark: `crates/apitorrent-engine/tests/throughput.rs` (ignored, in-process,
  loopback, apitorrent to apitorrent only).
- Hosts (both need the user's per-change yes):
  - The build host: Ryzen 9 7900X3D (12C/24T, two CCDs: V-cache and high-clock), 128 GB, NVMe,
    Ubuntu 26.04. Shared with another person's workloads.
  - The seedbox: Xeon E3-1271 v3 (4C/8T), 32 GB, 4x10 TB HDD, Ubuntu 24.04. Production Deluge
    seeds from it.
- Neon: T3 provider `antigravity`, model `gemini-4-neon`, `thought_level: high`.
  Proposal: [Neon: benchmark methodology proposal](t3-thread://v2/ab3781d7-a1dd-4bbb-b3e9-6331e19b7569/thread:delegated-task:command%3Amcp%3A9945b5fb-d173-4236-aed8-3fc3b2290ae9%3Adelegate-task%3Ad9afd1ea-c707-4cd0-94c0-093017e30497).
  Critique: [Neon: critique merged benchmark design](t3-thread://v2/ab3781d7-a1dd-4bbb-b3e9-6331e19b7569/thread:delegated-task:command%3Amcp%3Ada87792c-250b-49d0-90ec-7b2070142fbf%3Adelegate-task%3A800ccbfd-6e51-4c62-b8d4-fb62a98245e6).

## Decisions already made (don't re-ask)

- Every client in a container pinned by digest, isolated network, own torrents, own
  tracker and seeders; never public swarms or real trackers (brief, 2026-12-07).
- Harness checked in under `bench/`, scripted end to end.
- Real runs on a server only; this machine gets tiny smoke runs that leave nothing behind.
- Neon designs with me and drafts/reviews the reports.
- Results stay in the repo; posting anywhere else belongs to the publish thread.
- Design draft 2 approved, rqbit included (the user, 2026-12-07: "sounds great. do it").
  Build host changes still need a yes on the exact staged commands.
- The user, 2026-12-08 ~4:20 AM PST (answers to the four night-run questions):
  - S5 redesign approved (loaded state built once per suite; add-to-seeding reported once
    per client).
  - CPU pinning on the build host approved for each night only: before the night,
    `sudo systemctl set-property --runtime user-1000.slice AllowedCPUs=0-5,10-17,22-23`
    and `docker update --cpuset-cpus 0-5,10-17,22-23` on each non-bench container;
    right after, `AllowedCPUs=` and `--cpuset-cpus 0-23`.
  - Fix the uTP upload stall first, in its own thread; the nights run on the fixed build.
    Thread: "Fix apitorrent uTP upload stall to libtorrent peers" (`mcp:503a28b8-b9dd-47a7-a178-2520468c8ca1`,
    branch `t3/fix-utp-stalled-connections`). When it lands on master: merge master into
    this branch, sync, rerun the smoke seed cell (`--only 'smoke-seed/.*/apitorrent$'`).
  - Night 1 starts the evening of 2026-12-08 (not earlier).
- The user, 2026-12-09 ~12:30 AM PST ("Stop, widen pinning"): night 1 stopped (most runs
  disturbed); bench containers move to their own top-level slice, and the per-night pinning
  is now `sudo systemctl set-property --runtime system.slice AllowedCPUs=0-5,10-17,22-23` and
  the same for `user.slice` (all users), reverted with `AllowedCPUs=` on both
  right after. This replaces the user-1000.slice and `docker update` pinning above.
- The user, 2026-12-09 ~12:40 AM PST: "start at 4am not 6pm". Night 1 restarts
  2026-12-09 4:00 AM PST; later nights also start at 4:00 AM PST unless the user says otherwise.
- Harness shape: a Bun/TypeScript controller in a privileged container (Docker socket,
  host PID and cgroup namespaces) drives everything; it builds the data plane itself
  (veth pairs from each client's netns into a router netns, shaped with tc on both ends,
  nftables in the router), so client containers get no extra capabilities. Every client
  built from upstream source on one pinned `debian:trixie-slim`, each project's own
  release build type. Torrents made with libtorrent's Python bindings (neutral tool),
  payloads from an `openssl` ChaCha20 stream.
- The user, 2026-12-23 ~9:07 AM PST: "Ok" to
  publishing the reports, and "Ok. Run them behind the pacer" to the first two speed ideas on a
  separate branch. Push to master only after the orchestrator says the Gaps batch has landed; merge
  master once, then (ISSUES.md conflicts). The pacer is T3 Code's usage pacer: the speed work starts
  from a timed message (1:00 PM PST), low priority, no extra subagents or repeated reviews.

## Plan

1. [x] Survey repo, hosts.
2. [x] Design with Neon: proposal, then critique of the merged design (draft 2 below).
3. [x] Show the user the design; get a yes before building.
4. [x] Build `bench/` harness (images, router, tracker, runner, collectors, analysis).
   Typechecks and unit tests pass locally; nothing has run under Docker yet.
5. [x] Stage the build host's setup commands (done, approved); smoke run there
   (passes 1–3 done, results in `bench/results/2026-12-07-smoke-3/`; smoke-5
   reran the libtorrent 1.2 and recheck cells after their fixes and both pass, results in
   `bench/results/2026-12-07-smoke-5/`); the uTP fix (master 3b6b790, merged in
   42ef46d) confirmed by smoke-6 (`bench/results/2026-12-08-smoke-6/`); then the
   night runs. Night 1 ran 2026-12-08 6:01 PM – 12:34 AM PST and was stopped (outside load;
   partial results in `bench/results/2026-12-08-night1-aborted/`, not for the
   report). Night 1 done: 2026-12-09 4:00 AM – 1:33 PM PST with the slice pinning, results in
   `bench/results/2026-12-09-night1/` (386 attempts, 348 clean, 0 outside load,
   0 failed; the 38 flagged are reference-limited, see Findings); pinning reverted (log shows
   both slices `AllowedCPUs=`). Night 2 done: 2026-12-10 4:00 AM – 4:16 PM PST, results in
   `bench/results/2026-12-10-night2/` (2ee7e38; 317 attempts, 234 clean, 55
   reference-limited, 28 failed, 0 outside load; 9 cells given up, see Findings); pinning
   reverted. Night 3 didn't run 2026-12-11: the 4:00 AM wake-up never fired (found pending
   at 11 AM). Night 3 done: 2026-12-12 4:03 AM – 6:22 PM PST (14.3 h; `estimate` said
   8.9 h, so the estimator is low: rounds are a warmup plus 7 measured, ~1.9 h each), then
   the night 2 reruns 6:22–6:44 PM (30 runs, 0 failed); pinning reverted (log shows both
   slices `AllowedCPUs=`). Results in `bench/results/2026-12-12-night3/` and
   `bench/results/2026-12-12-night2-reruns/` on the build host (ca85023). 361 attempts,
   358 ok, 0 tainted by outside load (another project's sharedcopper builds ran all day,
   15-min load up to ~11, and pinning kept them off CPUs 6–9); one cell given up, S5-0
   rtorrent, a harness bug: our XML-RPC reader rejected rTorrent's empty list
   `<array><data/></array>` (fixed in 36d8970; the build host clone synced to 6e618b6
   2026-12-12 7:20 PM PST; an unpinned `verify.sh` run checks the fix, and the measured
   rerun goes in night 4's rerun slot). Command was: `~/apitorrent-bench-night.sh night3 2026-12-12-night3 night2
   '^(S10-hybrid/.*/apitorrent|S3/.*/(apitorrent|rqbit)|S2/.*/apitorrent)$' 2026-12-12-night2-reruns`
   (log `~/apitorrent-bench-night3.log`); the optional last three arguments rerun the three
   cells fixed since night 2 under the same pinning, into their own results directory. The
   script pins on start and reverts on exit (trap). Night 3 is the first night built with
   the engine fixes 22df1cb (hybrid handshake; on master as 8307793) and 0efd252 (per-file
   flush on completion; on master as f378520, CI green), plus 68ebe2a and b5fc3e7 (flushes
   off the torrent's task, many files at once; on master as a9d8f58, CI green) and ca85023
   (uTP 4 MiB receive window; on master as b96a440, CI green); see Findings. The build host clone is
   at ca85023. **Night 4 (2026-12-13) ran only its reruns.** It started at 4:00 AM PST
   and hung on Deluge at 10k (Findings). After the restart at 6:18 AM PST at d226b85, the
   main suite refused to resume: `Error: apitorrent-bench/apitorrent changed since this
   suite started (sha256:169049ea… -> sha256:f57d58a7…); use a new BENCH_RESULTS`. The
   S4 rerun (108 runs, 6:19–8:56 AM PST) and the S5-0 rTorrent rerun (8/8 ok, done 9:14 AM
   PST) ran under pinning, which was reverted at the end. The tagged apitorrent image
   (f57d58a7, built 2026-12-12 10:14 PM PST from the same engine source) is the one both
   reruns used. **Night 4 main suite, 2026-12-14 (current).** At 4:01 AM PST the build host was
   busy (load 35: another thread's takkel Chromium build at -j24, a KiCadWeb wasm build at
   -j24 in docker, and an autorouter Freerouting run). Pinning keeps them off CPUs 6–9, but
   the reference peers share the other cores with them, so the night waited
   (`~/apitorrent-bench-wait-start.sh`: start once the 5-min load is under 10 on two checks
   5 min apart) and started at 5:47 AM PST. It sat 35 min in the apitorrent 10k loaded
   template's wait-for-quiet loop (harness bug, Findings), was stopped at 6:39 AM PST
   (log `~/apitorrent-bench-night4b-stuck.log`), fixed in 2773eef, and refused to resume
   because the apitorrent image ID changed again on rebuild (log
   `~/apitorrent-bench-night4b-guard.log`; fixed in af27bd4, Findings). **Restarted fresh at
   ~6:43 AM PST at af27bd4:** `~/apitorrent-bench-night.sh night4 2026-12-14-night4b
   night2 '^S4/ootb/.*/transmission$' 2026-12-14-s4-transmission-ootb-b` (log
   `~/apitorrent-bench-night4b.log`). The abandoned dirs `2026-12-14-night4` and
   `2026-12-14-s4-transmission-ootb` are not results. **Done: main suite 74 of 74
   runs ok, 0 cells failed, 0 taints (finished 1:40 PM PST); the Transmission ootb S4
   rerun 6 of 6 ok (finished 2:02 PM PST); pinning reverted 2:02 PM PST** (both slices
   `AllowedCPUs=` empty, checked 4:15 PM PST). Results:
   `bench/results/2026-12-14-night4b/summary.md` and
   `bench/results/2026-12-14-s4-transmission-ootb-b/summary.md` (on the build host).
   All six 10k loaded templates built (to all seeding: qBittorrent 10,004 s, Deluge 15.5,
   rqbit 22.5, apitorrent 195 (all in the adds, Findings), rTorrent 46.2, Transmission 6.3).
   The new quiet wait gave up after 120 s for rqbit (0.19 cores) and rTorrent (0.87 cores),
   then stopped them gracefully, as designed. S5-10k all ready, median: apitorrent 1.30 s,
   Transmission 2.09, qBittorrent 3.27, Deluge 8.91 (35 "asking again" re-asks over the
   night, none failed), rTorrent 14.3, rqbit 25.0. Idle at 10k: apitorrent 7.5% CPU and
   3,829 wakeups/s (Transmission 0.84% and 61/s; Findings). Transmission ootb S4: 170 s
   (165–171), 403 Mbit/s, seeder status max 21.3 s, 2 status timeouts in 6 rounds.
   Built with c5a08d8 (SQLite NORMAL), c141243
   (S4 design), 2ee82be (read pool) and 69a4649 (send budget). The 2026-12-13 command was:
   `~/apitorrent-bench-night.sh night4 2026-12-13-night4 night2 '^S4/'
   2026-12-13-s4 night3 '^S5-0/.*/rtorrent$' 2026-12-13-s5-0-rtorrent`
   (the script now takes several rerun triples; log `~/apitorrent-bench-night4.log`). The
   S4 rerun is every client's S4 cells in the new design (108 runs). Expect ~13 h: the
   qBittorrent 10k template alone may take ~2.8 h (its 1k took 1,001 s).
   (`bun src/cli.ts estimate`: night1 7.8 h (took 9.5 h), night2 8.4 h (took 12.3 h, 3.5 h
   of it retries of given-up cells), night3 8.9 h (took 14.3 h; rounds are a warmup plus 7),
   night4 now says 21.4 h because it counts 10,000 s of template for every client.)
   **Final apitorrent rerun, 2026-12-15 (done):** started 4:05 AM PST (load was low),
   finished 10:14 AM PST, pinning reverted. Every apitorrent cell at master 5689470
   (clone 45ac810): night1 102 runs, night2 55, night3 64, night4 8; 0 cells failed.
   Results `bench/results/2026-12-15-apitorrent-night{1,2,3,4}/summary.md` (on
   the build host); old-vs-new table via `~/apitorrent-bench-compare.py` (Findings). The
   S9 there was 39 s, a connect-rate bug since fixed (Findings), so this set is replaced.
   **Second final rerun, 2026-12-16 (done):** started 4:05 AM PST (load 0.42), pinning
   applied and reverted (both slices `AllowedCPUs=` empty at 10:22 AM PST), finished
   10:22 AM PST. Every apitorrent cell at master 5bfc3f3 (clone 36e080a, source equal to
   master): night1 102 runs, night2 66, night3 64, night4 8; **0 cells failed**. Logs
   `~/apitorrent-bench-final2-wait.log` and `~/apitorrent-bench-final2.log`, results
   `bench/results/2026-12-16-apitorrent-night{1,2,3,4}/summary.md` (on
   the build host). The report's apitorrent columns come from these (comparison in Findings).
   Not in it: 2275519 (open-file limit), 926822f and 84b6eae (shutdown, partial pieces,
   open-files setting); merge master into this branch next.
6. [x] Investigate anomalies; engine problems into `ISSUES.md` or fixed as own commits.
   S9 regression found and fixed (Findings). Open: S5-10k idle still 2.25% / 506
   wakeups/s in the bench (2026-12-16) (the scale example shows 1.1% / 16; the bench instance runs
   more services); the qBittorrent reference peer saturating on uTP (report note).
7. [x] Reports: Neon drafted, I rewrote, fresh Neon review applied (2026-12-20).
   `bench/RESULTS.md`, `bench/METHODOLOGY.md`.
8. [x] Third apitorrent rerun, before publishing (approved by the user 2026-12-21:
   "yes, rerun them at 4am"; pinning for this night included). All apitorrent cells at master
   ee04e23f (clone aafc9163), then rqbit's S5 cells with live status in the timed list call.
   `~/apitorrent-bench-final3.sh` on the build host waits for 4:00 AM PST and load under 10, and
   gives up at 10:00 AM. Logs `~/apitorrent-bench-final3-wait.log`, `~/apitorrent-bench-final3.log`;
   results `bench/results/2026-12-21-{apitorrent-night1..4,rqbit-s5,rqbit-s5-10k}`.
   Pre-flight build and smoke: `~/apitorrent-bench-pre3.sh`, `.log`. The bench disk is
   mounted again (`/dev/loop18`). After: copy back, commit, new `SOURCES` in `report.ts`,
   refill and re-check the prose (reports say the rqbit list has no live status), `fstrim`,
   unmount.
   **Ran 2026-12-21, 4:05-11:43 AM PST; pinning reverted.** apitorrent's cells and rqbit's S5-0
   and S5-1k: 0 failed. rqbit's S5-10k failed (2 of 8 rounds ran, 1 of them a warmup). All six
   result dirs copied back (293 files, SHA-256 checked) and committed. **The host was too busy to publish the timings** (Findings), so
   `SOURCES` and the reports stay on 2026-12-16 until question 12 is answered.
   Not used: the host was busy.
8b. [x] Fourth rerun, 2026-12-22 4:00 AM PST (approved 2026-12-21, "yes", with that
   night's pinning and the heavy jobs held). Same cells as step 8, at master ff404207 (clone
   7a4f1fb8), with the new `--quiet-cores 3 --until 2026-12-22T12:00-08:00`. Script
   `~/apitorrent-bench-final4.sh`, logs `~/apitorrent-bench-final4-wait.log` and
   `~/apitorrent-bench-final4.log`; results `bench/results/2026-12-22-*`. Pre-flight:
   `~/apitorrent-bench-pre4.sh`, `.log`. The blower-sim, SharedCopper, and takkel threads were
   asked to keep the build host quiet from 4 AM to about noon. After: as step 8.
   **Ran 2026-12-22, 4:20 AM-12:05 PM PST; pinning reverted; 0 cells failed.** All 29 apitorrent
   cells and rqbit's S5-0 and S5-1k are complete; rqbit's S5-10k stopped at the noon deadline
   after 1 measured round of 7, so the report keeps its older cell (no live status). Results
   copied back (291 files, SHA-256 checked); disk image trimmed, still mounted for question 13.
   Reports refilled and their text redone on this run. Fresh Neon review applied.
8c. [x] One more pinned night, 2026-12-23 4:00 AM PST (approved 2026-12-22, "yes", with
   that night's pinning and the heavy jobs held). Transmission's S4 with default settings first, then
   every other client's S5-10k (rqbit's with live status) and qBittorrent (libtorrent 1.2)'s S6;
   about 5 h, no run after noon. Clone at 2774c7d0 (same crates as 7a4f1fb8). Script
   `~/apitorrent-bench-final5.sh`, logs `~/apitorrent-bench-final5-wait.log` and
   `~/apitorrent-bench-final5.log`; results `bench/results/2026-12-23-{s4-transmission-ootb,night4-others}`.
   qBittorrent's 10,000-torrent template takes ~2.8 h (its own checking queue, about one torrent a
   second), too long for the night, so `~/apitorrent-bench-prebuild5.sh` (`.log`) builds it and runs
   the unmeasured round 0 on the afternoon of 2026-12-22, unpinned, in the same results folder; the
   night resumes from round 1. If its adding time or CPU is published, say that in METHODOLOGY.
   Pre-flight `~/apitorrent-bench-pre5.sh`, `.log`. Asked to stay quiet: M12c (SharedCopper) and the
   blower simulation. The clone's untracked 2026-12-22 results matched the commit (291 files) and
   were moved to `~/ephemeral/apitorrent/results-2026-12-22-untracked`. **Both preparations done**
   (checked 2026-12-22 6:15 PM PST): the pre-flight ran 6 of 6 with real `hostCoresMean` readings
   (2.1–3.7 cores); the prebuild took 2:42–5:36 PM PST (all seeding 10,004.9 s), round 0 ran, exit 4
   as expected. The host was busy meanwhile (19.3 cores in round 0: blower simulation and a CI build),
   which only touches the unmeasured round and the template's build. The blower thread says it will
   stop or pause by 4:00 AM. **Night done 2026-12-23,
   4:05-7:32 AM PST:** 54 of 54 runs ok, 0 tainted, pinning reverted (both slices empty). Copied back,
   68 files, hashes match. SOURCES repointed, reports refilled and corrected. **qBittorrent's S5-10k
   `r5 a1`, judged: kept.** Its restart, list, and idle parts ended before the other build began
   (7:15:14 AM); only its stop overlapped (7:14:14-7:19:11 AM; other work 8.2 cores on average, 0.1%
   of the client's cores): 297 s against 180-181 s. The median stop is 181 s with or without it, so no
   rerun is needed; METHODOLOGY says so. The load check didn't cover the stop: fixed in `runner.ts`.
   Transmission's S4 with default settings: 170 -> 121 s on a quiet host. rqbit's S5-10k list with
   live status: 21.3 ms against apitorrent's 17.8 (was 6.82 without). Earlier-run counts are now 34
   of 125 with a round above load 8, none mostly busy. Neon review done, 5 findings applied; the main
   one: rqbit's disturbed S5-0 round (`r4`, stop 43 s) turns an rqbit win on stop into a tie, now
   said in both reports. Next: publish (the user said yes).
   Bench disk trimmed, unmounted, and detached 2026-12-23 8:31 AM PST; the image file is kept.
   Pushes to master wait for the orchestrator thread's go too.
9. [x] Published to master 2026-12-23, after v0.5.0 (the user's "Ok", ~9:07 AM PST), with a merge
   commit, not a squash: RESULTS.md names commits that are only on this branch. **Before publishing (2026-12-23), the
   unpushed commits from cffc416a on got new ids, to edit a note in this plan:**
   7a4f1fb8 is now 1d74620e, and 2774c7d0 is 01088162 (`REISSUED` in `report.ts`). Every id changed
   once more later that day; this plan has the new ones, and only the raw records keep old ones.
10. [x] All 29 apitorrent cells again with 0.6.10 (`5582d3a5`), so that the report has one version of
   apitorrent. The user, 2026-12-31: a rerun when the build host is free, then "apitorrent only"; the same
   answer covered that night's pinning and a new bench disk. Night of 2026-12-31, 11:00 PM to 4:52 AM
   PST: 192 rounds kept (29 of them warm-ups), no cell failed, 9 attempts repeated (7 for other work
   on the host, 2 for the seeder), none published as tainted. Pinning and mount undone. Results in
   `bench/results/2027-01-01-apitorrent-night{1,2,3,4}`, all 219 files checked by SHA-256.
   - **Against 0.6.5 (and 0.6.7 in S5):** no time got slower beyond the spread. CPU for seeding over
     TCP is 6 to 8% lower, and over the lossy link 3 to 5%. S3's start-up is 0.61 s in four of five
     rounds instead of 1.60, but the download takes the same 21.1 s. The list of 10,000 torrents took 10.2 ms instead of 15.5
     (it varies between about 10 and 16).
   - **Memory with a 512 MiB limit:** 135 to 140 MiB in three of five rounds, two of them on a quiet
     host. Older builds did it too (ISSUES.md).
   - **The host was busier than on 2026-12-29** until about 3 AM: other work averaged more than one
     core in 31 of 163 measured rounds, at most 3.6. METHODOLOGY says so.
   - **The tie rule's "faster of the two `iperf3` speeds" now decides one result**, in our favor: S7
     over uTP against Transmission, qBittorrent seeding. METHODOLOGY says so. Rule not changed.
   - **Published 2027-01-01** as `0ce13caf`. CI passed on its second attempt: a Windows engine test
     failed once, unrelated to the benchmarks (ISSUES.md, "uTP can stay off after the network changes").

## Design (draft 2, after Neon's critique)

**Clients.** One glibc base image pinned by digest; each client from the distro package
if current, else built from the upstream tag (`-O2`, portable, no `-march=native`):
apitorrent (pinned commit, release features `embedded-ui,first-party-plugins`, release
profile as shipped), qBittorrent-nox 5.3.x, Transmission 4.1.x, Deluge 2.2.0, rTorrent
0.16.x, and rqbit as a bonus column. Appendix: qBittorrent-nox on libtorrent 1.2 for S1,
S4, S6 (qBittorrent 5.3 itself suggests the 1.2 build for heavy seeding). No
linuxserver.io images. Manifest records versions, linked libtorrent/OpenSSL/glibc,
compiler and LTO flags, and whether SHA-NI is used.

**Topology.** Two networks per client: management (harness API calls only) and an
`--internal` benchmark network through a router container that does all shaping and
transport enforcement (clients need no `NET_ADMIN`). TSO/GSO/GRO/LRO off and MTU 1500 on
shaped profiles; offloads left on for the unshaped ceiling profile (labelled). Own tracker
(opentracker, pinned, long announce interval). Router nftables counters split peer TCP,
peer UDP and tracker bytes. Every torrent is `private=1` with one tracker URL, in
addition to DHT/LSD/PEX/UPnP/NAT-PMP off in every client's config (apitorrent has no PEX
switch; private is how it stops PEX). `rmem_max`/`wmem_max` raised the same for all and
`RcvbufErrors` logged. `ulimit -n 65536` for all. `iperf3` + ping calibration per suite.

**Transport cells are enforced by the router**, not trusted to config: uTP-only rejects
peer TCP with a reset; TCP-only rejects peer UDP. A run fails if the wrong transport
carried any bytes.

**Profiles.** P1 clean WAN 1 Gbit/s, 20 ms RTT ±2 ms, no forced loss, `fq_codel`
(primary). P2 lossy 200 Mbit/s, 40 ms ±5 ms, 0.05% loss. P3 unshaped (engine ceiling).

**Storage.** A dedicated ext4 filesystem (not shared with Docker or anyone's data) for
download and state dirs, wiped between runs, `sync` then `drop_caches`. tmpfs only for
the ceiling and seeding cells. Three completion times per download: last payload byte on
the wire, client-reported 100%, and durable (after `sync -f`). Output hashes verified
every run.

**Reference peers.** Downloads run against a libtorrent reference (qBittorrent-nox) and a
Transmission reference, reported side by side, never averaged; cells where the client
under test shares the reference's stack are marked and summaries use the cross-stack
number. Swarms and the seeding test use a 50/50 pool. Reference seeders are
pre-calibrated to ≥ 2 Gbit/s unshaped (else the 1.2 build is the libtorrent reference). A
run is tainted if any reference/router thread passes 75% of a core.

**Config tiers.** Out-of-the-box: defaults, only isolation changed. Equalized: transport,
encryption, sparse preallocation, queueing off, and a neutral non-binding ceiling for
everyone (≥ 1000 connections, ≥ 100 per torrent, ≥ 16 upload slots per torrent, global
slots unlimited; apitorrent via its settings and per-torrent limits API). Disk caches
stay at each client's own design (documented, not equalized). Each run records peak
peers, connections and unchoked peers; a cell is flagged if any reached 75% of a limit.
Out-of-the-box cells where a default queue or slot cap binds are tagged.

**Metrics** (from outside the client): wire/client/durable completion times and
goodput; 2 Hz throughput curve with ramp-up, steady rate, endgame tail and wasted bytes;
CPU-seconds per GiB (`cpu.stat`); memory on ext4 runs only, as `anon`, page cache
(`file − shmem`), `slab`, `memory.peak`; one `memory.max=512M` run per client with
`memory.events` and PSI; app write amplification (`/proc/*/io` `wchar`) and block write
amplification (`io.stat` after `sync -f`, container still alive); peak open FDs;
startup to all-ready (count = N and nothing checking/loading), API-ready as secondary
labelled sync/async loader; idle CPU from `cpu.stat`, wakeups via `perf stat` on the
cgroup; list-torrents latency over keep-alive with a standard field set, plus payload
bytes. CPU clock, temperature, NVMe temperature per round.

**Host and pinning.** The build host. Client under test on 4 physical cores of the high-clock
CCD, one thread per core, SMT siblings left idle; reference peers, router and tracker on
the other CCD. A 1-core sweep (S1-TCP, S6-warm, S8-forced) shows single- vs
multi-threaded scaling. A host monitor taints and reruns any round with outside load.
The seedbox isn't used (production Deluge on its HDDs, 4 cores).

**Scenarios and budget (about 21 h of runs plus ~12% reruns, three ~8 h nights):**

- S1 1→1, 4 GiB single file, 2 MiB pieces. Out-of-the-box (default transport,
  encryption) on ext4/P1, both refs. Equalized TCP-only and uTP-only on ext4/P1, both
  refs. Ceiling on tmpfs/P3, plus `memory.max=512M`.
- S2 4 seeders (15/30/60/100 ms, 300 Mbit/s each) → 1, 4 GiB. Both tiers.
- S3 2 GiB in 1,000 files (16 KiB to 10 MiB), 4→1. Equalized.
- S4 seeding: 4 × 256 MiB torrents to 8 leechers, leecher↔leecher blocked. Both tiers on
  ext4, Equalized on tmpfs.
- S5 0 / 1k / 10k torrents: startup and API latency (1 warmup + 7), idle windows
  (5 × 180 s; 10k window 310 s to catch apitorrent's 300 s fingerprint timer). One tier.
- S6 recheck 4 GiB, cold and warm (warm confirmed resident). Equalized.
- S7 lossy WAN 512 MiB, TCP and uTP. Equalized.
- S8 encryption forced, 2 GiB (off baseline = S1 Equalized TCP). Equalized.
- S9 burst-add 100 × 16 MiB. Equalized only (default queues would dominate).
- S10 v2 and hybrid, 2 GiB, where the tested versions support them. Equalized.

**Stats.** 1 warmup + 5 rounds (7 for S5–S7), client order shuffled each round with a
recorded seed. Median, IQR, min–max, every raw point. No bootstrap CIs (false precision at
this n). Pre-registered tie: link-saturated (≥ 95% of the iperf3 ceiling; then compare
CPU and memory), or medians within 5%, or overlapping IQRs. IQR/median > 10% means
investigate and rerun before publishing.

**Outputs.** `bench/` (harness, Dockerfiles, per-client configs for each tier),
`bench/results/<date>/` (raw data, `run-manifest.json`), `bench/METHODOLOGY.md`,
`bench/RESULTS.md` with "Where apitorrent is slower" near the top. Wording: "not tested in
this version", never "can't".

## Deviations from draft 2 (made while building; say so in METHODOLOGY.md)

- No netem jitter on P1/P2: netem jitter reorders packets, which tests reordering more
  than latency. No `fq_codel` either: the link is netem with a queue of one
  bandwidth-delay product (at least 1000 packets) on each end.
- S8 uses the same 4 GiB file as its baseline (S1 equalized TCP), against the cross-stack
  reference only.
- Reference peers take the cell's encryption setting (off / required / default), not
  their own defaults: a mixed policy made encrypted handshakes fail in "off" cells.
- Four suites, not three nights: S5 at 10k torrents (310 s idle windows, 7 rounds) fills
  most of a night by itself.
- Reference-seeder calibration is its own suite (`calibrate`: each reference seeds the
  other, unshaped, to tmpfs).
- Taint thresholds: outside load on the client's cores or its idle siblings above 10%
  (mean over the transfer), or a reference thread above 75% of a core; a tainted run is
  retried up to 3 attempts, and the last clean one counts.
- The Deluge adapter asks `core.get_torrents_status` again after 2 s without an answer, as
  Deluge's UIs keep polling (see Findings, night 4 hang). The log counts every re-ask.
- S4 polls the seeder's status on its own loop, apart from the leechers' completion; a
  seeder status call that times out (30 s) is counted, not fatal, and the slowest answer
  is reported (see Findings, S4 rerun, Transmission ootb).

## Findings

- **The build host's disk filled up (0 bytes free, 2026-12-21 12:52 PM PST).** Not from the bench: its
  image is preallocated. `fstrim` of the bench disk gave back about 13 GB. Largest folders:
  `~/build/apitorrent-shared` 209 GB, `~/ephemeral/takkel` 128 GB, other build folders
  101 GB; Docker's build cache has 65 GB reclaimable. Other threads own these; this one deleted
  nothing. Another thread cleared `apitorrent-shared/target` (223 GB free at 12:57 PM). takkel got
  its own cleanup thread (the user's request).
  A rerun needs up to about 15 GB for the bench disk to grow back.
- **Some published runs were on a busy host too (found 2026-12-21).** By the 5-minute load average
  recorded before each run, 55 of the 163 published cells have a run that began above 8. Mostly
  1-2 of 5-7 runs, which a median absorbs. Mostly or all busy: apitorrent S5-10k (2026-12-16, 7 of
  7, up to 37), Transmission S4 with default settings (5 of 5, up to 70), qBittorrent (libtorrent
  1.2) S6 (4 of 7), and rqbit S7 TCP from qBittorrent (4 of 7, up to 19). The other clients'
  S5-10k: 2-3 of 7, up to 71. Neither report says so. It also means the 2.25% -> 5.40% idle CPU
  of apitorrent's S5-10k was busy against busy, so a real regression is likelier than I said.
- **The quiet-host pause (2026-12-21).** `run --quiet-cores N` waits before each run while the rest
  of the host (every top-level cgroup but the bench's) uses more than N cores; a run is tainted
  when that averaged over 4 while measured; `--until` stops the suite cleanly (exit 4).
- **The 2026-12-22 rerun ran on a quiet host.** The rest of the host used about 0.2 cores in
  nearly every run; three attempts were flagged for host load (11-15 cores) and each has a clean retry.
  Against 2026-12-16: times within 3% except S3 (20.1 -> 21.3 s), CPU per GiB within 3%.
  - The idle CPU rise seen on 2026-12-21 was the busy host: S5-10k 2.25% -> 2.12%. Wakeups are
    really up (506 -> 610/s at 10k, 128 -> 147 at 1k).
  - Memory: S5-10k 906 -> 364 MiB, S5-1k 106 -> 52.8; but about 8-12 MiB more in nearly every
    other state (S5-0 5.3 -> 14.5). In ISSUES.md, with S3's start-up (0.61 -> 1.60 s).
  - `hostCoresMean` read 0 for S5-0 and S5-1k: their timed part is too short for a reading, and the
    idle window wasn't checked. One rqbit S5-0 idle round had 10 cores of other work, one S5-1k
    round 3.5. Fixed for later runs (runner.ts): idle windows count, and no reading is left out.
  - The "faster of the two iperf3 rates" detail now decides S7 uTP against Transmission (ahead
    instead of a tie), because the lossy link's iperf3 went from 17.5 to 25.1. Kept, and disclosed.
- **The 2026-12-21 rerun ran on a busy host.** `sar` load average: 3-5 at the start, mostly
  10-25 from 5 to 10 AM PST, 30-77 after 10 AM (S5-10k and rqbit's S5 fall there). On
  2026-12-16 it was under 3 for most of the run. Pinning keeps other work off the bench
  cores, but not off shared cache, memory bandwidth, or the disk, and the load gate only
  looks before the start. No round was tainted for host load.
  - Control: rqbit's build is unchanged, yet its S5-1k idle CPU went from 2.30% to 4.0-4.5%
    and S5-0 from 0.012% to 0.020-0.027%.
  - apitorrent, 2026-12-16 -> 2026-12-21: CPU per GiB up 0-14% in nearly every transfer cell;
    S5-10k idle CPU 2.25 -> 5.40%, wakeups 506 -> 617/s, list 16.6 -> 31.7 ms; S5-1k wakeups
    128 -> 147/s. Noise explains much of it; whether ee04e23f also costs more is not settled.
  - With the control complete: rqbit's idle CPU rose x1.7 (S5-0), x1.8 (S5-1k), and x2.2 (S5-10k,
    one round); apitorrent's x1.2, x1.2, and x2.4. Wakeups: rqbit x1.0, x1.3, x1.1; apitorrent
    x1.0, x1.15, x1.2. So noise can explain apitorrent's rise; it doesn't prove there is no
    regression.
  - rqbit's S5-10k: the API didn't answer within 120 s in three attempts of round 2. The two
    rounds that ran took 99 and 103 s to restart, against 25 s on 2026-12-14, so the likely
    cause is the load.
  - With live status, rqbit's list reply grows from 1.4 to 7.6 MB at 10,000 torrents, and at
    1,000 took 2.96 ms (was 0.47), against apitorrent's 1.78 the same morning. apitorrent's own
    reply grew too: 6.3 -> 7.9 MB.
  - Memory depends less on load: S5-10k 906 -> 449 MiB (433-542), S5-1k 106 -> 73.9, S3 121 ->
    86.6; but S2 equalized 178 -> 216, S4 from disk 41.7 -> 54.3, S7 up about 3 MiB, S5-0 5.3 -> 6.6.
  - Master has moved again: b040a32b (2026-12-21) returns freed memory to the system, which
    can change idle memory once more.
- **What limits a single peer (2026-12-20, step 6; read in the exact sources we build,
  tarball SHA-256s as in `versions.json`, and checked in the raw samples).** S1, S7, S8 and
  S10 have one seeder, so per-peer limits decide them; real swarms have many peers.
  - Transmission 4.1.4 over TCP, ~525 Mbit/s in every one-seeder cell, even unshaped: it
    asks one peer for at most `reqq` blocks (the peer's, 2,000 from both references) and
    tops the requests up on its 500 ms timer (`peer-mgr.cc:1151` `BandwidthTimerPeriod`,
    `peer-msgs.cc:2129` `max_available_reqs`). 2,000 x 16 KiB / 0.5 s = 524 Mbit/s. The
    samples show it: exactly 2,004 blocks' worth of bytes, then nothing, every 0.5 s.
  - uTP is capped by the receiver's window over the round trip (20 ms on P1): Transmission
    256 KiB (`peer-io.h:313` `RcvBuf`) = 105 Mbit/s (measured ~105); libtorrent 1 MiB
    (`utp_stream.hpp:874`) = 419 (measured ~400-435); apitorrent 4 MiB since ca85023, so
    the reference seeder runs out of CPU first. This replaces the guess below that the
    qBittorrent reference's sender caps uTP. Downloads from the Transmission seeder over
    uTP take ~98 s for every client, so there the seeder sets the pace.
  - apitorrent's window was raised during this work, because of these benchmarks. Say so.
- **S9 (100 torrents at once) is unstable for qBittorrent, Deluge and Transmission:** over
  all 18 attempts Deluge took 14.5-191 s and qBittorrent 15.6-137 s, apitorrent 15.1-20.2.
  The slow ones sit in steps of about a minute (~15, ~70, ~130, ~190 s), which looks like a
  reconnect timer; not confirmed. Tainted in every round besides. Not ranked.
- **The measured build is behind master on idle memory (found 2026-12-21).** After 5bfc3f3,
  master got d5cffb3e (the picker's 56 KiB table only while fetching; every loaded torrent
  kept one), cef4d678 (v2 piece table only for v2 torrents) and 29eb9357 (piece hashes held
  once). 56 KiB x 10,000 is about 547 MiB of the 906 MiB in S5-10k. Not yet benchmarked.
- **The timed rqbit list call isn't like for like (found by Neon, 2026-12-20).**
  `bench/src/clients/rqbit.ts` `listForLatency` requests `/torrents` without
  `with_stats=true`, so it leaves out live status that the other clients' calls return.
  Both reports say so. Fixing it means rerunning rqbit's S5 cells in a pinned night.
- **iperf3 on P2 reads 17.5-21 Mbit/s down but 172-187 up:** netem on the sending host
  reports its drops to the local TCP stack, which resends at once. S7 only downloads, and
  that data is dropped at the router, so its loss is real.
- **Report tables are generated** (2026-12-20): `bun src/cli.ts report` merges the runs
  listed in `bench/src/report.ts` `SOURCES` (every cell of the four suites, once), applies
  the tie rule and refills the blocks in `bench/RESULTS.md`; `bench/test/report.test.ts`
  fails if the file and the data disagree.
- **Second final rerun (2026-12-16, master 5bfc3f3) against the first (2026-12-15)**
  (medians; `cd ~/apitorrent-bench/bench/results && python3 ~/apitorrent-bench-compare.py
  2026-12-16 2026-12-15` on the build host; the script now takes the new and old date prefixes):
  - **S9 fixed: 39.0 → 17.1 s** (CPU 10.5 → 9.92 s/GiB), better than night 2's 19.6 s.
  - S1 TCP with qBittorrent peers 43.1 → 39.1 s, with Transmission peers 51.1 → 49.1 s;
    S6 cold API 3.59 → 3.19 s (1 core 3.41 → 3.10); S4 ootb 76.5 → 78.9 s.
  - Everything else within ~2%: S1 uTP/ootb/mem512 with qBittorrent 43–41 s, S1-ceiling
    2.79 s, S2 44 s, S3 20.1 s, S4 equalized 72.5–73.0 s, S7 171–271 s, S8 38.1 s, S10
    21.1 s. S5-0 all ready 0.164 s, idle 0.08% / 57/s; S5-1k 0.296 s, 0.28% / 128/s;
    **S5-10k 1.18 → 1.30 s, idle 2.07% → 2.25% / 506/s** (unchanged; still open, step 6).
    10k loaded template: adds 14.5 s, all seeding 14.6 s (12.0 s on 2026-12-15).
  - Tainted every round (the qBittorrent reference peer above 75% of a core, 86–94%):
    S1 uTP, S1 ootb, S1-mem512 with qBittorrent peers, and now also **S9** (it was
    tainted on 2026-12-15 too). Each ran 18 attempts, none clean. The report must say
    these four are limited by the reference peer.
- **Final apitorrent rerun (2026-12-15, master 5689470) against each cell's latest earlier
  result** (medians; `~/apitorrent-bench-compare.py` on the build host):
  - Faster: S1 uTP with qBittorrent peers 86.0 → 44.1 s, S1 ootb with qBittorrent peers
    85.5 → 40.1 s, S1-mem512 85.5 → 40.1 s (the uTP fixes). S5-10k idle 7.53% → 2.07%
    CPU and 3,829 → 507 wakeups/s (still above Transmission 0.84%/61 and qBittorrent
    0.82%/422); all ready 1.30 → 1.18 s. S5-1k idle 0.84% → 0.29%, 388 → 128/s. The 10k
    loaded template: 195 s → 12.0 s to all seeding (adds 12.0 s).
  - **Slower: S9 (burst of 100 × 16 MiB) 19.6 → 39.0 s**, all five rounds 37–40 s (night 2:
    18–21 s). Throughput samples go stop-and-go (about 0.5 s at line rate, 0.5 s at zero,
    repeating) where night 2 ran at line rate once started. Bisecting (below).
  - Within noise or small: S1 TCP with qBittorrent peers 38.4 → 43.1 s (IQR 40.1–43.1),
    with Transmission peers 48.4 → 51.1; S7 uTP/qBittorrent 164 → 172; the rest within
    a few percent.
  - **Reference-peer taints:** apitorrent's uTP and ootb downloads from qBittorrent are
    now fast enough that the qBittorrent reference peer's busiest thread reaches 87–100%
    of a core (limit 75%), so S1 uTP, S1 ootb and S1-mem512 with qBittorrent peers are
    tainted in all rounds (3 attempts each, none clean). Night 1 saw 36–39% there. The
    report must say these three results are limited by the reference peer.
- **S9 bisect (2026-12-15):** S9 alone, back to back, unpinned (diagnostic only):
  `~/apitorrent-bench-s9-bisect.sh` at 877a337 (the branch with 5689470 reverted) into
  `~/apitorrent-bench-debug/s9-without-idle`, then at 45ac810 into `s9-with-idle`; log
  `~/apitorrent-bench-s9-bisect.log`. Started 10:17 AM PST (load 20). Without the idle
  fix: 35–41 s, so not the idle fix. Then each bisect point is the old commit's whole tree
  with today's `bench/` (S9 at 2 rounds, taint retries off; `make-bisect.sh` in the
  session scratchpad; branches `bisect/s9-*` in the clone and in the throwaway worktree
  `%TEMP%/apitorrent-s9-bisect`): bffeabd (night 2) 19–21 s, ca85023 (night 3) 19.0–19.3
  s, **c5a08d8 (SQLite NORMAL) 36–38 s**, 2ee82be 36–38, af27bd4 36–38, 733f69b 37–41,
  45ac810 38–40. **c5a08d8 only exposes it:** with `FULL`, the harness's 100 adds took
  2.7–4.0 s (each waits for a flush), so torrents started staggered; with `NORMAL` all 100
  are added in 0.1 s, start together, and downloading goes stop-and-go. The engine
  problem is 100 torrents starting at once. Suspects: the 256 MiB session memory budget
  (a torrent that can't start a piece only retries at its next 1 s tick) or something
  else tick-paced. Experiments on the current build: 4 GiB memory budget 37–39 s (not
  it); 250 ms tick 17–18 s; **connect-rate bucket with a 1 s burst instead of 250 ms:
  15–19 s.** Cause: torrents retry connecting once a tick, the 30/s connect bucket let
  only 250 ms (~8 attempts) run ahead and dropped the rest, and torrents added together
  tick together, so 200 connections went at ~8/s and downloading went stop-and-go once a
  second. **Fixed** in b882f08 (master **5bfc3f3**, CI green): `Bucket::with_burst`, the
  connect bucket holds one `TICK`; byte buckets keep 250 ms; unit test
  `asking_once_a_second_gets_the_whole_rate`. S9 with the fix: 16.2–17.2 s.

- The build host (read-only look, 2026-12-07 2:33 PM PST): Docker 29.1.3, cgroup v2 (systemd
  driver; `cpuset cpu io memory` available), kernel 7.0.0-44, user `cameron` in `docker`
  and `sudo`. CCD0 = CPUs 0–5 + 12–17, 96 MiB L3 (V-cache); CCD1 = CPUs 6–11 + 18–23,
  32 MiB L3, higher preferred-core rank. So the client under test gets cores 6–9 (siblings
  18–21 left idle), everything else CCD0. Root fs 89% full (205 GB free): the bench disk
  image is 32 GiB. `rmem_max`/`wmem_max` 4 MiB, cubic, `perf_event_paranoid` 4, governor
  `powersave` with EPP `balance_performance` (amd-pstate-epp). Load average 2–10 with
  caddy, ghidra, whisper, farmslicer and others running unpinned, so the taint monitor
  matters. Bun and perf are on the host.
- apitorrent defaults (`crates/apitorrent-engine/src/session.rs`): 60 peers/torrent, 500
  connections, 64 half-open, 30 connects/s, 8 upload slots per torrent, request queue
  min 64 (adaptive to 500), 256 MiB in-flight piece buffers (not a disk cache; reads use
  `pread` and the OS page cache), uTP preferred, encryption `enabled` (not forced).
- Daemon flags cover memory limit, uTP, prefer TCP, encryption, DHT, LSD
  (`crates/apitorrentd/src/main.rs:438`). Global connection limits are in Settings
  (`crates/apitorrent-core/src/lib.rs:484`); per-torrent connections and upload slots via
  `PUT /torrents/{id}/limits` (`lib.rs:612`). I first wrote these were fixed; Neon caught it.
- apitorrent has no PEX switch (only `private` stops it) and no TCP-off switch (falls back
  to TCP after 5 s). Queue default: unlimited. Discovery default: DHT, LSD, UPnP and
  NAT-PMP all on (`crates/apitorrent-types/src/lib.rs:548`).
- apitorrent calls `fdatasync` per file at completion before reporting done
  (`torrent.rs:3500`); others may report done with dirty pages, hence three timestamps.
- API needs a token: bootstrap with `--write-setup-token`, then create a user and token.
- Release build: `--features embedded-ui,first-party-plugins` (`.github/workflows/release.yml:97`).
- No Docker on this machine (`docker: command not found`, 2026-12-07). Installing Docker
  Desktop would leave things behind, so smoke runs happen on the server.
- tmpfs pages are charged to the writing container's memory (`shmem`, included in
  `file`), so memory numbers come from ext4 runs only (Neon).
- Versions (web search 2026-12-07; confirm upstream when pinning): qBittorrent 5.3.1
  (libtorrent 2.1.x default, 1.2 build also ships), Transmission 4.1.x (Debian 4.1.4),
  Deluge 2.2.0, rTorrent 0.16.27, rqbit (uTP via `librqbit-utp`; v2 not found).
- Verify when pinning: libtorrent 2.1's default disk backend (release notes say
  `pread_disk_io`; Neon says mmap still on 64-bit) and what qBittorrent 5.3.1 selects;
  Transmission 4.1 defaults (`cache-size-mb` 4, queue 5) and v2 support; rTorrent uTP/v2;
  Deluge's linked libtorrent; qBittorrent/Deluge upload-slot and queue defaults;
  the build host's cgroup v2 `io`/`memory` delegation; whether `net.core.rmem_max` is per netns.

### Smoke-run findings (the build host, 2026-12-07)

- All images build. P1 link: 947 Mbit/s down, 956 up, RTT 20.07 ms (two calibrations agree).
- The controller on the `--internal` network can't reach registries, so `bench.sh build`
  uses the default bridge; runs stay on the management network.
- Containers inherit image labels: images carry `apitorrent-bench.image=1`, or the
  cleanup removed the controller itself (exit 137).
- `fwd` is an nft keyword (`syntax error ... chain fwd`): chain is `forward_filter`.
- apitorrent writes its setup token before its API listens (ECONNREFUSED): init waits
  for `GET /api/v1/info`.
- qBittorrent 5.3.1: session cookie `QBT_SID_8080` (not `SID`); `torrents/add` answers
  JSON `{"success_count":1,...}`, not `Ok.`.
- apitorrent's recheck never showed as `checking`, even polled every 5 ms on 512 MiB.
  Not the harness: core publishes summaries on a 1 s timer (`REFRESH`,
  `crates/apitorrent-core/src/lib.rs:65`), and a recheck that finishes inside one tick is
  invisible (both observed times, 1.00 s and 1.10 s, sat on the tick). Reproduced outside
  the harness (POST 204, `seeding 1.0` for 12 s); engine and core rechecks of a seeding
  torrent work (new tests, `f98c69c`). Logged in ISSUES.md. qBittorrent also batches
  status on a timer, so rechecks are now timed by the client's CPU (end of its last
  burst, cgroup at 10 ms), with the API-visible time as `coldApiS`/`warmApiS`
  (`17b400e`). Say so in METHODOLOGY.md.
- **Explained (capture, 2026-12-07 9:57 PM PST):** Transmission's ~10 s start is its
  own timing. It connects to the qBittorrent seeder at once and sends its handshake and
  extension handshake (0.5 s apart), then sends nothing for 8.5 s; at +9.5 s it sends
  interested + requests (549 B) and qBittorrent answers with data within 10 ms. So
  Transmission declares interest on a periodic pulse (about 10 s); the transfer then runs
  at link rate. Report it as start-up time (`startS`), separate from throughput; the
  METHODOLOGY says what it is. Downloads *from* a Transmission seeder start ~7 s late,
  likely the same pulse on the unchoke side (not captured).
- **Explained (capture, 2026-12-07 9:30 PM PST):** apitorrent's slow seed cells are an
  apitorrent uTP bug: uploads to libtorrent stall (`ISSUES.md`). The slow leecher was
  qBittorrent, not Transmission (done in ~35 s).
- Anomaly to investigate: Transmission downloading 256 MiB over TCP from qBittorrent on
  P1 takes a steady 15.5–15.8 s. Not a throughput cap: the bt0 curve (smoke,
  2026-12-07 6:57 PM PST) shows no bytes for the first 10.5 s after the add, then the
  whole payload in ~4.6 s (~470 Mbit/s; `ss` showed a 24 MB autotuned receive buffer).
  So something delays Transmission's first connection by ~10 s (announce timing?).
  Downloads *from* a Transmission seeder are also slow (qBittorrent 10–12 s TCP,
  ~20 s uTP; Deluge 7–11 s; apitorrent uTP 16–19 s) on a quiet box: check their curves
  too. Find the cause (Transmission's log at message-level 3, trackerStats); if it's a
  harness artifact, fix it; if it's Transmission's default, report it as start-up
  latency, separate from throughput (wire time already splits these).
- **Solved (2026-12-07 7:33 PM PST capture):** the seed-cell Transmission stall was an
  encryption mismatch the harness made. References ran default encryption (Transmission:
  prefer encrypted) while the client under test had encryption off (refuse encrypted).
  Transmission's uTP SYN was answered, its MSE handshake (random bytes, 193–468 B) drew a
  uTP FIN with libtorrent close reason 13 (`protocol_blocked`), and its retries 30 s
  later got no reply. References now take the cell's encryption setting, so the whole
  swarm shares one policy (METHODOLOGY: say so). Original notes:
- Seed cells (`peers-qbittorrent+transmission`): the Transmission leecher never gets a
  byte, with qBittorrent or apitorrent seeding. It sends uTP SYNs to the seeder, gets
  no reply, never tries TCP, and stops within seconds; the seeder doesn't learn its
  address until its next announce (30 min). The seeder's netns showed 44 UDP
  `RcvbufErrors` while the Chromium build held its cores. Retest on a quiet build host
  before treating it as an interop problem.
- Deluge: Debian's pip put the `--prefix` install under `/opt/client/local` (no
  `/opt/client/bin/deluged`; template waited 120 s for a certificate). Fixed with
  `DEB_PYTHON_INSTALL_LAYOUT=deb_system`; template init and readiness now fail as soon
  as the container exits.
- Transmission 4.1.4 with no default route: `Couldn't obtain source address in any IP
  protocol, no network connections possible`, 0 peers. Client netns now route default
  via the router (which has no way out).
- Debian's opentracker is built with a whitelist: with none, every announce got
  `Requested download is not authorized for use with this tracker` (0 peers in every
  download). Each run mounts a config and whitelist (v1 + truncated v2 hashes). It
  chroots into `tracker.rootdir` before reading the whitelist, so the path is relative
  (an absolute one gives `Can't open accesslist file`). The runner then scrapes until
  the seeders are listed before the measured add.
- Any file in the repo outside `bench/` is in the apitorrent image's build context: the
  driver script lived there once and changed the image ID; `plans/` is now excluded.
- A killed run left root-owned records (chown ran in `finally`); SIGTERM/SIGINT now
  hand results back first.
- S5 add phase, `loaded-1k` (smoke, 2026-12-07 6:59–7:16 PM PST): qBittorrent took
  1000.7 s from add to all seeding, about one torrent per second, though the adds
  themselves took 0.27 s and restart-to-all-ready was 0.52 s. Its effective settings show
  `max_active_checking_torrents 1` (the default; the equalized tier turns queueing off but
  not the checking queue), and libtorrent seems to move its checking queue once per
  second. At 10k that is ~2.8 h per run, over the 1800 s `waitSeeding` timeout, and
  S5-1k alone would cost ~2.2 h per libtorrent client per night. apitorrent: adds took
  37.9 s (~38 ms per add + limits PUT; list latency 1 ms), all seeding at 38.4 s; logged
  in `ISSUES.md`. Stop took 18.3 s for qBittorrent vs 0.79 s for apitorrent. See open
  question 2.
- qBittorrent 5.3.1 (libtorrent 2.1.3, `disk_io_type 0`, `disk_io_read_mode 1`) leaves
  ~1 MB of a 512 MiB payload in its page cache after a recheck, and its second recheck
  reads the whole payload from disk again. The resident check had tainted all three
  attempts; it is the client's design, so residency (`residentPct`) and the warm check's
  disk reads (`warmDiskReadPct`) are now reported instead. METHODOLOGY must say "warm"
  means "second check, immediately after", with residency shown per client.
- Smoke pass 2 (2026-12-07 7:39–8:33 PM PST, after the encryption fix): every client
  completes its download cells; qBittorrent seeds both leechers in ~33 s (tainted:
  a reference thread at 76–77% of a core, all three attempts). apitorrent seeding to the
  same pair still takes 132 s and 262 s: the first leecher is done by ~33 s, then the
  Transmission leecher gets ~2.7 s bursts at ~800 Mbit/s about 60 s apart (about one
  torrent per burst). apitorrent's uTP table is keyed by address and connection id, so
  it isn't a demux collision; to capture. Transmission's own downloads still idle ~10 s
  before the first byte (15.8 s for 256 MiB): not the encryption mismatch. Pass 2 was
  stopped at 8:33 PM when another session's takkel/Emscripten build took every core
  (outside load 50–98%).
- Smoke pass 3 (2026-12-07 10:12 PM–11:15 PM PST, S5 redesign, 72 runs): every cell but
  qBittorrent (libtorrent 1.2) completed (its failure: a template key assumed one adapter
  file per client, fixed in 1848469). Almost every attempt was tainted by 14–60% outside
  load; only apitorrent's loaded-1k and download cells came out clean. The S5 redesign
  works: restart to all seeding with 1,000 torrents, apitorrent 0.31 s, qBittorrent 0.61 s;
  list p50 1.0 ms and 56.7 ms; graceful stop 0.33 s and 18.3 s. qBittorrent's one-off
  template build took 1000 s to all seeding (176 CPU-s); apitorrent's 44.4 s (6.4 CPU-s).
  Seed cell: apitorrent 197–331 s against qBittorrent's 32 s (the uTP stall in
  `ISSUES.md`). uTP download from Transmission: apitorrent 18.8 s, qBittorrent 20.9–23.7 s.
- `residentPct` read 104% for apitorrent: it was the cgroup's page cache (binary and state
  included) over the payload size. Now `fincore` on the payload files (5fd7f1e).
- Smoke 4 (2026-12-07 11:20 PM PST) stopped at once: `fincore` is in Debian's
  `util-linux-extra`, not `util-linux` (`Executable not found in $PATH: "fincore"`); the
  controller image has it now. Stopping the controller left `bench-cut`, `bench-tracker`
  and `bench-router` running; a stopped suite now removes them (65313f5). Smoke 5
  (11:23–11:27 PM PST): qBittorrent (libtorrent 1.2) downloads in 10.4–12.2 s;
  `residentPct` reads 100% for apitorrent and 0% for qBittorrent, as expected.
- The uTP stall was apitorrent refusing selective-ACK masks whose length isn't a multiple
  of 4 bytes (libtorrent sizes them to the packets it holds), which dropped the whole
  packet; fixed on master in 3b6b790 by the fix thread
  (`mcp:503a28b8-b9dd-47a7-a178-2520468c8ca1`). Smoke 6 (2026-12-08 4:47–4:52 AM PST):
  apitorrent's seed cell 32.7–33.2 s in all six attempts (was 197–331 s; qBittorrent 32 s);
  uTP download from Transmission 14.9 s and 18.8 s (the spread is Transmission's start).
- The smoke seed cell (2 leechers) measures the Transmission leecher more than the seeder:
  Transmission downloads at a flat ~430–510 Mbit/s from any seeder here, so after the
  qBittorrent leecher finishes (~15 s) the rest runs at ~430 Mbit/s for every seeder
  (steadyMbit 431 apitorrent, 435 qBittorrent). Its qBittorrent leecher's main thread at
  77–87% of a core taints every attempt. The night S4 cells use 8 leechers (4 + 4), whose
  combined intake is well over the seeder's ~956 Mbit/s link, so there the seeder is the
  limit and each leecher carries an eighth. Check the reference-thread taint rate after
  night 2 (S4 runs that night).
- The apitorrent image's context still took `ISSUES.md` and `CLAUDE.md`, so a notes commit
  rebuilt the image under test and blocked a resume; both are excluded now (ea0af44).
- Seed cell, apitorrent seeding to qBittorrent + Transmission: 203 s. The first leecher
  had all 1 GiB at 21 s; the other got nothing from ~25 s to ~125 s, a short burst, then
  nothing until ~195 s. Same family as the Transmission leecher stall above.
- Night 1 pinning: `docker ps --filter label!=apitorrent-bench` fails ("invalid filter
  'label!'"), so the script pinned only the user slice; the containers were pinned by hand at
  6:02 PM PST, before the first cell (the controller, which carries no label, was caught and
  unpinned at once). The script now skips the controller by name and bench containers by
  inspecting the label; copy it to the build host only between nights (bash reads a running script
  as it goes). Load at the start was 12–33 from other users (their processes aren't pinned).
- Night 1 was mostly disturbed: after 2 h, 15 of 58 attempts clean, 31 flagged "outside load
  on the client's cores" (10–24%) or on the idle SMT siblings, in every 10-minute window.
  Sampled 2026-12-08 8:03 PM PST: a `node server/scripts/precompress.mjs` at 100% on CPU 18
  (an idle sibling) from another thread's `docker build -t sharedcopper:dev`; BuildKit runs
  build steps in `system.slice/system.slice:docker:<id>` cgroups, which no container update
  reaches, and the other user's slice wasn't pinned either. Fix (user-approved): bench
  containers in `apitorrentbench.slice` (`--cgroup-parent`; host path
  `/sys/fs/cgroup/apitorrentbench.slice/docker-<id>.scope`, checked on the build host), and
  pin `system.slice` and `user.slice` per night instead.
- To look at from the aborted night (raw data in the aborted dir): Transmission in the
  ceiling cell (P3, tmpfs) took 76.9 s with steadyMbit 0 while the others took 2.8–6.5 s,
  and `memPeakMiB` is ~4230 for every client in S1 (likely counts the 4 GiB payload's page
  cache, not the client).
- Night 1 restart (2026-12-09 4:00 AM PST, slice pinning): at 8:00 AM PST 146 of 159
  attempts clean, 0 outside-load taints, 0 failures. The slice pinning works. All 13 taints
  are a reference thread at its limit, mostly `S1-ceiling/.../P3/tmpfs/peers-transmission`:
  the Transmission reference seeder's main thread sits at 100–101% of a core, and every
  client there takes ~14.1–16.4 s (Deluge and qBittorrent alike). That cell measures the
  Transmission seeder, not the client, so it can never come out clean (see open question 3).
- Analysis fixes from night 1 (829ad3f): `memPeakMiB` was the cgroup's `memory.peak`, which
  counts the payload's page cache (every client ~4230 MiB on a 4 GiB download); tables now
  show `memAnonPeakMiB`, the peak of the 1 Hz anon samples (a spike shorter than 1 s can be
  missed: say so in the methodology). `steadyMbit` was a median of 100 ms rates and read 0
  for Transmission, which moves data in timed bursts; it is now bytes over time across the
  middle 80% of the transfer.
- Night 1 anomalies to investigate (step 6) before the report says anything about them:
  - Transmission as the downloader holds ~420–530 Mbit/s over TCP in every cell, even the
    unshaped P3 cell (0.02 ms RTT) at ~6% of a core, so it isn't round-trip or CPU bound.
    Our settings turn speed limits, alt-speed and queues off. Find whether it's a
    Transmission pacing default (bandwidth pulse, per-peer read size) or something of ours
    (socket buffers, the router), e.g. by running it against two or four seeders.
  - Transmission over uTP: ~100–109 Mbit/s as the downloader (342–355 s for 4 GiB), and it is
    the default transport in ootb, so its ootb cells take ~345 s.
  - Whenever Transmission is involved (as the client or as the reference seeder), the first
    payload byte comes ~8–15 s after start (`startS`), against ~1–2 s otherwise. Check the
    adapter and announce timing before calling it the client's own behaviour.
  - Every libtorrent-based client and apitorrent download uTP from the qBittorrent
    reference at the same ~435 Mbit/s: likely the reference's uTP sender, so the uTP cells
    rank nothing above that; say so.
  - S1-ceiling against the qBittorrent reference: apitorrent 12.2 Gbit/s goodput, rqbit and
    rTorrent ~5.3 Gbit/s. Check the record (wire bytes, hash verify) before reporting a 2×.
- Night 2 (2026-12-10), our bug: rqbit failed S3 files-1000 on all 3 attempts with
  `FAILED: missing files-1000/d00/f0000.bin` after ~18 s. rqbit uses an explicit
  `output_folder` as-is and adds the torrent-name folder only to its default folder, so the
  files landed one level up. Fixed after night 2 started (the adapter now names
  `<savePath>/<name>` for multi-file torrents); that cell needs a rerun with the fix
  (night 2's controller image predates it). Same night: Transmission's first S9
  burst-100x16m attempt stalled at 82% of one torrent for 254 s; the retry finished in 27 s
  (flagged reference-limited). Watch whether it recurs.
- Night 2 mid-run (noon PST): 154 attempts, 106 ok, 20 reference-limited (all
  `bench-ref0:qbittorrent-nox` above 75%), 28 failed, 0 outside load; 9 cells given up after
  3 failures, which cost r0 ~3.5 h (each seed-cell failure waits 867 s). Round r1 took
  75 min. Given-up cells, to investigate after the night (debug cell on the build host, not
  during a night):
  - apitorrent, S10-hybrid (`single-2g-hybrid` from the qBittorrent 5.3.1 / libtorrent
    2.1.3 reference): `progress 0, peers 0` after 292 s, all 3 attempts; every other
    client finished it in 20–46 s. **apitorrent engine bug, fixed in 22df1cb.** The
    capture showed apitorrent dialing under the v1 hash with its v2 bit set, qBittorrent
    answering under the truncated v2 hash (BEP 52's upgrade) *without* setting the v2 bit
    in its answer, and apitorrent resetting; debug log: `peer closed ...
    reason=peer answered for a different torrent`. The outgoing handshake check now takes
    the upgrade when our v2 bit was set. Rerun with the fix (2026-12-10 5:40 PM PST): 22.6 s.
    The report says apitorrent failed this cell at night 2's commit and why. On master as
    8307793 (pushed 2026-12-10 7:40 PM PST with the user's go-ahead; desktop app not
    rebuilt, per the brief).
  - S4 equalized seed cells with rqbit, rTorrent or Transmission seeding (ext4 and tmpfs):
    `leechers not complete after 867 s (4/8)`; the Transmission leechers sit at
    `progress 0, peers 0` on some torrents. apitorrent, Deluge and qBittorrent seeding pass,
    and all six pass ootb. Debug run with rTorrent seeding (2026-12-10 5:52 PM PST, capture
    in the build host `~/apitorrent-bench-debug/seed-rtorrent-cap/`): each Transmission leecher
    gets the seeder from the tracker (`tracker gave a list of 7 peers`), sends only uTP SYNs
    (12 per leecher, UDP) to it, gets ICMP `udp port 6881 unreachable` for each (rTorrent
    has no uTP), and never dials TCP. The qBittorrent leechers try uTP, then TCP, and
    connect. The seeders that pass dial the leechers over TCP themselves, which hides it.
    Hypothesis: Transmission retries a failed outgoing connection over TCP only on its
    encrypted-handshake fallback path, and our "off" maps to encryption 0 (tolerated), while
    ootb (1, preferred) passes. **Confirmed** 2026-12-10 6:51 PM PST: the same rTorrent cell
    with the Transmission references at encryption 1 passed 6 of 6 rounds at 76.1–76.6 s
    (the build host `~/apitorrent-bench-debug/seed-rtorrent-enc1/`, debug run, unpinned, not for
    the report). The Transmission-seeder failure (it does uTP) isn't explained yet. A
    harness problem (our reference leechers), not the seeder's: no seed numbers for these
    three until fixed. Design: Open question 4.
  - S4 ootb with qBittorrent seeding: `timed out after 60 s waiting for 1 seeder(s) of
    seed-4x256m-00003.bin on the tracker`, every attempt. Likely qBittorrent's default queue
    (3 active uploads), so the 4th torrent never starts: real ootb behaviour, but the cell
    then measures nothing. Decide with Neon how the ootb seed cell handles a default queue.
  - rqbit, S3 files-1000: the adapter bug above (fixed in 4456bb1). Debug run with the fix
    (2026-12-10 7:30 PM PST, unpinned): 18.4–18.9 s, every round ok.
- Night 2, apitorrent S3 files-1000 (passed, but slow): 224 s against 20–54 s for every
  other client, all over uTP (router counters: everyone but rTorrent moved the payload over
  UDP, so transport isn't it). The rate fell steadily from 335 Mbit/s in the first 5 s to
  13 Mbit/s at the end, with ~1,000 files open (`peaks.fds` 1028; qBittorrent 137).
  **apitorrent engine bug, fixed in 0efd252:** each file completion flushed every open file
  of the torrent (`storage.sync()` in `torrent.rs`), on the torrent's task, so the work grew
  with every file finished. Now it flushes only the completed files. Debug run with the fix
  (2026-12-10 7:38 PM PST, unpinned, the build host `~/apitorrent-bench-debug/files-apitorrent-fixed/`):
  26.7–33.4 s, every round ok. Still behind the others' ~20 s: the rate holds 870–990 Mbit/s
  to ~16 s, then falls to ~240 Mbit/s over the last 10 s (fds still peak at 1028). Look at
  the tail (endgame, or the remaining per-file flushes on the torrent's task) in step 6.
  **68ebe2a** moved the per-file flush off the torrent's task (a flusher task sends each
  file's event once it is flushed): 24.9–25.9 s, every round ok (2026-12-10 10:04 PM PST,
  `~/apitorrent-bench-debug/files-apitorrent-flusher2/`). The rate now holds 1,000 Mbit/s
  (the tier's cap) to the last byte at ~19.5 s, but "download complete" comes ~5 s later:
  the finish flush (`storage.sync()`) waits on ~1,000 files flushed one at a time. On the
  bench disk (2026-12-11, 1,000 files of 2 MiB): `sync -f` 1.0 s; one `fdatasync` at a
  time 19.6 s; 4 at once 6.2 s, 16 at once 3.7 s, 64 at once 1.5 s (ext4 commits
  overlapping flushes together). **b5fc3e7** flushes up to 64 files at once in `sync` and
  `sync_files`: 19.85–20.10 s, every round ok, "complete" at the last byte, durable
  19.86–20.12 s (2026-12-11 11:20 AM PST, `~/apitorrent-bench-debug/files-apitorrent-parsync/`).
  rqbit, for comparison: client 18.4 s, durable (after the bench's `sync -f`) 18.5–20.6 s.
- S2 over uTP (night 2): apitorrent and qBittorrent both level off at ~790 Mbit/s (5 s
  buckets) against 1,000 for rqbit and rTorrent over TCP. A 1 MiB advertised window allows
  ~88 Mbit/s at the 95 ms peer and ~150 at 55 ms; the four peers' caps add to ~840.
  **ca85023** raises apitorrent's uTP receive window to 4 MiB (and copies slices instead of
  bytes). Debug run (2026-12-11 11:30 AM PST, unpinned, capture on, the build host
  `~/apitorrent-bench-debug/s2-utp4m/`): apitorrent 43.6–47.7 s (median 43.9; night 2
  52.1), uTP rate now levels off at ~950 Mbit/s, memory 176 MiB (night 2 156), 11.7 CPU
  s/GiB. The qBittorrent control in the same run took 66.3–80.1 s (night 2 53–54 s), so
  debug conditions (unpinned, router capture, Transmission references logging at level 5)
  hurt it; only a pinned night run compares the two. Night 3's reruns include apitorrent's
  S2 cells for that.
- S4 seeding (equalized, ext4) is link-saturated for every client that ran (steady
  992–999 Mbit/s; a tie on speed by the pre-registered rule), so memory is the gap:
  apitorrent 235 MiB anon peak against qBittorrent 32 and Deluge 65. apitorrent runs 89–167
  threads while seeding (qBittorrent 23): each queued read is a `spawn_blocking` job, up to
  4 MiB of reads in flight per peer, so tokio's blocking pool grows a thread per concurrent
  read. Debug runs 2026-12-11 (unpinned, the build host `~/apitorrent-bench-debug/s4-base/` and
  `s4-arena2/`): baseline 232–264 MiB, 76.0–79.1 s; with `MALLOC_ARENA_MAX=2` (a temporary
  adapter edit, put back) 181–201 MiB, 76.1–79.2 s. So ~55 MiB is glibc keeping freed read
  buffers in per-thread arenas; ~185 MiB is still unexplained (149 MiB already 6 s in).
  Next: a bounded disk I/O pool (libtorrent uses 10 `aio_threads`) and a heap profile of
  the first seconds.
  Night 3's rerun slot measures the fix; the report gives night 2's number, the cause and
  the rerun.
- Night 2 reruns, pinned (2026-12-12 evening, ca85023, medians over 5 rounds):
  S10-hybrid apitorrent 20.9 s (night 2: failed every round), beside qBittorrent 19.9,
  rTorrent 20.1, Deluge 23.1 (night 2). S3 apitorrent 20.9 s (19.9–22.9; night 2 224 s),
  beside Deluge 19.9, rTorrent 20.1, qBittorrent 20.2 (night 2) and rqbit 18.4 (rerun;
  night 2 failed). S2 apitorrent 43.9 s in both tiers (night 2 52.1), steady 889 Mbit/s,
  171 MiB, 11.4 CPU s/GiB; the TCP-only clients rqbit 39.6 and rTorrent 40.7 level off at
  ~990 Mbit/s, qBittorrent 53.2 and Deluge 58.2 (night 2, both on the same uTP stack).
  Pinned, the plateau is 889 (950 in the unpinned debug run), so S2 still has a gap to TCP.
  Cross-night comparisons only for apitorrent's own before/after; the report's tables
  need one apitorrent build (Open question 6).
- Adding 1,000 torrents (S5-1k template build, night 3, n = 1): apitorrent 41.3 s of API
  calls with 3.98 CPU s, against 0.37–1.13 s for every other client. The harness makes 2,000
  calls one at a time (each `POST /torrents`, then each `PUT /torrents/{id}/limits`), so
  ~20.6 ms a call, which matches one `fdatasync` on this disk (1,000 serial flushes took
  19.6 s). Likely cause: `crates/apitorrent-core/src/db.rs` opens SQLite with WAL and
  `synchronous=FULL`, so every committed change waits for a flush before the API answers.
  **Confirmed** 2026-12-12 8:00 PM PST (unpinned debug runs, same build but for one line,
  the build host `~/apitorrent-bench-debug/sql-full/` and `sql-normal/`): `FULL` 38.4 s,
  `NORMAL` 1.7 s for the 1,000 adds and their limits. Open question 7.
- S5 idle (night 3): with no torrents apitorrent wakes 57 times a second (qBittorrent 7.7,
  rqbit 5.5, Transmission 30.6, Deluge 16.7), at 0.08% CPU and 5.1 MiB. With 1,000
  torrents: 388 wakeups/s, 0.83% CPU, 105 MiB (Deluge 111, qBittorrent 58, rqbit 54,
  rTorrent 30, Transmission 16.5). API list p50 1.03 ms at 1,000 (the fastest but rqbit's
  0.47). Startup 0.29 s to all ready at 1,000 (fastest).
- S6 recheck of 4 GiB (night 3): apitorrent cold 2.81 s, warm 2.22 s; rTorrent 2.18 / 2.02,
  Transmission 2.35 / 2.04, Deluge 3.18 / 2.86, qBittorrent 3.34 / 1.93. With one core the
  same order (apitorrent 2.76 cold). ~0.6 s behind rTorrent cold; not yet looked at.
- S4 memory, read pool A/B (2026-12-12 10:00–10:35 PM PST, unpinned debug runs, new S4
  design: equalized TCP, 3 × 341 MiB; the build host `~/apitorrent-bench-debug/s4-nopool/` and
  `s4-pool/`): without the pool, anon peak 121–130 MiB, 67–90 MiB at the end, 5.7–5.9 CPU s;
  with 2ee82be, 94–107 MiB, 22–34 MiB at the end, 5.0–5.1 CPU s; time the same (72.5–75.7
  s). The old design's 235 MiB was half uTP. The rest matches the send budget: 24
  connections (3 torrents × 8 peers) × 4 MiB. 69a4649 makes it half a second of the rate,
  256 KiB to 1 MiB (libtorrent: 50%, at most 500 KiB). A/B (2026-12-12 11:00–11:45 PM
  PST, `~/apitorrent-bench-s4budget.sh`, `s4-pool-ootb/`, `s4-budget/`): equalized 40–43
  MiB peak (was 94–107 with the pool alone), 4.8 CPU s, 72.5–73.6 s; ootb (uTP, encryption
  default) 88–96 MiB (was 161–170), 75.5–78.1 s (was 76.6–79.6), ~85 CPU s either way. uTP
  seeding costs ~10.6 CPU s/GiB served, the same as Deluge and qBittorrent on libtorrent
  (10.2–10.5 at night 2), against ~0.6 for TCP. On master: 9fec673 (pool) and bea4935
  (budget), full checks passed on the build host.
- uTP CPU profile (2026-12-12 9:20 PM PST; `sudo -n perf record -F 999` on apitorrentd for
  20 s mid-transfer in round 4 of an unpinned S2 equalized debug cell, ca85023; the build host
  `~/apitorrent-bench-debug/perf-s2/perf-r4.data`, symbols via `--symfs=symfs`): 68% kernel,
  17% apitorrentd, 7.5% libc, 2.4% vdso. In apitorrentd: SHA-1 3.3%, the picker's scan of
  partial pieces (`pick_inner` iterating a `HashMap<u32, Partial>`) 1.8%, uTP
  `poll_transmit` 0.9%, the rest under 0.7% each. So the uTP CPU gap (11.4 CPU s/GiB in S2
  against ~5.5 for TCP downloads) is mostly the kernel handling one datagram per system
  call. Kernel symbols don't resolve without root `perf report` (not asked for). The
  standard fix is batched UDP I/O: `recvmmsg` with UDP GRO on receive, `sendmmsg` with GSO
  on send (what `quinn-udp` does). The first two profiles caught the template start and
  `docker-init`; only `perf-r4.data` is the transfer.
- S7 on the asymmetric P2 link: every client within ~10% of the others over TCP and over
  uTP; apitorrent's TCP CPU (6.3 s/GiB) is among the lowest, its uTP CPU (11.1–11.4) higher
  than qBittorrent's (9.8–10.4) and Transmission's (7.7–8.0).
- Night 4 hung on Deluge at 10k (2026-12-13 4:05–4:39 AM PST). The S5-10k Deluge template
  built fine (adds 14.7 s, all seeding 14.8 s), but in the loaded cell's first attempt
  (r0, warmup) one `core.get_torrents_status` call got no reply for 30 minutes while
  deluged sat at 2% CPU and logged `Warning total alerts queued, 10000, passes 90% of
  queue size.` every ~190 s. Deluge answers that call when libtorrent posts the
  `state_update_alert` it asks for (`torrentmanager.torrents_status_update`), answering
  waiting calls oldest first, one per alert; Deluge sets the alert queue to 10,000, and
  10,000 torrents announcing at once overflow it and drop that alert. Deluge's own UIs
  poll again and get answered; our harness sent one call and had no RPC timeout. Fixed in
  b58edff: the adapter asks again after 5 s and takes the first answer to any of its
  waiting calls (each answer is built when its alert arrives), logging each re-ask, and
  every Deluge RPC call fails after 120 s. Night 4 was stopped by PID (pinning reverted by
  the trap), and the abandoned attempt is recorded as a failed r0 attempt. Say in
  METHODOLOGY.md that the Deluge adapter polls this way, and how often it had to.
  A verify run of b58edff (unpinned, `~/apitorrent-bench-debug/deluge10k/`) passed 8/8 but
  put a 5.3 s sample in the measured list latency in 7 of 8 rounds: once an alert is
  dropped, each alert answers the call before the one that asked, so the first list call
  got the leftover status call's answer. d226b85 takes any waiting call's answer, asks
  again at once when the keys differ (Deluge answers from its 1.5 s cache), and asks again
  after 2 s (the harness's own poll interval at 10k) instead of 5. Verify run
  (`deluge10k-2/`, 2026-12-13 5:17–6:15 AM PST): 8/8 ok, list p50 182–189 ms, max 221–484
  ms; API ready 2.2 s (one 6.0), all seeding 8.2–9.0 s. Status calls go unanswered for
  4–6 s in a row right after start, while libtorrent's alert queue is full, so the all-ready
  time is Deluge's own. Night 4 restarted 2026-12-13 6:18 AM PST (hung log kept as
  `~/apitorrent-bench-night4-hung.log`).
- S4 rerun in the new design (2026-12-13, `2026-12-13-s4`, d226b85, pinned; 5
  measured rounds; median):
  - Equalized (TCP) ext4: apitorrent 72.6 s, 0.62 CPU s/GiB, 40.6 MiB anon peak; Deluge
    73.2 s, 1.53, 52.9 MiB; qBittorrent 74.5 s, 1.42, 21.1 MiB; rTorrent 73.2 s, 0.48,
    4.9 MiB; rqbit 77.5 s, 1.11, 9.2 MiB; Transmission 77.5 s, 1.05, 737 MiB. tmpfs is
    similar.
  - ootb ext4: Deluge 73.6 s, rTorrent 76.1, apitorrent 77.6, qBittorrent 79.1, rqbit
    80.4. CPU: uTP clients 10.2–10.5 s/GiB (apitorrent 10.5), the TCP-only rqbit and
    rTorrent ~1. Memory: apitorrent 92 MiB against Deluge 61 and qBittorrent 21, so
    apitorrent is slower and bigger than Deluge here.
  - Transmission ootb: r0 119 s, r1 150 s (first leecher 99.5 s, steady 659 Mbit/s), then
    three r2 attempts failed about 45 s in with only `The operation timed out.` (a 30 s API
    fetch timeout), and the harness gave up on the cell for the rest of the run. Its
    equalized runs are normal (77–82 s). qBittorrent ootb also had one slow round (r3,
    143 s). 828709f makes API timeouts name the call and node. Debug runs (unpinned,
    2026-12-13 12:33–1:39 PM PST, `~/apitorrent-bench-debug/s4-tr-ootb/` and
    `s4-tr-ootb2/`) failed 6 of 6 the same way: `transmission torrent-get at
    http://10.78.0.10:9091/transmission/rpc: The operation timed out.`, the seeder's own
    RPC. Per-thread CPU every 5 s (`~/apitorrent-bench-trthreads.sh`,
    `s4-tr-threads.txt`): one transmission-daemon thread at 82–100% from the start of the
    transfer to the end, anon memory growing to ~550 MiB; its log (debug level) is silent
    throughout. So seeding at this rate over uTP saturates Transmission's event thread,
    and RPC requests wait behind it. That is Transmission's behavior, not a harness fault,
    but the harness made it fatal, and it also polled seeder, then leechers, in turn, so a
    slow seeder answer delayed noticing the leechers finish (r0 and r1 at 119 and 150 s
    may be inflated). 7e695e4 polls the seeder on its own loop: timeouts are logged and
    counted (`peaks.statusTimeouts`), other errors still fail, one answered call after the
    transfer checks for errors, the call times go in `statusMs`, and the summary shows the
    slowest answer (`seederStatusMaxMs`). Verify run (unpinned, 2:41–3:05 PM PST,
    `s4-ootb-poll/`): 12/12 ok; Transmission 120.2–161.9 s (four rounds at 120–122) with one or two 30 s
    status timeouts per round; apitorrent 75.5–81.6 s, in line with its pinned 77.6, so the
    change doesn't move other clients. The cell reruns in full on 2026-12-14 in its own
    dir, `2026-12-14-s4-transmission-ootb-b`. **Rerun (pinned, 2026-12-14
    1:42–2:02 PM PST): 6 of 6 ok**, 170 s median (165–171), slowest status answer 21.3 s,
    2 status timeouts over the 6 rounds. That cell is the one the report uses.
- **Night 4 (2026-12-14) stuck building apitorrent's 10k loaded template (harness bug,
  fixed in 2773eef).** The adds finished 6:03 AM PST; the API listed all 10,000 torrents
  seeding with progress 1 (checked by signing in as the bench user), but the harness sat
  silent for 35 min with no API traffic (15 s tcpdump on :8742: 0 packets). It was in the
  wait-for-quiet loop before the template's graceful stop: its 120 s cap compared against
  the previous 100 ms sample, so it never tripped, and the loop needed 2 s of 100 ms
  samples all under 0.1 cores. apitorrent seeding 10,000 torrents averages 0.08 cores
  (20 s cgroup sample) in short bursts, so no such run came. On SIGTERM:
  `ENOENT: no such file or directory, open '/sys/fs/cgroup/apitorrentbench.slice/docker-8db8…`
  (the cgroup read in that loop). Now: 2 s windows, break when the window averages ≤ 0.1
  cores, at most 120 s, and log when it gives up. (apitorrent's 0.08 cores idle at 10k is
  for S5's idle numbers to show; the 1k template went quiet fine.)
- **Rebuilds changed the apitorrent image ID with every layer cached (fixed in af27bd4).**
  The restart refused to resume: `apitorrent-bench/apitorrent changed since this suite
  started (sha256:5f1c4df0… -> sha256:69ceb032…)`. 69ceb032's config says created
  2026-12-12 10:14 PM PST, the same build as 2026-12-13's f57d58a7: only the BuildKit
  provenance attestation (it records the build's time) differed, and under Docker's
  containerd image store `{{.Id}}` is the index digest that includes it. This also caused
  2026-12-13's refusal. Images now build with `--provenance=false --sbom=false`; two
  back-to-back `bench.sh build`s on the build host gave identical IDs for all 11 images
  (apitorrent `sha256:d37474a8…`).
- **apitorrent takes 195 s to add 10,000 torrents whose data is in place (night 4,
  2026-12-14); Transmission 6.3, Deluge 15.5, rqbit 22.5.** All of it is in the add calls
  (addApiS 195, 252 CPU-s), about 20 ms per add and growing with the count, against
  1.5–2.5 ms for the others. Cause (read from the code, not yet profiled): each add looks
  for library-reuse sources among existing torrents with the same file length
  (`link_from_library`, `library_sources` in `crates/apitorrent-core/src/lib.rs`) and asks
  each candidate's actor for its have-bitfield, one round trip each. The loaded-10k
  fixture is 10,000 single 64 KiB files, so every torrent is a candidate and the n-th add
  makes n−1 round trips (O(n²) overall). **Fixed in c170adf, on master as c6de9ad** (approved 2026-12-14, "yes,
  go ahead with the add-speed fix"): `library::Prefilter` rules out, from metadata, any
  candidate with the same piece length and alignment where none of the pieces the check
  would read has the new torrent's v1 hash (exact for those: a complete file holds what
  its hashes say); roots, fingerprints, name-only matches and other alignments are kept.
  Test `crates/apitorrent-core/tests/add_many.rs`: the last 200 of 1,000 same-length adds
  took 10–16 s before, and now match 1,000 distinct-length adds (0.24–0.33 s, debug).
  Release, 6,000 paused adds: 150-add batches went from 1.6 s growing to 11.2 s by 1,500
  before, to 0.04–0.3 s over all 6,000 after. **Still O(n), cheaply:** the filter walks
  every torrent's metadata per add, about 200 ns each, cache-bound (perf: 53% of CPU in
  `Prefilter::could_supply` at 6,000), so ~2 ms per add at 10k. Next if it matters: an
  in-memory index of library files by (length, piece length, alignment, sampled hash),
  kept with the torrents map. `next_queue_position` and `sync_file_handling` also scan
  every torrent per add (1–2% each). The bench number comes from the final apitorrent
  rerun (open question 6). The first full suite run with it hit a race in
  `library_folder_files_are_reused_and_never_modified` (reuse is recorded on the 1 s
  refresh, which can come after the torrent shows as seeding; 12 runs alone passed);
  the test now waits for the record (8423ba1, on master as b2139cf).
- **apitorrent idles at 7.5% of a core and 3,829 wakeups/s with 10,000 torrents seeding
  (night 4 S5-10k);** Transmission 0.84% and 61/s, qBittorrent 0.82% and 422/s. Fixed
  2026-12-14 (branch commit below): with the `scale` example at 10,000 seeding torrents
  (`ulimit -n 65536`), 150 s of steady idle now costs **0.95% of a core and 28 context
  switches/s** (before: 2.43 s CPU per 20 s = 12% and ~3,400/s on the same rig). What did
  it: each torrent actor ticks every 30 s when it has nothing to do (or at its next
  announce), on a shared whole-second grid, instead of every second; the core's 1 s
  refresh and the 30 s resume save only touch torrents whose engine stats changed (a
  `watch` receiver per entry) or after a write to the torrent map; the seed-limit pass
  reads just the state and uses an Fx-hashed map (SipHash was 70% of what was left);
  `notice_finished`, the queue pass and the "anything checking?" scans skip work when
  nothing changed. What's left: the 1 s passes over 10k entries (~6 ms/s) and a burst
  when idle ticks line up (up to ~2k switches, 170 ms). Profiling scripts:
  `idle-profile.sh`, `idle-switches.sh` (session scratchpad; perf stat/record via
  `sudo -n perf`). One shutdown of 10k took exactly 30.0 s, the next seven 5.9–8.6 s;
  not reproduced, possibly the port-mapping removal; watch for it in the rerun.
  Branch 66cc0a4; on master as **5689470**, which also rebuilds a summary when its
  seeding time reaches a new minute or the library supplied more of it (master's
  summaries carry both since a9cf171, which this branch lacks). Measured on 5689470:
  1.11% of a core and 16 switches/s over 150 s of steady idle at 10k.
- **With a soft limit of 1,024 open files, complete torrents past ~1,009 show as
  Downloading with no error** (scale example, 10k). Logged in `ISSUES.md` (c850502).
  **Fixed on master in 2275519** (the user, 2026-12-15: "yes"): every torrent kept its
  files open, and the check took the open error for missing data. Files and part stores
  now open through a session-wide LRU pool (`max_open_files` 512, at most a quarter of
  the soft limit); a check fails loudly on errors other than a missing or short file;
  apitorrentd and the desktop app raise the soft limit to the hard one. With
  `ulimit -n 1024` on the build host the scale example's 1,500 and 10,000 torrents all seed
  (10k: all seeding 0.6 s after the adds). Not in tonight's rerun (the clone stays at
  36e080a); merge master into this branch after it.
- **Shutdown and crash safety** (the user, 2026-12-15: "do them all"), on master in
  926822f and 84b6eae: a stop finishes the piece writes under way, saves the blocks of
  started pieces beside the part store (the next start downloads only the rest), and
  flushes, all torrents at once within 20 s, then saves resume state from the final
  pieces; periodic resume saves record only flushed pieces (power cut safe);
  `maxOpenFiles` is a setting (Settings > Files, copy reviewed by Neon). 10k torrents
  shut down in 341 ms (was 476 ms). Also not in tonight's rerun.

## Build host setup (approved by the user 2026-12-07)

Done: steps 1–3 (clone at `~/apitorrent-bench`, bench disk mounted at
`/mnt/apitorrent-bench`, direct I/O). The mount doesn't survive a reboot: the build host rebooted
2026-12-10 ~2:06 AM PST, and before night 2 the image went back on with step 3's `losetup`
and `mount` (now `/dev/loop18`; find it with `losetup -j ~/apitorrent-bench.img`). Step 4 runs as `~/apitorrent-bench-smoke.sh` (outside
the clone, so it isn't in any build context), log `~/apitorrent-bench-smoke.log`. Sync is
a git bundle plus `git pull --ff-only` in the clone.

Read-only check first (2026-12-07): 10.77/16 and 10.78.0/24 unused there (Docker uses
172.17–172.20), 202 GB free on `/`, ~70 GB RAM available, python3 and git present.

1. Here: `git bundle create "$TEMP/apitorrent-bench.bundle" t3/client-benchmarks`, then
   `scp` it to `<build host>:~/apitorrent-bench.bundle` (no push needed).
2. The build host: `git clone -b t3/client-benchmarks ~/apitorrent-bench.bundle ~/apitorrent-bench`,
   `rm ~/apitorrent-bench.bundle`.
3. The build host, bench disk: `fallocate -l 32G ~/apitorrent-bench.img`;
   `mkfs.ext4 -q -m 0 -L apitorrent-bench ~/apitorrent-bench.img`;
   `sudo mkdir /mnt/apitorrent-bench`;
   `dev=$(sudo losetup --find --show --direct-io=on ~/apitorrent-bench.img)` (direct I/O:
   no second page cache under the filesystem); `sudo mount -o noatime "$dev" /mnt/apitorrent-bench`;
   `sudo chown cameron: /mnt/apitorrent-bench`.
4. The build host, in `~/apitorrent-bench`, with `BENCH_DISK=/mnt/apitorrent-bench` and
   `BENCH_RESULTS=~/apitorrent-bench/bench/results/<date>-smoke`:
   `bench/bench.sh build`, `bench/bench.sh fixtures smoke`, `bench/bench.sh run smoke`,
   `bench/bench.sh analyze "$BENCH_RESULTS"`, `bench/bench.sh clean`.
5. Here: copy the results directory back over `scp` and commit it, right after each run.
   (Done 2026-12-20 for every run so far: all 2,228 files match the build host by SHA-256.)
6. Teardown when the whole effort ends (benchmark data only with the user's yes, below): `docker network rm apitorrent-bench-mgmt`; remove
   `apitorrent-bench/*` images and their build cache; `sudo umount /mnt/apitorrent-bench`;
   `sudo losetup -d "$dev"`;
   `sudo rmdir /mnt/apitorrent-bench`; remove `~/apitorrent-bench`, `~/apitorrent-bench-debug`,
   `~/apitorrent-bench-night.sh`, `~/apitorrent-bench-final4.sh`,
   `~/apitorrent-bench-wait-start.sh` and `~/apitorrent-bench-067-s5.sh`. The disk image, the
   captures and the other loose scripts and logs went on 2026-12-31 (Footprint, below).

### Footprint on the build host

The user, 2026-12-20 (relayed by another thread): "don't delete benchmark data, but ask
that thread to keep its footprint small as reasonable". The build host is short of space (38 GB
free of 1.8 TB at 7:10 PM PST, against a 150 GB floor).

- Check `df -h /` before writing anything there, and before starting a run.
- No packet captures by default. When a debug run needs one, keep it short with a small
  snap length, and compress it when the run ends.
- New ad-hoc work goes in `~/ephemeral/apitorrent/<task>/`, which is cleaned after 7 idle
  days: nothing that must be kept goes there.
- Removing captures, results or the disk image needs the user's yes.

**Cleaned up 2026-12-31, 36 GB** (approved by the user that day). Deleted for good: the 31 packet
captures in `~/apitorrent-bench-debug` (the only copies), `~/apitorrent-bench.img`, both git
bundles, the images `step12-574aecdd` and `to-tcp-c9923ade`, and the loose scripts and logs,
except the four scripts in teardown step 6. So:

- The `router.pcap.zst` files and the `~/apitorrent-bench-*.log` files cited in this plan are
  gone. The small records beside the captures and `pcap-originals.sha256` are still there, and
  no published number rests only on a capture.
- The next run first needs a new bench disk (step 3) and its fixtures (step 4). Rerunning the
  other clients then takes almost three extra hours.

**Since 2026-12-31** the clone of 0.6.10, its bench disk (`disk.img`, about 15 GB) and both scripts
(`prep.sh`, `night.sh`) are in `~/ephemeral/apitorrent/bench-0.6.10/`. That folder is cleaned after 7
idle days, and everything in it can be made again.

**Shrunk 2026-12-20 by 42.8 GB** (approved by the user that day; no data lost):

| What | Before | After | How |
| --- | --- | --- | --- |
| 31 captures in `~/apitorrent-bench-debug` | 45.6 GB | 17.4 GB | `zstd -6`; each checked against the original's SHA-256 before the original was removed |
| `~/apitorrent-bench.img` | 32.0 GB | 17.5 GB | `fstrim`; unmounted and detached after, `e2fsck -fn` clean |
| `apitorrent-bench/*` images | about 3.5 GB | same | needed for the next run |
| `~/apitorrent-bench` | 227 MB | same | the clone; its results are committed |

A new image grows as runs write to it, so run `fstrim` before unmounting it after a run.

## Open questions

1. Answered 2026-12-08 (see Decisions: pinning yes, night 1 that evening). Was: Night runs: the yes covered the smoke run; ask before starting the nights. They need
   the build host quiet: during the smoke run (2026-12-07 5:26 PM PST) another session's
   Chromium build (`~/takkel-bench`, `takkel ... daemon serve`) held every core (load 27)
   and tainted every run (outside load ~95% on CPUs 6–9 and 18–21). Check `uptime` and
   pick a window with nothing heavy scheduled.
   Even quiet, runs taint at 10–12% outside load on CPUs 6–9 (smoke 2, 2026-12-07
   7:45 PM PST). A 15 s sample of threads that last ran there: `goal_0` in
   `balls-counter.service` (user@1000) 4.6% of the four cores, a `mux0:rawvideo` thread,
   `stitchd` (a container, ~10% of a core) and the Ghidra containers. All unpinned.
   Recommendation (needs the user's yes, server change): for each night only,
   `sudo systemctl set-property --runtime user-1000.slice AllowedCPUs=0-5,10-17,22-23`
   and `docker update --cpuset-cpus 0-5,10-17,22-23` for each non-bench container;
   revert with `AllowedCPUs=` and `--cpuset-cpus 0-23` right after.
2. Answered 2026-12-08: approved (see Decisions). Was: S5 design after the add-phase finding. Recommendation: build each client's N-torrent
   state once per suite (add, wait until all seeding, graceful stop, keep the state dir
   as a template), then each round restores it and measures restart, latency and idle
   only. Report add-to-seeding once per client as its own single-shot metric, at each
   client's default checking concurrency, named as such. Per-round adds would make S5-1k
   take hours and S5-10k impossible for clients that check one torrent at a time.
   Run this past Neon and the user before the nights.
   Neon agreed (2026-12-07 8:15 PM PST) and added, all checked against the code:
   - Build the N-torrent state once per suite per client; each round restores it.
     Report add-to-seeding at 1k only, as a single-shot template-build metric split into
     `addApiS` (all add calls return) and `addToSeedingS` (all seeding), next to each
     client's default checking policy and CPU-seconds, cross-referenced with S6. Equalizing
     checking concurrency isn't possible across clients (Transmission and rTorrent verify
     one at a time by design). For the 10k template only (unmeasured), speed up checking
     where a client allows it, then put the cell's exact config back before the template's
     graceful stop, and check that the restored state restarts without rechecking.
   - Each round: copy state, place `/data` with mtimes kept, then `sync` and drop caches
     before the start. The restart timer starts at `markReady` (it now includes Docker
     restart and veth setup); the stop timeout goes well past 120 s and graceful stop
     (exit 0, no SIGKILL) is asserted and reported.
   - Adapters: rTorrent's `add` reads the full list after every add (O(N²) at 10k);
     rqbit's `status` makes one HTTP call per torrent per poll (inflates its
     restart-to-ready); apitorrent's add sends a per-torrent limits PUT (time it apart,
     or use a global default if there is one).
   - `loaded()` takes no samples and never taints: add the sampler and taint checks.
3. The unshaped ceiling cell with a Transmission reference seeder is limited by that
   seeder (one thread at 100% of a core), so every client lands at ~14–16 s and every
   attempt is flagged. Recommendation: in the report, show the ceiling only against the
   qBittorrent reference (which isn't at its limit) and list the Transmission-reference
   ceiling cell under "limited by the reference peer", numbers shown but not ranked. No
   rerun needed. Decide with Neon when drafting the reports.
4. Seed cells (S4), from night 2 (Findings): (a) equalized S4 with rqbit, rTorrent or
   Transmission seeding gets no data to the Transmission reference leechers; (b) ootb S4
   with qBittorrent seeding never starts its 4th torrent (likely the default queue).
   Asked Neon 2026-12-10 6:10 PM PST; its quota ran out (resets ~2026-12-12 1:50 PM PST),
   so ask again then. Recommendation to put to it: (a) the hypothesis is confirmed (the
   rTorrent cell passes with Transmission references at encryption 1, Findings); make
   Transmission references in seed cells TCP-only (references are harness;
   every seeder then gets the same reachable pool) and say so in the method; (b) keep
   qBittorrent's default queue in ootb and report the cell as "seeds 3 of the 4 torrents at
   once by default (queueing on); not timed", with the equalized cell as the comparison.
   **Neon's answer (2026-12-12 7:40 PM PST):** (a) agrees on TCP-only Transmission
   references (rejects encryption 1: it contradicts enc-off and brought back libtorrent's
   `protocol_blocked` stalls in smoke; rejects having the seeder dial: a per-client nudge),
   but goes further: make equalized S4 `transport: tcp` and have `refCfg` follow the cell's
   transport, so uTP-capable seeders don't serve half their bytes over uTP (CPU/GiB is the
   metric that matters in a link-saturated cell) while rTorrent and rqbit serve all TCP.
   ootb S4 keeps default transport. (b) rejects "not timed": use 3 torrents in ootb S4 for
   every client (fits qBittorrent's 3 active uploads, Deluge's 5, the rest unlimited) and
   say why in METHODOLOGY.md; rejects raising only qBittorrent's queue. Also: use the same
   3-torrent fixture (3 × 341 MiB ≈ 1 GiB) in equalized S4 so the tiers compare; check
   first that the TCP swarm fixes Transmission and rqbit seeding (the Transmission-seeder
   failure is unexplained); report the first-to-last leecher spread; watch reference taint.
   **Checked** 2026-12-12 8:15–8:25 PM PST (`~/apitorrent-bench-s4tcp.sh`, temporary clone
   edit put back, unpinned, `~/apitorrent-bench-debug/s4-tcp/`): with the cell and its
   references on TCP, rqbit, rTorrent and Transmission seeding each pass 6 of 6 rounds,
   rTorrent 72.6–75.6 s, rqbit 74.0–76.6 s, Transmission 77.1–78.2 s (night 2: every round
   failed). So the Transmission-seeder failure was the same reference-leecher problem.
   Recommendation:
   adopt all of Neon's picks, rerun every client's S4 cells in night 4. Answered
   2026-12-12 ("Yes"): done in c141243; night 4 reruns all S4 cells.
5. Answered 2026-12-12 ("Yes"): `sudo -n perf record` on the build host approved; done
   (Findings, uTP CPU profile).
6. The nights ran different apitorrent builds (the clone's commit per summary: night 1
   7441096, night 2 bffeabd, night 3 ca85023). Recommendation: once the speed fixes settle, rerun every apitorrent
   cell at one commit in its own pinned slot, and the report's tables use that build.
   **Answered 2026-12-14 ("your rec is fine"):** first fix apitorrent's idle cost at 10k
   (7.5% of a core, 3,829 wakeups/s; Findings), then the final apitorrent rerun starting
   4 AM PST the night after that lands. Idle fix landed 2026-12-14 (5689470), so the
   rerun starts 2026-12-15 4:00 AM PST at master 5689470 or later. **Scheduled** on
   the build host 2026-12-14 7:40 PM PST (PID 4111475: `sleep` then
   `~/apitorrent-bench-wait-start.sh`, deadline 10:00 AM PST, wait log
   `~/apitorrent-bench-final-wait.log`, night log `~/apitorrent-bench-final.log`). The bench
   clone is at 45ac810, this branch with origin/master merged in, so the build's source is
   exactly master 5689470 (`git diff origin/master -- crates/*/src web/src Cargo.lock` is
   empty). `~/apitorrent-bench-night.sh` now takes `ONLY=<regex>` for the main suite. Runs
   every apitorrent cell (29: night1 11, night2 9, night3 8, night4 1) into
   `bench/results/2026-12-15-apitorrent-night{1,2,3,4}`, with pinning as before.
7. SQLite durability (Findings, adding 1,000 torrents): `synchronous=FULL` with WAL makes
   each API change wait for a flush (~20 ms here). Recommendation: `synchronous=NORMAL`
   for the core database, SQLite's suggested setting with WAL: the database stays
   consistent after power loss, an app crash loses nothing, and an OS crash or power loss
   can lose only the changes since the last checkpoint. Keep FULL for `auth.db` and the
   plugin store. Answered 2026-12-12 ("Yes"): done, c5a08d8 on this branch, 0bb8e2d on
   master.
8. Answered 2026-12-12 ("Yes"): the S4 memory work comes next. Fixed read pool 2ee82be
   on this branch (not on master until the A/B shows it helps); A/B queued on the build host
   (`~/apitorrent-bench-s4mem.sh`, results `~/apitorrent-bench-debug/s4-nopool/` and
   `s4-pool/`).

9. Answered 2026-12-20 (yes to both, done): compress the captures and `fstrim` the disk
   image on the build host (see Footprint on the build host).
10. Answered 2026-12-23 ("Ok"): published, step 9. Was: publish the reports as written? They compare
    apitorrent with other clients by name.
11. Rerun rqbit's S5 (1,000 and 10,000 torrents) with live status in the timed list call?
    Answered 2026-12-21: yes, with step 8's rerun.

12. Answered 2026-12-21 (yes): step 8b. Was: rerun again on a quiet night, at then-current master (it has b040a32b), with rqbit's S5? Recommendation:
    yes, with the heavy jobs on the build host paused for that night, and the runner changed to wait
    between runs while the host is busy. Needs the user's yes for that night's pinning.

13. Answered 2026-12-22 (yes): step 8c. Was: rerun the other clients' cells whose published rounds were mostly on a busy host (Findings)?
    Recommendation: yes, one more pinned night, for Transmission's S4 with default settings, every
    other client's S5-10k, and qBittorrent (libtorrent 1.2)'s S6. Otherwise apitorrent is measured
    under a stricter rule than they were. Add rqbit's S5-10k with live status (1 of 7 rounds done).

## Where more speed could come from (the user asked, 2026-12-22)

From the code and the 2026-12-22 results. Nothing here is built or measured yet.

- **Plain TCP is close to the limit.** S1 from qBittorrent: 38.3 s, 1.10 s of it start-up; 4 GiB at
  iperf3's 950 Mbit/s takes 36.2 s. With no link limit 4 GiB takes 2.79 s (~12 Gbit/s). So io_uring or
  other faster socket and disk calls wouldn't show on a 1 Gbit/s link.
1. **Choose the transport by measuring.** `Dialer::order` takes uTP first and keeps it. From the
   Transmission seeder that is 98.3 s against 49.4 over TCP. Idea: when uTP is held back by a window
   and not by queuing delay (the link has room), move that peer to TCP. Keeps uTP's yielding when the
   link is full. Risk: peers may refuse a second connection, and a new one must be unchoked again.
2. **Batch UDP.** One `recv_from`, one `Vec`, and one channel send per packet, and one send call per
   packet (`apitorrent-utp/src/socket.rs`). 68% of uTP CPU was in the kernel. `recvmmsg` with GRO,
   `sendmmsg` with GSO. What GRO saves depends on packets arriving back to back.
3. **Don't hold whole pieces.** `on_piece` copies each block into a piece-sized buffer; it is hashed
   and written only when complete. Hash in order as blocks arrive and write them out early. Not for
   files another torrent shares, which must only get verified bytes (docs/architecture.md).
4. **Pace by round trip, not by a 1 s tick.** Request depth starts at 64 blocks (1 MiB) and follows
   `rate_down`, updated once a second: at 100 ms that allows ~84 Mbit/s until the first tick. Grow it
   as blocks arrive. The extra 1.0 s in S3's start-up may be a tick too (not checked).
5. **One timer for idle torrents** and cached list rows, for the wakeups and the 10,000-torrent list.

## Things not to do

- No public swarms, real trackers, or DHT bootstrap nodes.
- No speed claims in launch copy from this thread; no posting results outside the repo.
- Don't say what another client "can't do"; don't pitch apitorrent as a replacement.
- Don't change the build host's CPU governor (shared box); record it instead.
- Don't sync commits that touch anything outside `bench/`, `plans/`, `ISSUES.md` and
  `CLAUDE.md` (crates, web, plugins, docs) to the build host in the middle of a suite: they
  rebuild the apitorrent image and the manifest refuses to resume (by design). Changes to
  those four paths are safe to sync (see `bench/images/apitorrent/Dockerfile.dockerignore`).
- Benchmark only this repo's commits, in our own containers. Never touch
  the seedbox's running apitorrent or the desktop app.
- Don't compare memory from tmpfs runs; don't average across reference seeders.
