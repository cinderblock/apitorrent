# night2: summary

Commit 5582d3a50d0e2052105b3fed6978da0591a442ed, seed `night2-2027-01-01T08:21:09.309Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 944 Mbit/s down, 956 Mbit/s up, ping 20.07 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.1 (19.1–20.1) | 856 (856–901) | 0.70 (0.70–0.70) | 991 (975–993) | 19.3 (19.0–19.8) | 21.1 (20.6–21.1) | 2.03 (2.01–2.06) | 26.6 (25.1–27.2) | 5 |  |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.1 (20.1–21.1) | 856 (815–856) | 0.70 (0.70–1.70) | 991 (991–993) | 19.7 (19.0–20.0) | 20.8 (20.2–21.1) | 1.68 (1.65–1.70) | 26.8 (26.7–27.1) | 5 | IQR/median > 10%: startS |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–44.1) | 779 (779–779) | 1.31 (1.31–1.31) | 884 (884–884) | 43.2 (43.1–43.2) | 44.2 (44.2–44.2) | 3.41 (3.40–3.43) | 49.4 (48.9–50.3) | 5 |  |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–44.1) | 779 (779–779) | 1.40 (1.40–1.41) | 885 (885–888) | 43.2 (43.1–43.2) | 44.2 (44.2–44.4) | 4.82 (4.82–4.84) | 52.4 (48.8–53.6) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (20.1–21.1) | 815 (815–856) | 0.61 (0.60–0.61) | 992 (974–997) | 20.2 (20.0–20.5) | 21.1 (20.1–21.1) | 3.32 (3.31–3.33) | 39.7 (39.2–40.5) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.9 (72.6–74.0) | 941 (927–946) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.61 (0.60–0.61) | 58.4 (57.9–61.2) | 1.00 (1.00–1.00) | 26.9 (26.8–27.1) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.4 (72.4–72.5) | 948 (947–948) | 1.10 (1.10–1.20) | 1000 (1000–1000) | 0.56 (0.56–0.60) | 26.7 (23.9–27.5) | 5 |  |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 77.5 (77.0–77.5) | 886 (886–892) | 1.31 (1.30–1.40) | 992 (986–992) | 8.21 (8.19–8.22) | 97.9 (97.0–98.5) | 1.00 (1.00–1.00) | 20.7 (18.4–27.0) | 5 |  |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 17.2 (16.2–17.2) | 782 (782–830) | 0.51 (0.50–0.51) | 996 (992–998) | 16.4 (15.7–16.6) | 17.2 (16.2–17.2) | 4.02 (4.00–4.06) | 94.6 (92.8–95.5) | 5 |  |
