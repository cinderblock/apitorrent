# Benchmark methodology

How the benchmarks in [RESULTS.md](RESULTS.md) were set up, measured, and compared. The code, build files, and raw records are all in this directory. [README.md](README.md) explains how to run them.

## In short

- Six clients, each built from its own source on the same base image, ran in containers on one Linux server.
- Each client under test had four CPU cores to itself. The peers it talked to ran on other cores.
- All traffic stayed on a private network with controlled speed, delay, and loss. The torrents, the files, and the tracker were our own.
- CPU, memory, and network use were measured from outside the client, the same way for every client.
- Every test ran once to warm up and then at least five times, in shuffled order. A few one-off measurements are marked as such.
- **apitorrent's author designed and ran the tests, and used them to improve apitorrent.** The other clients are unmodified releases.

## The server

| | |
|---|---|
| CPU | AMD Ryzen 9 7900X3D, 12 cores, 24 threads |
| Memory | 128 GB |
| System | Ubuntu 26.04, Linux 7.0, Docker 29.1.3 |
| Disk | a 32 GiB ext4 image on NVMe, used only by the benchmark |

The kernel had a minor update after the first night: `7.0.0-44` on 2026-12-09, and `7.0.0-48` in every later run.

This CPU has two groups of six cores: one with 96 MiB of L3 cache, and one with 32 MiB and higher clock speeds. The client ran on four cores of the 32 MiB group, and the second hardware thread of each of those cores was left idle. The seeders, the network router, the tracker, and the controller ran on the other group. One-core tests used one of the four.

