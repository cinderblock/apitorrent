# night2: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night2-2026-12-21T13:51:14.239Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.069 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (20.6–21.1) | 816 (815–834) | 0.70 (0.70–0.70) | 979 (973–994) | 19.1 (19.0–19.1) | 21.1 (20.7–21.1) | 5.77 (5.68–5.91) | 16.2 (15.9–16.2) | 5 |  |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (20.8–22.6) | 815 (760–825) | 0.70 (0.70–0.70) | 972 (907–985) | 19.2 (19.1–20.4) | 21.1 (20.9–22.6) | 5.41 (5.34–5.50) | 14.9 (14.0–15.8) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.7 (44.6–44.7) | 769 (769–770) | 1.20 (1.20–1.21) | 879 (869–885) | 43.2 (42.9–43.5) | 44.7 (44.7–44.7) | 12.1 (12.0–12.4) | 216 (209–258) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 45.1 (44.9–45.9) | 762 (749–766) | 1.30 (1.30–1.30) | 888 (888–890) | 43.1 (42.9–43.4) | 45.2 (44.9–45.9) | 13.2 (13.2–13.4) | 187 (186–194) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 22.8 (22.8–23.6) | 752 (728–753) | 1.60 (1.60–1.61) | 984 (977–992) | 22.2 (21.6–22.7) | 22.9 (22.9–23.7) | 10.5 (10.3–10.7) | 86.5 (67.5–95.7) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.9 (72.8–73.1) | 942 (939–942) | 1.10 (1.10–1.11) | 1000 (1000–1000) | 0.68 (0.68–0.71) | 54.3 (52.2–54.8) | 1.00 (1.00–1.00) | 19.7 (18.6–27.1) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.7 (72.6–73.3) | 944 (936–946) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.67 (0.61–0.72) | 25.6 (25.5–27.1) | 5 | IQR/median > 10%: cpuSPerGiB |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 78.5 (77.5–78.8) | 874 (871–886) | 1.52 (1.40–1.81) | 997 (994–998) | 10.1 (9.73–10.2) | 99.3 (98.3–99.8) | 1.00 (1.00–1.00) | 27.4 (27.3–28.0) | 5 | IQR/median > 10%: startS |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 17.2 (16.9–18.0) | 779 (746–793) | 0.50 (0.50–0.51) | 920 (901–972) | 16.9 (16.2–17.3) | 17.3 (17.0–18.0) | 10.1 (10.1–10.1) | 110 (106–111) | 5 | tainted rounds 1,2,3,4,5 |
