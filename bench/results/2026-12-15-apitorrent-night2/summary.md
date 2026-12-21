# night2: summary

Commit 1d07d280df80a0df8a7bbc4b1b0d5d922da306be, seed `night2-2026-12-15T14:00:14.063Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 943 Mbit/s down, 956 Mbit/s up, ping 20.074 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (20.8–21.1) | 815 (815–825) | 0.70 (0.70–0.70) | 992 (947–994) | 19.0 (19.0–19.6) | 21.1 (20.9–21.1) | 5.70 (5.68–5.71) | 13.1 (13.0–13.1) | 5 |  |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (21.1–21.1) | 815 (815–815) | 0.70 (0.70–0.70) | 992 (991–995) | 19.0 (19.0–19.0) | 21.1 (21.1–21.1) | 5.25 (5.24–5.26) | 13.8 (13.5–15.5) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–44.1) | 779 (779–779) | 1.21 (1.20–1.21) | 887 (887–887) | 42.9 (42.9–42.9) | 44.2 (44.2–44.2) | 11.3 (11.3–11.4) | 172 (172–173) | 5 |  |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 45.1 (44.1–45.1) | 762 (762–779) | 1.21 (1.21–1.30) | 886 (886–886) | 42.9 (42.9–43.0) | 45.2 (44.2–45.2) | 13.2 (13.0–13.2) | 179 (176–183) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.1 (20.1–21.1) | 856 (815–856) | 0.60 (0.60–0.60) | 988 (969–994) | 19.2 (18.8–20.1) | 20.2 (20.1–21.1) | 10.4 (10.3–10.5) | 86.7 (79.1–98.9) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 73.1 (73.0–73.1) | 940 (939–940) | 1.10 (1.00–1.10) | 1000 (1000–1000) | 0.61 (0.61–0.62) | 41.0 (40.7–41.5) | 1.00 (1.00–1.00) | 19.1 (18.7–27.8) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.9 (72.4–73.0) | 941 (940–948) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.58 (0.58–0.61) | 26.8 (26.8–27.1) | 5 |  |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 76.5 (76.0–77.1) | 897 (891–903) | 1.30 (1.21–1.41) | 997 (995–997) | 10.3 (10.2–10.4) | 89.4 (89.4–89.5) | 1.00 (1.00–1.00) | 22.0 (18.2–27.4) | 5 | IQR/median > 10%: startS |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.0 (38.2–39.2) | 344 (342–351) | 0.70 (0.70–0.70) | 369 (368–388) | 38.7 (37.7–38.7) | 39.0 (38.3–39.2) | 10.5 (10.2–10.7) | 48.0 (42.3–48.7) | 5 | IQR/median > 10%: memAnonPeakMiB |