During the runs, the server's other work was kept off the client's cores (see [Other work on the server](#other-work-on-the-server)). The CPU governor was left at `powersave` with the `balance_performance` preference, the server's normal setting. The CPU still speeds up under load with it.

Before each measured run on disk, files from the last run were deleted and the system's file cache was emptied. The seeders read from memory, so their disk speed never mattered.

## Clients

| Client | Version | BitTorrent library |
|---|---|---|
| apitorrent | 0.6.10, commit `5582d3a5` | its own |
| qBittorrent (`qbittorrent-nox`) | 5.3.1 | libtorrent (rasterbar) 2.1.3 |
| Transmission (`transmission-daemon`) | 4.1.4 | its own |
| Deluge (`deluged`) | 2.2.0 | libtorrent (rasterbar) 2.0.16 |
| rTorrent | 0.16.29 | libtorrent (rakshasa) 0.16.29 |
| rqbit | 9.1.0 | its own |

Some tests also ran qBittorrent on libtorrent 1.2.20, the version often suggested for heavy seeding. That build isn't counted in the summary or in the lists of where other clients did better.

Every client was built as a normal release build, with no tuning for this CPU. Base images, source archives, and system packages are pinned in [`images/versions.json`](images/versions.json). apitorrent ran without plugins.

Some tests are skipped for a client whose tested version doesn't include a feature, calls it experimental, or doesn't offer it through the API we use. That client is then left out of the table:

- rTorrent: uTP and v2-only torrents
- rqbit: uTP, required encryption, v2-only torrents, and recheck
- Transmission: v2-only torrents

## Network

Each client's traffic goes through a router container, which sets the speed, delay, and loss with Linux `netem`. It also enforces "TCP only" and "uTP only", counts every byte, and fails a run that used the wrong protocol.

| Link | Speed | Round trip | Loss | Used in |
|---|---|---|---|---|
| Main | 1,000 Mbit/s | 20 ms | none | most tests |
| Four seeders | 1,000 Mbit/s, each seeder 300 Mbit/s | 15, 30, 60, and 100 ms | none | S2 |
| Lossy | 200 Mbit/s | 40 ms | 0.05% each way | S7 |
| No limit | not limited | under 1 ms | none | one S1 variation |

Before each set of runs, `iperf3` measured what one TCP connection could carry. The main link gave 940 to 950 Mbit/s for downloads and 956 Mbit/s for uploads in the runs used here.

**On the lossy link, one TCP connection only reached 17.5 Mbit/s on one night and 26.6 Mbit/s on the other**, because TCP slows down after each lost packet, and the losses are random. So S7 shows how clients cope with loss, not how they fill a 200 Mbit/s link.

## The peers on the other end

Two clients act as seeders: qBittorrent and Transmission. Using two means that no single client's quirks decide every result.

- **S1 and S7** run every client against both, one at a time. Both results are shown and never averaged.
- **S2, S3, S4, and S9** use an equal mix of the two.
- **S8 and the S1 variations** use only the one that doesn't share a library with the client under test.
- **S10** uses qBittorrent, which supports v2 torrents.

A client may do better or worse with a peer that uses its own library. Those results are marked `‡`. In S1 and S7, they aren't ranked at all, because the client is ranked with the other seeder instead. In the other tests they are.

## Settings

Tests use one of two sets of settings:

- **Default settings:** what the client ships with. We only turned off peer discovery outside the test network, update checks, and rate and seeding limits.
- **Equalized settings:** the same limits for everyone, set high enough not to matter: 1,000 connections (100 per torrent) and 1,000 upload slots (16 per torrent). Queueing and preallocating files are off, and the protocol and encryption are set by the test. Disk caching stays as each client designed it.

The exact settings are in [`src/clients/`](src/clients), one file per client. Every raw record also includes the settings the client reported.

## Tests

| Test | What happens | Settings | Rounds |
|---|---|---|---:|
| S1 | Download 4 GiB from one seeder | default, TCP only, and uTP only | 5 |
| S1 variations | S1 with no link limit, with 512 MiB of memory, or with one core | TCP only; default for 512 MiB | 5 |
| S2 | Download 4 GiB from four seeders at different distances | default and equalized | 5 |
| S3 | Download 2 GiB in 1,000 files from four seeders | equalized | 5 |
| S4 | Seed three 341 MiB torrents to eight peers | default, and TCP only from disk and from RAM | 5 |
| S5 | Restart, list, idle, and stop with 0, 1,000, or 10,000 torrents of 64 KiB | equalized | 7 (idle: 5) |
| S6 | Recheck 4 GiB twice, with four cores and with one | equalized | 7 |
| S7 | Download 512 MiB over the lossy link | TCP only and uTP only | 7 |
| S8 | Download 4 GiB with encryption required, with four cores and with one | TCP only | 5 |
| S9 | Add 100 torrents of 16 MiB at once, from two seeders | equalized | 5 |
| S10 | Download 2 GiB as a v2 torrent and as a hybrid | TCP only | 5 |

Tests marked "TCP only" or "uTP only" use the equalized settings. In the other equalized tests, each client picks the protocol it prefers. Every downloaded file was checked against its SHA-256 hash.

The files hold random-looking data that doesn't compress. All torrents are private, which also turns off peer exchange (PEX).

## What we measure

- **Time:** from adding the torrent until the client reports it complete, checked every 250 ms. In S4, from adding the torrents to the eight peers until the last one has them all, checked every 500 ms.
- **Start-up:** the part of that time before 1% of the data has arrived.
- **CPU:** seconds of CPU time per GiB transferred, total seconds for rechecking and adding, or percent of one core when idle.
- **Memory:** the highest of one reading per second, so shorter spikes can be missed. It counts only the program's own memory (`anon` in Linux's accounting), not files that the system caches or maps. Clients that leave caching to the system therefore show lower numbers. libtorrent 1.2 keeps its own cache, which is why that build shows about 3 GiB in S1.
- **Recheck time:** from the client's CPU activity, sampled every 10 ms, because some clients report progress only every second or so.
- **Restart (S5):** from starting the client until it reports every torrent as seeding.
- **List time (S5):** the median of 50 requests for the full list. Each client's own API returns different fields, from 2.1 MB for Transmission to 15.1 MB for qBittorrent with 10,000 torrents. Our first request to rqbit didn't ask for live status, which the others include, so rqbit had less work to do. We repeated its tests with live status on 2026-12-22 and 2026-12-23, and the tables use those runs.
- **Wakeups (S5):** how often the client's threads were scheduled per second, over 180 s, or over 310 s with 10,000 torrents.

The tables leave out memory for runs that keep files in RAM. The raw records have the readings.

## Comparing results

The tables show the median, with the middle half of the rounds (the interquartile range) in parentheses. Five to seven rounds are too few for meaningful confidence intervals, so we don't give any.

### The tie rule

Two results are a tie when any of these is true:

1. Their medians are within 5% of each other.
2. Their middle halves overlap.
3. Both transfers reached at least 95% of the speed `iperf3` measured on that link.

This rule was written before the runs. One detail was settled after the first runs, when we wrote the code for the report: when two clients ran on different nights, we use the faster of the two `iperf3` speeds. With the runs used now, that decides one result, described below.

**The third condition works badly in S7.** It was meant for links that both clients fill. On the lossy link, `iperf3` itself is slowed by loss, and it varied: 17.5 Mbit/s on the other clients' night, and 26.6 Mbit/s on apitorrent's. Over uTP, every client ran at 22 to 26 Mbit/s. Against the slower speed, the condition would make them all tie. Against the faster one, which the rule uses, it decides nothing.

That matters for one result, and it favors apitorrent: over uTP with qBittorrent seeding, apitorrent counts as ahead of Transmission (174 s against 184 s). With the slower `iperf3` speed they would tie. They also tied with apitorrent's run on 2026-12-29 (version 0.6.5), when `iperf3` measured 20.9 Mbit/s. We didn't change the rule after seeing that.

### Results we don't rank

- **`†`:** in at least one round, a thread in one of the peers used more than 75% of a core. The transfer time may then show the peer's speed, so it isn't ranked. CPU and memory still are.
- **`‡` in S1 and S7:** the client and the seeder share a library. Nothing in that row is ranked.
- **Times in S9:** some runs take a minute or more longer, seemingly at random, so the times aren't ranked for any client. CPU and memory still are. Until 2026-12-29 the `†` rule alone kept these times out of the summary. apitorrent's newest runs have no `†`, so we now leave them out by name. Counting them would have favored apitorrent.

A round is run again, up to three attempts in all, if it fails, if a peer is that busy, or if other work uses more than 10% of the client's cores. We use the last clean attempt. If there is none, we use the last one that finished, and mark it.

### Other work on the server

The server does other work too. In every published run, systemd's `AllowedCPUs` kept that work off the client's cores, and no published result was marked because of it. But it still shares the memory, the disk, and part of the cache.

- **The runs on 2026-12-22, 2026-12-23, and 2027-01-01** followed a stricter rule. They are all of apitorrent's results and nine of the other clients': S5 with 10,000 torrents for all five, rqbit's S5 with no torrents and with 1,000, Transmission's S4 with default settings, and S6 with four cores for qBittorrent on libtorrent 1.2. Each run waited until everything else on the server used at most three cores, and was repeated if that averaged more than four while we timed it. In apitorrent's run, on 2027-01-01, other work on the server averaged more than one core in 31 of the 163 rounds we kept, and never more than 3.6. All 31 ran before 3:00 AM PST (11:00 UTC), and none of them had 10,000 torrents.
- **The earlier runs**, which are the other 125 results for the other clients, had no such rule. In 34 of them, at least one round started with a load average above 8, on a server with 24 threads. The highest was 61. That includes 13 of 16 results in S7 and 7 of 15 in S4. In none of them did more than half the rounds start that way.

**The stricter check had gaps.** It didn't cover idle measurements on 2026-12-22, or the time a client takes to stop on 2026-12-22 and 2026-12-23. We know of two rounds that this affected, both of other clients. We found them after the runs and didn't repeat them. We kept both, because we didn't want to pick rounds by hand:

- In one of rqbit's five idle rounds with no torrents, other work used about 10 cores. It was still busy during that round's stop, which took 43 s, against 0.3 s or less in the others. rqbit and apitorrent tie on stop time with or without that round.
- In one of qBittorrent's seven rounds with 10,000 torrents, other work used about 8 cores during the stop. That stop took 297 s, against 180 to 181 s in the others. The median is 181 s with or without it.

In S5, the torrents are added once, before the measured rounds. Adding 10,000 to qBittorrent takes almost three hours, so we did that on the afternoon of 2026-12-22, while the server was busy. Its times and CPU for adding them may be a little high.

The repeated tests are those in which more than half the rounds had started on a busy server, the rest of S5 with 10,000 torrents, and rqbit's S5. Transmission's S4 with default settings changed the most: from 170 s to 121 s. The load may have changed some of the 34 results above too. Where it did, it most likely made the other clients look slower or use more CPU.

## Changes made along the way

**To the tests.** These differ from the original design:

- S4 changed from four torrents to three, because qBittorrent uploads only three at a time by default. All S4 tests were then run again.
- S4 with equalized settings uses TCP only.
- S8 uses a 4 GiB file instead of 2 GiB, so it can be compared with S1.
- The links have no random variation in delay, because `netem` reorders packets when it adds any.
- Memory is the program's own memory instead of the system's total, which includes cached files.
- Adding torrents (S5) is measured once per client, because it can take hours.

**To the benchmark's own code.** These bugs affected results, and we ran the affected tests again:

- rqbit's S3 runs failed because we gave it the wrong output folder.
- rTorrent's S5 runs with no torrents failed because we misread its empty reply.
- Transmission's S4 runs with default settings failed when it took longer than 30 s to answer a status request. Slow answers are now counted instead.
- Deluge's status request sometimes gets no answer with 10,000 torrents. We now ask again after 2 s, as Deluge's own interface does.
- The first attempt at night 1 was stopped because other work was using the client's cores. That work is now kept off them.

**To apitorrent.** Problems found by the early runs were fixed, and all its tests were run again on one build. We did that six times: on 2026-12-15; on 2026-12-16, after fixing how slowly it opened connections in S9; on 2026-12-21, after changes to its memory use; on 2026-12-22, because the server had been too busy the day before; on 2026-12-29, on version 0.6.5, after work on its memory use and on how much CPU its downloads use; and on 2027-01-01, on version 0.6.10. Between the last two, after work on restarts and idle CPU, we also ran S5 alone on version 0.6.7. The report uses only the run on 2027-01-01. Since 2026-12-29, apitorrent's runs have used images of the seeders and the tools that were built again from the same pinned versions. Results from earlier builds are kept in [`results/`](results) but not used in the tables.

## Limits

- **One server.** Other CPUs, disks, and kernels may give different results.
- **Small, steady swarms.** One to eight peers, fixed links, and no peers coming and going. Public swarms are different.
- **Different nights.** The other clients ran from 2026-12-09 to 2026-12-14, and apitorrent on 2027-01-01. Nine of the other clients' results are from repeats on 2026-12-22 and 2026-12-23. Within a test, most of the other clients ran on the same night.
- **Two kinds of seeders.** When a seeder is the slower side, the result says more about it than about the client.
- **Not everything is explained.** RESULTS.md says so where we saw something we didn't look into.

## Check or dispute a result

[README.md](README.md#running) has the steps to run everything yourself. To rebuild the tables in RESULTS.md from the raw records, run `bun src/cli.ts report` in this directory.

If a setting, build option, or measurement looks unfair to a client, please [open an issue](https://github.com/cinderblock/apitorrent/issues).
