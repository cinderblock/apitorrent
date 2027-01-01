# Benchmark results

apitorrent, qBittorrent, Transmission, Deluge, rTorrent, and rqbit, measured on one Linux server over a private network. **apitorrent's author ran these benchmarks.** [METHODOLOGY.md](METHODOLOGY.md) explains how they work, and every raw record is in [`results/`](results).

apitorrent's results are mixed:

- **Speed:** it is at or near the front in most transfer tests, often level with other clients. rqbit and rTorrent are faster with four seeders, and both are much faster when Transmission seeds and every client uses its default settings. qBittorrent is slightly faster there too. With 1,000 files, rqbit and Deluge are faster.
- **Many torrents:** with 10,000 torrents it restarts fastest, and with 1,000 it ties with Transmission for fastest. rqbit stops fastest with both. apitorrent lists them fastest, though [each client's list holds different data](#s5-many-torrents-restart-and-idle). Transmission adds 10,000 torrents in half the time.
- **CPU:** it uses the least in most download tests; Transmission uses less in two of them. For seeding, rTorrent uses less over TCP, and rTorrent and rqbit use far less with default settings. When idle with no torrents, rTorrent and rqbit use less than apitorrent. With 1,000 idle torrents, only Transmission does. With 10,000, Transmission, qBittorrent, and Deluge do.
- **Memory:** it uses more than qBittorrent, Transmission, rTorrent, and rqbit in most tests. With no torrents it uses 9.4 MiB, more than every client but Deluge. With 10,000 it uses 283 MiB: less than qBittorrent, Deluge, and rqbit, about the same as rTorrent (282 MiB), and more than Transmission (135 MiB).

## Read this first

**apitorrent was tuned with these benchmarks, and the other clients were not.** Early runs exposed problems in apitorrent that were then fixed: its uTP receive window, how it flushes files, how fast it opens connections, how long it takes to add many torrents, its memory use, what it costs when idle, and how much CPU its downloads use. All its tests were then rerun on version 0.6.10, overnight into 2027-01-01, and all its results here come from that run. The other clients are unmodified releases, measured from 2026-12-09 to 2026-12-14, with some tests repeated on 2026-12-22 and 2026-12-23. That gives apitorrent an advantage.

**The server was busier for some of the other clients' runs.** Other work was kept off the cores under test, but it still shares memory, cache, and disk. We repeated the tests that were affected most, and all those with 10,000 torrents, on a quiet server. In 34 of the other clients' 125 remaining earlier results, at least one round started with a load average above 8, on a server with 24 threads. That includes most of S7. apitorrent's final runs all waited until other work had quieted down, so this may favor apitorrent too. The server wasn't always quiet for apitorrent either: in three of its 29 results, one round started with a load average above 8. [METHODOLOGY.md](METHODOLOGY.md#other-work-on-the-server) has the details.

**Most download tests use a single seeder, which is a worst case for Transmission.** It limits how much it takes from each peer: about 524 Mbit/s over TCP, and about 105 Mbit/s over uTP with a 20 ms round trip. Real swarms usually have more peers, so its times in those tests say little about everyday use. [S1](#s1-one-seeder-one-4-gib-file) has the details.

**How to read the tables**

- Each value is the median of 5 rounds, with the middle half of the rounds in parentheses. S6, S7, and the restart, list, and stop times in S5 have 7. Lower is better, except for the share of files left in the page cache (S6), which isn't ranked.
- `†`: a peer on the other end was close to its own limit in at least one round, so the time may show that peer's speed. The time isn't ranked, but CPU and memory are.
- `‡`: the client uses the same BitTorrent library as a peer on the other end. In S1 and S7, these rows aren't ranked at all, because the client is ranked with the other seeder instead.
- `~`: the rounds varied a lot (the middle half spans more than 10% of the median).
- **Memory** leaves out files the system caches or maps into memory.
- **Wakeups** are how many times per second the client's threads are scheduled while idle.
- **Equalized settings** give every client the same high limits, so that no limit decides the result. [METHODOLOGY.md](METHODOLOGY.md#settings) lists them.
- **qBittorrent (libtorrent 1.2)** is an extra build, not counted in the summary or in the lists below it. It keeps its own disk cache, so its memory is much higher.

## Summary

How often apitorrent did better / tied / did worse against each client. Two results tie when they are within 5%, when their middle halves overlap, or when both fill the link. Several tests measure similar things, so this isn't a score.

<!-- generated:tally -->

| Against | Speed and response | CPU and wakeups | Memory |
|---|---:|---:|---:|
| qBittorrent | 14 / 11 / 1 | 16 / 3 / 3 | 4 / 0 / 12 |
| Transmission | 24 / 3 / 3 | 18 / 2 / 6 | 2 / 0 / 17 |
| Deluge | 17 / 8 / 1 | 20 / 0 / 2 | 10 / 1 / 5 |
| rTorrent | 14 / 12 / 5 | 18 / 1 / 8 | 0 / 1 / 19 |
| rqbit | 13 / 4 / 8 | 20 / 0 / 3 | 2 / 0 / 16 |

<!-- /generated -->

## Where other clients did better

Every ranked measurement in which at least one client did better than apitorrent, best first.

### Speed and response

<!-- generated:behind-speed -->

| Test | Measure | apitorrent | Did better |
|---|---|---:|---|
| Default settings, Transmission seeding | download time (s) | 102 | rTorrent 50.1, rqbit 58.8, qBittorrent 97.1 |
| Four seeders, default settings | download time (s) | 44.1 | rqbit 39.3, rTorrent 41.1 |
| Four seeders, equalized settings | download time (s) | 44.1 | rqbit 39.6, rTorrent 40.7 |
| 1,000 files | download time (s) | 21.1 | rqbit 18.4, Deluge 19.9 |
| No torrents | restart (s) | 0.20 | rTorrent 0.064, Transmission 0.068, rqbit 0.083 |
| No torrents | list torrents (ms) | 0.072 | rqbit 0.040 |
| 1,000 torrents | stop (s) | 0.31 | rqbit 0.23 |
| 10,000 torrents | stop (s) | 0.93 | rqbit 0.46 |
| Recheck, four cores | first check (s) | 2.72 | Transmission 2.35 |
| Recheck, one core | first check (s) | 2.71 | rTorrent 2.18, Transmission 2.38 |

<!-- /generated -->

### CPU and wakeups

<!-- generated:behind-cpu -->

| Test | Measure | apitorrent | Did better |
|---|---|---:|---|
| Unshaped link, files in RAM, qBittorrent seeding | CPU (s/GiB) | 1.34 | Transmission 1.20 |
| Seeding, default settings | CPU (s/GiB) | 8.21 | rTorrent 0.93, rqbit 1.12 |
| Seeding over TCP, from disk | CPU (s/GiB) | 0.61 | rTorrent 0.48 |
| Seeding over TCP, from RAM | CPU (s/GiB) | 0.56 | rTorrent 0.50 |
| No torrents | idle CPU (% of a core) | 0.024 | rTorrent 0.009, rqbit 0.010 |
| No torrents | idle wakeups (/s) | 10.0 | rTorrent 2.38, rqbit 5.61, qBittorrent 7.71 |
| 1,000 torrents | idle CPU (% of a core) | 0.23 | Transmission 0.13 |
| 1,000 torrents | idle wakeups (/s) | 67.6 | rTorrent 17.8, Transmission 32.1 |
| 10,000 torrents | idle CPU (% of a core) | 1.70 | Transmission 0.62, qBittorrent 0.76, Deluge 1.19 |
| 10,000 torrents | idle wakeups (/s) | 377 | Transmission 58.7, rTorrent 146, Deluge 348 |
| Recheck, one core | CPU, first check (s) | 2.11 | qBittorrent 1.92, rTorrent 1.98 |
| Lossy link, uTP, qBittorrent seeding | CPU (s/GiB) | 8.36 | Transmission 7.65 |

<!-- /generated -->

### Memory

<!-- generated:behind-memory -->

| Test | Measure | apitorrent | Did better |
|---|---|---:|---|
| Default settings, qBittorrent seeding | peak memory (MiB) | 36.1 | rTorrent 3.52, rqbit 4.50, Transmission 10.3 |
| Default settings, Transmission seeding | peak memory (MiB) | 35.3 | rTorrent 3.47, rqbit 4.49, qBittorrent 11.1 |
| TCP only, qBittorrent seeding | peak memory (MiB) | 32.6 | rTorrent 3.52, rqbit 4.49, Transmission 10.5 |
| TCP only, Transmission seeding | peak memory (MiB) | 32.6 | rTorrent 3.47, rqbit 4.66, qBittorrent 16.4 |
| uTP only, qBittorrent seeding | peak memory (MiB) | 38.0 | Transmission 10.3 |
| uTP only, Transmission seeding | peak memory (MiB) | 35.6 | qBittorrent 11.9 |
| Default settings, 512 MiB memory limit, qBittorrent seeding | peak memory (MiB) | 135 | rTorrent 3.46, rqbit 4.63, Transmission 10.3 |
| TCP only, one core, qBittorrent seeding | peak memory (MiB) | 27.3 | rTorrent 3.52, rqbit 4.63, Transmission 10.6 |
| Four seeders, default settings | peak memory (MiB) | 52.4 | rTorrent 4.47, rqbit 5.40, Transmission 10.2, qBittorrent 20.8, Deluge 42.5 |
| Four seeders, equalized settings | peak memory (MiB) | 49.4 | rTorrent 4.39, rqbit 5.28, Transmission 10.3, qBittorrent 20.9, Deluge 42.2 |
| 1,000 files | peak memory (MiB) | 39.7 | rqbit 5.99, rTorrent 6.12, Transmission 9.47, qBittorrent 17.1 |
| Seeding, default settings | peak memory (MiB) | 97.9 | rTorrent 5.12, rqbit 8.91, qBittorrent 21.1, Deluge 60.7 |
| Seeding over TCP, from disk | peak memory (MiB) | 58.4 | rTorrent 4.89, rqbit 9.23, qBittorrent 21.1, Deluge 52.9 |
| No torrents | idle memory (MiB) | 9.40 | rTorrent 2.40, Transmission 2.71, rqbit 2.86, qBittorrent 8.23 |
| 1,000 torrents | idle memory (MiB) | 46.0 | Transmission 16.5, rTorrent 30.0 |
| 10,000 torrents | idle memory (MiB) | 283 | Transmission 135 |
| Lossy link, TCP, qBittorrent seeding | peak memory (MiB) | 24.1 | rTorrent 3.09, rqbit 4.18, Transmission 8.46 |
| Lossy link, TCP, Transmission seeding | peak memory (MiB) | 23.9 | rTorrent 3.11, rqbit 4.28, qBittorrent 10.8 |
| Lossy link, uTP, qBittorrent seeding | peak memory (MiB) | 26.0 | Transmission 8.21 |
| Lossy link, uTP, Transmission seeding | peak memory (MiB) | 24.8 | qBittorrent 9.79 |
| Encryption required, qBittorrent seeding | peak memory (MiB) | 32.7 | rTorrent 3.54, Transmission 10.5 |
| Encryption required, one core, qBittorrent seeding | peak memory (MiB) | 27.1 | rTorrent 3.52, Transmission 10.5 |
| 100 torrents at once | peak memory (MiB) | 94.6 | rTorrent 13.1, Transmission 20.9, rqbit 32.1, qBittorrent 45.8, Deluge 66.8 |
| Hybrid torrent | peak memory (MiB) | 26.6 | rTorrent 3.58, rqbit 4.52, Transmission 9.92 |

<!-- /generated -->

## Results by test

### S1: one seeder, one 4 GiB file

The link is 1 Gbit/s with a 20 ms round trip. Every client downloads once from qBittorrent and once from Transmission.

With only one seeder, each client's limits per peer decide much of the result:

- **Transmission over TCP** keeps at most 2,000 requests open per peer and refills them twice a second, which works out to 524 Mbit/s.
- **uTP** is limited by the receive window: how much data can be on its way at once. With a 20 ms round trip, Transmission's 256 KiB window allows about 105 Mbit/s and libtorrent's 1 MiB window (qBittorrent and Deluge) about 419 Mbit/s. apitorrent's was raised to 4 MiB because of this test.

When Transmission is on either end, the transfer takes 8 to 15 s to start. As a downloader, it waits for a periodic timer of about 10 s before asking for data. When it seeds, the delay looks similar, but we didn't confirm the cause.

apitorrent prefers uTP by default. From the Transmission seeder that costs it a lot: 102 s with default settings, against 47.4 s over TCP. qBittorrent and Deluge also used uTP and took 97.1 and 99.6 s. rTorrent and rqbit used TCP and finished in 50.1 and 58.8 s. They are not tested over uTP.

<!-- generated:s1 -->

**Default settings, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 38.4 (37.4–38.4) | 1.20 (1.20–1.20) | 4.22 (4.14–4.26) | 36.1 (32.8–38.0) ~ |
| qBittorrent ‡ | 86.6 (85.6–86.8) | 1.90 (1.90–1.90) | 8.10 (8.08–8.12) | 11.7 (11.4–12.0) |
| Transmission | 345 (345–345) | 14.4 (14.4–14.4) | 8.16 (8.13–8.16) | 10.3 (10.3–10.3) |
| Deluge ‡ | 86.3 (86.3–86.5) | 1.20 (1.11–1.21) | 11.5 (11.5–11.7) | 39.2 (38.6–39.6) |
| rTorrent | 41.4 (40.9–41.6) | 1.50 (1.31–1.60) ~ | 5.22 (5.21–5.27) | 3.52 (3.52–3.52) |
| rqbit | 49.3 (49.3–49.3) | 0.70 (0.70–0.71) | 6.45 (6.42–6.46) | 4.50 (4.48–4.65) |

**Default settings, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 102 (102–103) | 12.5 (12.5–12.5) | 4.62 (4.57–4.64) | 35.3 (34.4–37.4) |
| qBittorrent | 97.1 (96.1–97.1) | 11.3 (11.2–11.3) | 8.07 (8.06–8.15) | 11.1 (11.1–11.2) |
| Transmission ‡ | 355 (354–355) | 15.3 (15.3–15.3) | 8.24 (8.24–8.26) | 10.3 (10.3–10.3) |
| Deluge | 99.6 (99.3–100) | 11.0 (11.0–11.1) | 11.1 (11.0–11.2) | 39.7 (38.8–39.7) |
| rTorrent | 50.1 (48.2–51.4) | 8.61 (8.52–8.62) | 5.01 (5.01–5.03) | 3.47 (3.46–3.47) |
| rqbit | 58.8 (58.8–58.8) | 8.51 (8.51–8.51) | 6.55 (6.53–6.56) | 4.49 (4.49–4.52) |

**TCP only, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 38.4 (38.4–38.6) | 1.10 (1.10–1.10) | 1.50 (1.50–1.54) | 32.6 (31.3–32.9) |
| qBittorrent ‡ | 39.0 (39.0–43.2) ~ | 1.50 (1.50–1.51) | 5.37 (5.35–5.38) | 15.9 (15.4–16.8) |
| Transmission | 81.4 (81.2–81.9) | 12.1 (12.0–12.1) | 5.44 (5.43–5.46) | 10.5 (10.5–10.5) |
| Deluge ‡ | 40.9 (40.7–40.9) | 4.42 (4.42–4.42) | 9.06 (9.05–9.08) | 41.7 (41.7–41.7) |
| rTorrent | 41.6 (41.1–42.1) | 1.70 (1.50–1.80) ~ | 5.22 (5.21–5.26) | 3.52 (3.52–3.52) |
| rqbit | 49.3 (49.3–49.3) | 0.70 (0.70–0.80) ~ | 6.44 (6.44–6.47) | 4.49 (4.49–4.64) |
| qBittorrent (libtorrent 1.2) ‡ | 38.5 (38.2–39.0) | 1.50 (1.41–1.50) | 6.73 (6.73–6.76) | 3,229 (3,229–3,230) |

**TCP only, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 47.4 (47.4–48.4) | 9.51 (9.42–9.51) | 1.51 (1.50–1.52) | 32.6 (31.0–32.7) |
| qBittorrent | 46.5 (46.2–46.5) | 8.41 (8.41–8.42) | 5.31 (5.30–5.41) | 16.4 (15.7–16.7) |
| Transmission ‡ | 82.7 (82.4–82.7) | 12.1 (12.1–12.1) | 5.33 (5.27–5.38) | 10.6 (10.5–11.9) ~ |
| Deluge | 46.7 (45.5–46.7) | 8.22 (8.21–8.22) | 8.95 (8.81–8.96) | 41.7 (41.7–41.7) |
| rTorrent | 51.1 (48.4–52.4) | 8.51 (8.51–8.52) | 5.08 (5.04–5.11) | 3.47 (3.46–3.48) |
| rqbit | 58.8 (58.8–58.8) | 8.51 (8.51–8.51) | 6.50 (6.48–6.51) | 4.66 (4.50–4.66) |
| qBittorrent (libtorrent 1.2) | 49.0 (47.5–50.3) | 9.31 (9.21–9.41) | 6.92 (6.71–6.94) | 3,216 (3,215–3,216) |

**uTP only, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 46.6 (38.4–47.4) ~ | 1.20 (1.20–2.20) ~ | 2.70 (2.66–2.71) | 38.0 (33.8–40.8) ~ |
| qBittorrent ‡ | 86.6 (85.6–88.1) | 1.91 (1.91–1.91) | 8.10 (8.09–8.10) | 11.9 (11.2–11.9) |
| Transmission | 342 (341–342) | 14.4 (14.4–14.4) | 6.80 (6.77–6.81) | 10.3 (10.3–10.3) |
| Deluge ‡ | 86.3 (84.5–86.3) | 1.21 (1.21–1.21) | 11.4 (11.3–11.4) | 39.7 (39.0–39.7) |

**uTP only, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 102 (102–102) | 12.5 (12.3–12.5) | 3.12 (3.03–3.14) | 35.6 (32.2–36.8) ~ |
| qBittorrent | 97.6 (97.4–98.9) | 11.2 (11.2–11.2) | 8.09 (8.08–8.13) | 11.9 (11.4–12.0) |
| Transmission ‡ | 343 (343–343) | 15.0 (15.0–15.1) | 6.90 (6.89–6.93) | 10.3 (10.3–10.3) |
| Deluge | 97.9 (97.6–99.4) | 11.0 (11.0–11.1) | 11.2 (11.1–11.2) | 39.0 (38.9–39.6) |

<!-- /generated -->

### S1 variations: no link limit, little memory, one core

The same download with the link limit removed and files in RAM, with the whole container limited to 512 MiB of memory, and with a single CPU core. Each client downloads only from the seeder that doesn't share its library, so compare times only within a table.

With no link limit, apitorrent finished in 2.79 s, against about 6.5 s for rTorrent and rqbit. The Transmission seeder was at its own limit for qBittorrent and Deluge, so their times show the seeder's speed. With 512 MiB, no client ran out of memory. apitorrent's memory peaked at 34 and 41 MiB in two rounds, and at 135 to 140 MiB in the other three. In an earlier run, on version 0.6.5, only one of five rounds went that high, to 134 MiB. We haven't investigated why.

<!-- generated:s1-limits -->

**Unshaped link, files in RAM, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) |
|---|---:|---:|---:|
| apitorrent | 2.79 (2.79–2.79) | 0.20 (0.20–0.20) | 1.34 (1.34–1.35) |
| Transmission | 76.9 (76.9–76.9) | 11.7 (11.7–11.8) | 1.20 (1.19–1.20) |
| rTorrent | 6.54 (6.51–6.67) | 0.60 (0.50–1.00) ~ | 1.87 (1.86–1.87) |
| rqbit | 6.52 (6.51–6.52) | 0.20 (0.10–0.20) ~ | 1.97 (1.96–1.99) |

**Unshaped link, files in RAM, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) |
|---|---:|---:|---:|
| qBittorrent † | 14.9 (14.6–14.9) | 9.31 (9.31–9.31) | 1.36 (1.34–1.37) |
| Deluge † | 14.6 (14.6–14.9) | 9.21 (9.21–9.21) | 2.09 (2.06–2.13) |

**Default settings, 512 MiB memory limit, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 38.4 (37.4–38.4) | 1.20 (1.20–1.20) | 4.17 (4.17–4.21) | 135 (41.2–138) ~ |
| Transmission | 345 (345–345) | 14.4 (14.4–14.4) | 8.25 (8.25–8.29) | 10.3 (10.3–10.3) |
| rTorrent | 61.0 (57.2–62.5) | 1.51 (1.40–1.60) ~ | 5.13 (5.08–5.18) | 3.46 (3.46–3.46) |
| rqbit | 54.8 (54.6–55.1) | 0.80 (0.71–0.81) ~ | 6.57 (6.56–6.59) | 4.63 (4.51–4.63) |

**Default settings, 512 MiB memory limit, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| qBittorrent | 98.9 (97.1–99.1) | 11.2 (11.2–11.3) | 8.12 (8.12–8.14) | 21.9 (21.9–22.1) |
| Deluge | 114 (114–123) | 11.1 (11.1–11.1) | 11.6 (11.6–11.6) | 40.6 (40.6–40.6) |

**TCP only, one core, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 38.4 (38.4–39.4) | 1.10 (1.10–1.10) | 1.39 (1.37–1.40) | 27.3 (27.3–27.3) |
| Transmission | 81.9 (80.9–82.2) | 12.1 (12.1–12.1) | 5.49 (5.48–5.50) | 10.6 (10.5–10.9) |
| rTorrent | 41.6 (41.1–42.6) | 1.21 (1.01–1.40) ~ | 5.04 (5.04–5.09) | 3.52 (3.51–3.52) |
| rqbit | 55.1 (55.1–55.1) | 0.80 (0.80–0.81) | 6.13 (6.10–6.13) | 4.63 (4.63–4.63) |

**TCP only, one core, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| qBittorrent | 46.5 (46.5–46.5) | 8.32 (8.31–8.41) | 5.61 (5.56–5.65) | 16.2 (16.0–16.4) |
| Deluge | 45.8 (45.8–46.3) | 8.21 (8.12–8.21) | 8.10 (8.07–8.10) | 41.7 (41.7–41.7) |

<!-- /generated -->

### S2: four seeders at different distances

Four seeders with round trips of 15, 30, 60, and 100 ms, each limited to 300 Mbit/s. rqbit and rTorrent, both on TCP, finished first. apitorrent came next. It used the least CPU and the most memory, 49 to 52 MiB.

apitorrent downloads over uTP here. In separate runs over TCP only, it finished about 4 s sooner. The difference came from the Transmission seeders, whose uTP speeds up slowly over long distances.

<!-- generated:s2 -->

**Four seeders, default settings**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 44.1 (44.1–44.1) | 1.40 (1.40–1.41) | 4.82 (4.82–4.84) | 52.4 (48.8–53.6) |
| qBittorrent ‡ | 53.2 (53.0–53.8) | 1.70 (1.70–1.70) | 9.45 (9.44–9.59) | 20.8 (20.7–20.9) |
| Transmission ‡ | 150 (150–150) | 13.0 (13.0–13.0) | 9.16 (9.15–9.28) | 10.2 (10.2–10.4) |
| Deluge ‡ | 58.2 (56.5–58.5) | 1.21 (1.21–1.21) | 12.6 (12.6–12.6) | 42.5 (42.4–42.6) |
| rTorrent | 41.1 (40.9–41.1) | 2.11 (1.70–2.11) ~ | 5.44 (5.42–5.46) | 4.47 (4.41–4.55) |
| rqbit | 39.3 (39.3–39.6) | 1.01 (1.00–1.01) | 6.68 (6.67–6.68) | 5.40 (5.40–5.41) |

**Four seeders, equalized settings**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 44.1 (44.1–44.1) | 1.31 (1.31–1.31) | 3.41 (3.40–3.43) | 49.4 (48.9–50.3) |
| qBittorrent ‡ | 53.2 (53.2–53.3) | 1.70 (1.70–1.70) | 9.46 (9.44–9.46) | 20.9 (20.9–21.0) |
| Transmission ‡ | 149 (149–149) | 13.0 (12.9–13.0) | 7.41 (7.40–7.49) | 10.3 (10.3–10.4) |
| Deluge ‡ | 58.2 (57.5–59.4) | 1.21 (1.21–1.21) | 12.6 (12.5–12.7) | 42.2 (42.0–42.8) |
| rTorrent | 40.7 (40.6–40.9) | 1.31 (1.31–1.61) ~ | 5.48 (5.46–5.59) | 4.39 (4.38–4.49) |
| rqbit | 39.6 (39.6–39.6) | 1.00 (1.00–1.01) | 6.66 (6.60–6.76) | 5.28 (5.25–5.28) |

<!-- /generated -->

### S3: 1,000 files

A 2 GiB torrent of 1,000 files, from four seeders. rqbit finished first, at 18.4 s. Deluge (19.9 s), rTorrent (20.1 s), and qBittorrent (20.2 s) were level behind it. apitorrent took 21.1 s, behind Deluge and level with rTorrent and qBittorrent. apitorrent's start-up took 0.61 s in four rounds, and 1.60 s in the other. In an earlier run, on version 0.6.5, the median was 1.60 s, but the whole download took just as long. We haven't investigated why. apitorrent used the least CPU. Its memory was level with Deluge's, and higher than the others'.

<!-- generated:s3 -->

**1,000 files**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 21.1 (20.1–21.1) | 0.61 (0.60–0.61) | 3.32 (3.31–3.33) | 39.7 (39.2–40.5) |
| qBittorrent ‡ | 20.2 (20.2–20.2) | 1.01 (1.01–1.10) | 8.65 (8.64–8.67) | 17.1 (15.5–17.7) ~ |
| Transmission ‡ | 53.8 (53.6–53.9) | 11.9 (11.9–11.9) | 6.65 (6.65–6.66) | 9.47 (9.46–9.52) |
| Deluge ‡ | 19.9 (19.9–19.9) | 0.52 (0.51–0.52) | 11.2 (11.2–11.3) | 41.7 (41.5–42.2) |
| rTorrent | 20.1 (19.9–20.6) | 1.10 (0.91–1.51) ~ | 5.54 (5.48–5.64) | 6.12 (5.98–6.21) |
| rqbit | 18.4 (18.4–18.6) | 0.51 (0.51–0.51) | 6.74 (6.73–6.74) | 5.99 (5.96–6.02) |

<!-- /generated -->

### S4: seeding to eight peers

Each client seeds three 341 MiB torrents to eight peers that can't exchange data with each other, about 8 GiB in all. Over TCP, apitorrent, qBittorrent, Deluge, and rTorrent all fill the link. rTorrent does it with the least CPU and memory.

With default settings, Deluge had the shortest time. By our tie rule, apitorrent is level with every client but Transmission. The clients that seed over uTP by default use about 7 to 13 times the CPU of rTorrent and rqbit, which use TCP. Seeding over uTP at this rate kept one Transmission thread busy, which slowed both the transfer and its answers to status requests.

<!-- generated:s4 -->

**Seeding, default settings**

| Client | Time (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|
| apitorrent | 77.5 (77.0–77.5) | 8.21 (8.19–8.22) | 97.9 (97.0–98.5) |
| qBittorrent ‡ | 79.1 (78.0–79.1) | 10.4 (10.3–10.4) | 21.1 (21.1–21.2) |
| Transmission ‡ | 121 (117–125) | 11.6 (11.6–12.2) | 589 (487–655) ~ |
| Deluge ‡ | 73.6 (73.6–74.1) | 10.2 (10.2–10.2) | 60.7 (60.6–60.8) |
| rTorrent | 76.1 (76.1–76.6) | 0.93 (0.93–0.96) | 5.12 (5.00–5.13) |
| rqbit | 80.4 (80.0–84.0) | 1.12 (1.11–1.14) | 8.91 (8.83–9.01) |

**Seeding over TCP, from disk**

| Client | Time (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|
| apitorrent | 72.9 (72.6–74.0) | 0.61 (0.60–0.61) | 58.4 (57.9–61.2) |
| qBittorrent ‡ | 74.5 (72.5–74.5) | 1.42 (1.39–1.45) | 21.1 (20.6–21.3) |
| Transmission ‡ | 77.5 (77.5–77.7) | 1.05 (1.02–1.08) | 737 (721–744) |
| Deluge ‡ | 73.2 (72.7–73.3) | 1.53 (1.48–1.59) | 52.9 (52.9–53.0) |
| rTorrent | 73.2 (72.6–73.7) | 0.48 (0.47–0.48) | 4.89 (4.82–5.00) |
| rqbit | 77.5 (76.1–78.0) | 1.11 (1.11–1.14) | 9.23 (9.13–9.34) |
| qBittorrent (libtorrent 1.2) ‡ | 72.9 (72.6–73.9) | 0.51 (0.50–0.52) | 1,038 (1,038–1,038) |

**Seeding over TCP, from RAM**

| Client | Time (s) | CPU (s/GiB) |
|---|---:|---:|
| apitorrent | 72.4 (72.4–72.5) | 0.56 (0.56–0.60) |
| qBittorrent ‡ | 73.1 (72.6–73.5) | 1.42 (1.41–1.42) |
| Transmission ‡ | 79.7 (79.1–80.7) | 1.09 (1.07–1.13) |
| Deluge ‡ | 74.5 (73.5–74.6) | 1.50 (1.48–1.51) |
| rTorrent | 73.6 (72.6–76.0) | 0.50 (0.50–0.50) |
| rqbit | 78.0 (78.0–78.4) | 1.25 (1.24–1.26) |

<!-- /generated -->

### S5: many torrents, restart and idle

Each client starts with 0, 1,000, or 10,000 seeding torrents already added, each with a single 64 KiB file. We time the restart, listing every torrent, and a clean stop, then measure what it costs to sit idle.

**Speed:** with 10,000 torrents, apitorrent restarted fastest. With 1,000, it tied with Transmission for fastest. With both, only rqbit stopped faster, and apitorrent listed them fastest. With no torrents, rTorrent, Transmission, and rqbit restarted faster, and rqbit listed faster.

**The list times don't compare equal work.** Each client's API returns different fields. With 10,000 torrents, the reply was 15.1 MB from qBittorrent, 8.6 MB from apitorrent, 7.6 MB from rqbit, 3.3 MB from rTorrent, 2.2 MB from Deluge, and 2.1 MB from Transmission.

Every reply here includes live status, such as progress and speed. rqbit can also leave it out. In our earlier runs it did: with 10,000 torrents, its reply was 1.4 MB and took 6.82 ms, faster than apitorrent's 10.2 ms.

**Idle:** Transmission used the least memory with 1,000 and 10,000 torrents. rTorrent came next with 1,000, ahead of apitorrent, and the two were level with 10,000. With no torrents, apitorrent used more memory than every client but Deluge. rTorrent and rqbit used less CPU than apitorrent with no torrents, only Transmission did with 1,000, and Transmission, qBittorrent, and Deluge did with 10,000. rTorrent, rqbit, and qBittorrent had fewer wakeups with no torrents, rTorrent and Transmission with 1,000, and Transmission, rTorrent, and Deluge with 10,000. With 10,000, rTorrent and rqbit used the most CPU. We didn't investigate why, and a setting may change it.

<!-- generated:s5 -->

**No torrents**

| Client | Restart to all ready (s) | List torrents (ms) | Stop (s) | Idle CPU (% of a core) | Idle wakeups/s | Idle memory (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| apitorrent | 0.20 (0.20–0.21) | 0.072 (0.067–0.074) | 0.25 (0.24–0.30) ~ | 0.024 (0.023–0.025) | 10.0 (10.0–10.1) | 9.40 (9.35–9.41) |
| qBittorrent | 0.22 (0.21–0.22) | 0.090 (0.088–0.092) | 0.31 (0.29–0.32) ~ | 0.024 (0.023–0.024) | 7.71 (7.69–7.72) | 8.23 (8.22–8.23) |
| Transmission | 0.068 (0.065–0.069) | 0.060 (0.058–0.085) ~ | 0.32 (0.29–0.36) ~ | 0.061 (0.059–0.071) ~ | 30.6 (29.9–30.6) | 2.71 (2.70–2.71) |
| Deluge | 0.40 (0.40–0.41) | 0.12 (0.11–0.12) | 0.31 (0.30–0.35) ~ | 0.088 (0.087–0.090) | 16.7 (16.6–16.8) | 36.7 (36.7–36.7) |
| rTorrent | 0.064 (0.055–0.068) ~ | 0.14 (0.14–0.14) | 0.28 (0.28–0.31) ~ | 0.009 (0.009–0.010) | 2.38 (2.38–2.38) | 2.40 (2.40–2.40) |
| rqbit | 0.083 (0.083–0.083) | 0.040 (0.039–0.043) ~ | 0.24 (0.23–0.27) ~ | 0.010 (0.010–0.011) | 5.61 (5.60–5.93) | 2.86 (2.85–2.86) |

**1,000 torrents**

| Client | Restart to all ready (s) | List torrents (ms) | Stop (s) | Idle CPU (% of a core) | Idle wakeups/s | Idle memory (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| apitorrent | 0.33 (0.32–0.34) | 1.22 (1.16–1.24) | 0.31 (0.29–0.34) ~ | 0.23 (0.22–0.23) | 67.6 (65.3–67.7) | 46.0 (45.2–47.7) |
| qBittorrent | 0.56 (0.55–0.57) | 50.1 (49.4–50.6) | 18.5 (18.3–18.6) | 0.23 (0.22–0.23) | 115 (110–118) | 58.3 (58.1–58.5) |
| Transmission | 0.34 (0.33–0.34) | 2.50 (2.48–2.64) | 0.73 (0.61–0.76) ~ | 0.13 (0.13–0.15) ~ | 32.1 (32.0–32.8) | 16.5 (16.4–16.5) |
| Deluge | 1.34 (1.31–1.39) | 13.5 (13.2–14.6) ~ | 0.63 (0.63–0.65) | 0.53 (0.50–0.53) | 115 (113–120) | 111 (110–114) |
| rTorrent | 0.81 (0.81–0.82) | 5.93 (5.89–6.10) | 2.20 (2.11–7.14) ~ | 0.95 (0.93–0.95) | 17.8 (17.5–17.8) | 30.0 (30.0–30.0) |
| rqbit | 0.63 (0.63–0.66) | 1.70 (1.61–1.75) | 0.23 (0.22–0.24) | 1.68 (1.64–1.70) | 690 (686–732) | 57.4 (56.2–57.4) |

**10,000 torrents**

| Client | Restart to all ready (s) | List torrents (ms) | Stop (s) | Idle CPU (% of a core) | Idle wakeups/s | Idle memory (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| apitorrent | 0.84 (0.84–0.86) | 10.2 (9.99–13.9) ~ | 0.93 (0.87–0.96) | 1.70 (1.66–1.74) | 377 (375–380) | 283 (283–285) |
| qBittorrent | 3.18 (3.15–3.23) | 576 (574–579) | 181 (180–181) | 0.76 (0.76–0.78) | 417 (416–421) | 524 (523–534) |
| Transmission | 1.98 (1.98–2.04) | 27.1 (26.6–27.5) | 6.00 (3.50–6.22) ~ | 0.62 (0.61–0.63) | 58.7 (56.8–59.0) | 135 (135–135) |
| Deluge | 8.22 (8.14–8.37) | 186 (185–187) | 4.11 (4.02–4.17) | 1.19 (1.16–1.21) | 348 (348–349) | 498 (468–504) |
| rTorrent | 13.8 (13.7–13.9) | 81.2 (80.0–82.6) | 21.1 (20.6–21.4) | 66.2 (66.2–66.3) | 146 (137–158) ~ | 282 (281–282) |
| rqbit | 20.4 (20.0–21.0) | 21.3 (21.1–21.6) | 0.46 (0.46–0.48) | 16.2 (16.0–16.2) | 3,087 (3,066–3,088) | 502 (502–504) |

<!-- /generated -->

**Compared with an earlier version:** we also ran S5 on apitorrent 0.6.5, on 2026-12-29, before we worked on its restarts and idle CPU. Since then, with 10,000 torrents, apitorrent's restart has gone from 1.37 s to 0.84 s, and its idle CPU use from 2.29% to 1.70% of a core. With 1,000, its restart has gone from 0.39 s to 0.33 s, and its idle CPU use from 0.35% to 0.23%, but its memory has risen from 43.5 to 46.0 MiB. In separate tests outside the harness, the memory in use was unchanged and the rise was smaller, about 1 MiB. It came from the change that made restarts faster, which leaves the allocator holding more freed memory. We haven't found what accounts for the rest. The results of 0.6.5 are in [`results/`](results), but the tables don't use them.

### S5: adding torrents whose files are already there

Measured once per client, so small differences mean little. With 1,000 torrents, every client except qBittorrent was seeding them all within 1.30 s. With 10,000, Transmission was the fastest at 6.23 s, against 13.6 s for apitorrent.

qBittorrent accepts the torrents quickly but, by default, checks their files one torrent at a time, about one a second. It doesn't repeat that when it restarts: with 10,000 torrents, its restart took 3.18 s.

<!-- generated:adding -->

| Client | Torrents | Adds answered (s) | All seeding (s) | CPU (s) |
|---|---:|---:|---:|---:|
| apitorrent | 1,000 | 1.05 | 1.30 | 0.69 |
| qBittorrent | 1,000 | 0.57 | 1,001 | 172 |
| Transmission | 1,000 | 0.66 | 0.66 | 0.28 |
| Deluge | 1,000 | 1.13 | 1.14 | 1.47 |
| rTorrent | 1,000 | 0.37 | 0.64 | 0.54 |
| rqbit | 1,000 | 0.65 | 0.65 | 0.79 |
| apitorrent | 10,000 | 13.5 | 13.6 | 10.9 |
| qBittorrent | 10,000 | 3.99 | 10,005 | 2,550 |
| Transmission | 10,000 | 6.21 | 6.23 | 2.83 |
| Deluge | 10,000 | 14.8 | 14.9 | 18.5 |
| rTorrent | 10,000 | 22.1 | 36.9 | 46.4 |
| rqbit | 10,000 | 16.8 | 16.8 | 22.1 |

<!-- /generated -->

### S6: recheck

Each client checks a 4 GiB file read from disk, then checks it again straight away. rqbit is not tested here. Transmission was faster than apitorrent on the first check, and so was rTorrent with one core. With four cores, rTorrent's median was also lower (2.18 s against 2.72 s), but its rounds varied enough to count as a tie. We haven't investigated the gap. The extra qBittorrent build on libtorrent 1.2 was faster too, at 2.33 s with four cores. On the second check, apitorrent and rTorrent were level and fastest. qBittorrent's main build keeps the file out of the system's file cache (the page cache), so it reads from disk both times.

<!-- generated:s6 -->

**Recheck, four cores**

| Client | First check (s) | Second check (s) | CPU, first check (s) | Files left in page cache (%) |
|---|---:|---:|---:|---:|
| apitorrent | 2.72 (2.69–2.76) | 1.69 (1.69–1.71) | 2.12 (2.10–2.17) | 100 (100–100) |
| qBittorrent | 3.34 (2.83–3.51) ~ | 3.49 (3.11–3.59) ~ | 1.93 (1.92–2.12) ~ | 0.000 (0.000–0.000) |
| Transmission | 2.35 (2.30–2.38) | 1.99 (1.99–2.02) | 2.04 (2.03–2.05) | 100 (100–100) |
| Deluge | 3.18 (3.01–3.61) ~ | 3.02 (2.98–3.04) | 2.86 (2.84–2.92) | 100 (100–100) |
| rTorrent | 2.18 (2.15–3.10) ~ | 1.70 (1.68–1.78) | 2.02 (2.01–2.14) | 100 (100–100) |
| qBittorrent (libtorrent 1.2) | 2.33 (2.25–2.53) ~ | 2.12 (1.87–2.19) ~ | 2.52 (2.20–2.53) ~ | 100 (100–100) |

**Recheck, one core**

| Client | First check (s) | Second check (s) | CPU, first check (s) | Files left in page cache (%) |
|---|---:|---:|---:|---:|
| apitorrent | 2.71 (2.69–2.74) | 1.69 (1.69–1.70) | 2.11 (2.10–2.12) | 100 (100–100) |
| qBittorrent | 3.14 (2.78–3.40) ~ | 3.09 (2.92–3.36) ~ | 1.92 (1.91–2.03) | 0.000 (0.000–0.000) |
| Transmission | 2.38 (2.29–2.40) | 1.91 (1.88–1.99) | 2.03 (2.03–2.04) | 100 (100–100) |
| Deluge | 3.56 (3.28–3.69) ~ | 2.99 (2.94–3.00) | 2.82 (2.81–2.91) | 100 (100–100) |
| rTorrent | 2.18 (2.17–2.27) | 1.71 (1.69–1.78) | 1.98 (1.96–2.07) | 100 (100–100) |

<!-- /generated -->

### S7: lossy link

A 512 MiB download over a link that drops 0.05% of packets in each direction, with a 40 ms round trip. The loss, not the 200 Mbit/s link, sets the pace: every client ran at about 16 Mbit/s over TCP and 22 to 26 Mbit/s over uTP. The clients are close to each other in every table. With qBittorrent seeding, apitorrent was faster than Transmission over both TCP and uTP, and Transmission used less CPU over uTP. rTorrent and rqbit are not tested over uTP.

Two of the ties hide a gap of more than 5%. With Transmission seeding, Deluge took 258 s over TCP against apitorrent's 275 s, and qBittorrent took 179 s over uTP against 193 s. Both count as ties because the middle halves of the rounds overlap. apitorrent's lead over Transmission over uTP is a close call: it depends on a detail of the tie rule, which [METHODOLOGY.md](METHODOLOGY.md#the-tie-rule) explains.

<!-- generated:s7 -->

**Lossy link, TCP, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 257 (251–266) | 0.91 (0.80–1.40) ~ | 6.05 (5.97–6.06) | 24.1 (24.1–24.2) |
| qBittorrent ‡ | 261 (253–265) | 1.11 (1.10–1.17) | 7.28 (7.20–7.38) | 11.5 (11.2–12.0) |
| Transmission | 273 (268–276) | 11.5 (11.5–11.7) | 6.75 (6.73–6.84) | 8.46 (8.41–8.52) |
| Deluge ‡ | 277 (266–280) | 5.02 (5.01–5.66) ~ | 11.4 (11.4–11.5) | 39.8 (38.1–40.1) |
| rTorrent | 259 (256–264) | 1.41 (1.26–1.65) ~ | 6.90 (6.86–7.03) | 3.09 (3.09–3.11) |
| rqbit | 270 (268–274) | 0.91 (0.70–1.01) ~ | 9.06 (8.98–9.20) | 4.18 (4.16–4.19) |

**Lossy link, TCP, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 275 (259–282) | 8.91 (8.86–9.51) | 6.06 (6.01–6.11) | 23.9 (23.9–24.5) |
| qBittorrent | 273 (272–277) | 9.02 (8.92–9.41) | 7.46 (7.36–7.57) | 10.8 (9.54–11.4) ~ |
| Transmission ‡ | 268 (262–282) | 11.6 (11.6–11.7) | 6.86 (6.72–6.92) | 8.47 (8.43–8.48) |
| Deluge | 258 (255–264) | 8.82 (8.51–9.57) ~ | 11.4 (11.3–11.5) | 38.3 (38.0–38.6) |
| rTorrent | 271 (259–275) | 9.02 (9.01–9.07) | 6.91 (6.84–6.93) | 3.11 (3.07–3.12) |
| rqbit | 270 (263–270) | 8.92 (8.81–8.96) | 8.96 (8.92–9.08) | 4.28 (4.17–4.34) |

**Lossy link, uTP, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 174 (166–175) | 0.80 (0.80–0.86) | 8.36 (8.29–8.52) | 26.0 (25.4–26.4) |
| qBittorrent ‡ | 169 (164–172) | 1.20 (1.20–1.26) | 9.83 (9.73–9.89) | 10.8 (10.7–11.1) |
| Transmission | 184 (179–189) | 12.1 (12.0–12.4) | 7.65 (7.59–7.69) | 8.21 (8.20–8.26) |
| Deluge ‡ | 168 (166–173) | 1.01 (0.86–1.21) ~ | 13.7 (13.6–13.8) | 39.0 (38.4–39.0) |

**Lossy link, uTP, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 193 (187–195) | 11.6 (11.6–11.9) | 8.88 (8.80–9.01) | 24.8 (24.5–24.9) |
| qBittorrent | 179 (172–188) | 11.0 (10.8–11.1) | 10.4 (10.4–10.6) | 9.79 (9.75–9.85) |
| Transmission ‡ | 184 (183–189) | 13.4 (13.3–13.6) | 7.95 (7.90–8.06) | 8.26 (8.23–8.28) |
| Deluge | 186 (183–191) | 10.9 (10.6–11.1) | 14.4 (14.3–14.6) | 38.2 (38.2–38.2) |

<!-- /generated -->

### S8: encryption required

The S1 download over TCP with encryption required, on four cores and on one. rqbit is not tested here. apitorrent finished about 2 s before rTorrent, both on four cores and on one. apitorrent used the least CPU, and rTorrent the least memory. Encryption roughly doubled apitorrent's CPU use. All three clients that downloaded from qBittorrent finished slightly sooner than without encryption, and we don't know why.

<!-- generated:s8 -->

**Encryption required, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 37.3 (37.3–37.4) | 1.10 (1.10–1.10) | 3.24 (3.21–3.30) | 32.7 (30.7–34.7) ~ |
| Transmission | 77.0 (77.0–77.0) | 12.0 (12.0–12.1) | 7.85 (7.84–7.86) | 10.5 (10.5–10.5) |
| rTorrent | 39.3 (39.1–39.4) | 1.41 (1.30–1.51) ~ | 6.15 (6.13–6.18) | 3.54 (3.53–3.54) |

**Encryption required, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| qBittorrent | 49.5 (46.3–51.0) | 8.51 (8.41–8.52) | 6.50 (6.41–6.52) | 15.1 (13.4–15.1) ~ |
| Deluge | 48.0 (47.7–49.2) | 8.22 (8.22–8.32) | 10.6 (10.5–10.7) | 41.7 (41.7–41.7) |

**Encryption required, one core, qBittorrent seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 37.6 (37.4–37.9) | 1.20 (1.20–1.20) | 2.97 (2.96–3.08) | 27.1 (26.8–27.2) |
| Transmission | 77.0 (77.0–77.0) | 12.1 (12.0–12.1) | 7.89 (7.86–7.91) | 10.5 (10.5–10.5) |
| rTorrent | 39.7 (39.6–40.4) | 1.31 (1.30–1.40) | 5.93 (5.87–5.98) | 3.52 (3.52–3.52) |

**Encryption required, one core, Transmission seeding**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| qBittorrent | 50.8 (49.3–51.1) | 8.52 (8.51–8.61) | 6.83 (6.80–6.85) | 15.1 (14.5–15.2) |
| Deluge | 47.8 (47.5–48.1) | 8.12 (8.12–8.31) | 9.07 (9.03–9.13) | 41.7 (41.7–41.7) |

<!-- /generated -->

### S9: 100 torrents added at once

100 torrents of 16 MiB each, from two seeders. **The times aren't a fair ranking**, and none of them count in the summary. Over all measured attempts, Deluge took 14.6 to 191 s, qBittorrent 15.6 to 137 s, Transmission 27.4 to 83.1 s, and rqbit 18.4 to 32.5 s. The slow runs come in steps of about a minute, which looks like a retry timer, but we haven't confirmed that or which side causes it. apitorrent took 16.2 to 18.2 s and rTorrent 16.5 to 17.2 s.

apitorrent used the least CPU and the most memory, 95 MiB.

<!-- generated:s9 -->

**100 torrents at once**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 17.2 (16.2–17.2) | 0.51 (0.50–0.51) | 4.02 (4.00–4.06) | 94.6 (92.8–95.5) |
| qBittorrent ‡† | 17.2 (15.9–23.3) ~ | 0.90 (0.90–0.90) | 8.52 (8.49–8.71) | 45.8 (45.1–49.3) |
| Transmission ‡ | 48.7 (27.6–82.6) ~ | 11.2 (11.2–11.2) | 6.89 (6.89–6.95) | 20.9 (20.6–21.3) |
| Deluge ‡† | 71.3 (68.2–130) ~ | 0.40 (0.40–0.41) | 12.3 (12.1–12.4) | 66.8 (58.9–68.7) ~ |
| rTorrent | 17.0 (16.7–17.2) | 0.61 (0.61–0.70) ~ | 6.44 (6.27–6.52) | 13.1 (12.0–13.2) |
| rqbit | 20.1 (18.4–20.7) ~ | 0.31 (0.31–0.31) | 6.59 (6.59–6.65) | 32.1 (31.0–32.1) |

<!-- /generated -->

### S10: v2 and hybrid torrents

A 2 GiB download over TCP from qBittorrent, once as a BitTorrent v2 torrent (the newer format, with SHA-256 hashes) and once as a hybrid that works with both v1 and v2 clients. Transmission, rTorrent, and rqbit are not tested with the v2 torrent. With the v2 torrent, apitorrent and qBittorrent were level. With the hybrid, apitorrent, qBittorrent, and rTorrent were level, and rTorrent used the least memory. apitorrent used the least CPU with both.

An earlier build of apitorrent failed the hybrid test completely because of a handshake bug. That is fixed in the build measured here.

<!-- generated:s10 -->

**v2 torrent**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 20.1 (20.1–21.1) | 0.70 (0.70–1.70) ~ | 1.68 (1.65–1.70) | 26.8 (26.7–27.1) |
| qBittorrent ‡ | 20.2 (20.2–20.2) | 1.11 (1.11–1.11) | 5.35 (5.29–5.58) | 33.3 (31.5–33.3) |
| Deluge ‡ | 23.4 (23.1–23.4) | 5.02 (5.02–5.02) | 8.73 (8.60–8.85) | 56.4 (56.4–56.4) |

**Hybrid torrent**

| Client | Time (s) | of which start-up (s) | CPU (s/GiB) | Peak memory (MiB) |
|---|---:|---:|---:|---:|
| apitorrent | 20.1 (19.1–20.1) | 0.70 (0.70–0.70) | 2.03 (2.01–2.06) | 26.6 (25.1–27.2) |
| qBittorrent ‡ | 19.9 (19.9–20.2) | 1.10 (1.10–1.10) | 5.72 (5.71–5.80) | 32.0 (31.7–32.6) |
| Transmission | 45.8 (45.6–46.3) | 12.1 (12.1–12.1) | 5.10 (5.08–5.12) | 9.92 (9.89–9.97) |
| Deluge ‡ | 23.1 (23.1–23.1) | 5.02 (4.91–5.02) | 9.23 (9.23–9.40) | 56.7 (56.7–58.7) |
| rTorrent | 20.1 (19.8–20.1) | 1.00 (0.90–1.01) ~ | 5.16 (5.16–5.17) | 3.58 (3.57–3.58) |
| rqbit | 24.8 (24.8–24.8) | 0.50 (0.50–0.50) | 6.39 (6.35–6.43) | 4.52 (4.50–4.55) |

<!-- /generated -->

## Runs used

apitorrent's code is that of version 0.6.10, commit [`5582d3a5`](https://github.com/cinderblock/apitorrent/commit/5582d3a50d0e2052105b3fed6978da0591a442ed). The commits below show which version of this repository ran. The runs before 2026-12-29 have other ids in the raw records, because planning notes in this repository's history were edited later. [`src/report.ts`](src/report.ts) lists both ids. The code and the benchmark are the same.

<!-- generated:runs -->

| Run | Used for | Repo commit |
|---|---|---|
| [`2026-12-09-night1`](results/2026-12-09-night1/summary.md) | S1 and S8, other clients | `74410967` |
| [`2026-12-10-night2`](results/2026-12-10-night2/summary.md) | S2, S3, S9 and S10, other clients | `bffeabd8` |
| [`2026-12-12-night2-reruns`](results/2026-12-12-night2-reruns/summary.md) | S3, rqbit (harness bug fixed) | `ca850235` |
| [`2026-12-12-night3`](results/2026-12-12-night3/summary.md) | S5 (0 and 1,000 torrents), S6 and S7, other clients | `ca850235` |
| [`2026-12-13-s4`](results/2026-12-13-s4/summary.md) | S4, other clients | `d226b852` |
| [`2026-12-13-s5-0-rtorrent`](results/2026-12-13-s5-0-rtorrent/summary.md) | S5 with no torrents, rTorrent (harness bug fixed) | `d226b852` |
| [`2026-12-14-night4b`](results/2026-12-14-night4b/summary.md) | qBittorrent on libtorrent 1.2, except S6 | `af27bd49` |
| [`2026-12-22-rqbit-s5`](results/2026-12-22-rqbit-s5/summary.md) | S5 (0 and 1,000 torrents), rqbit (live status in its list) | `1d74620e` |
| [`2026-12-23-s4-transmission-ootb`](results/2026-12-23-s4-transmission-ootb/summary.md) | S4 with default settings, Transmission (quiet server) | `01088162` |
| [`2026-12-23-night4-others`](results/2026-12-23-night4-others/summary.md) | S5 (10,000 torrents), other clients; S6, qBittorrent on libtorrent 1.2 (quiet server) | `01088162` |
| [`2027-01-01-apitorrent-night1`](results/2027-01-01-apitorrent-night1/summary.md) | S1 and S8, apitorrent | `5582d3a5` |
| [`2027-01-01-apitorrent-night2`](results/2027-01-01-apitorrent-night2/summary.md) | S2, S3, S4, S9 and S10, apitorrent | `5582d3a5` |
| [`2027-01-01-apitorrent-night3`](results/2027-01-01-apitorrent-night3/summary.md) | S5 (0 and 1,000 torrents), S6 and S7, apitorrent | `5582d3a5` |
| [`2027-01-01-apitorrent-night4`](results/2027-01-01-apitorrent-night4/summary.md) | S5 (10,000 torrents), apitorrent | `5582d3a5` |

<!-- /generated -->
