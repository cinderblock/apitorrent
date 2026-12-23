# night2: summary

Commit 59478eb84f5431134ee501a4ef4306b73b2e66be, seed `night2-2026-12-16T13:45:01.606Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 947 Mbit/s down, 956 Mbit/s up, ping 20.062 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (21.1–21.1) | 815 (815–816) | 0.70 (0.70–0.70) | 993 (989–994) | 19.0 (19.0–19.1) | 21.1 (21.1–21.1) | 5.64 (5.64–5.66) | 15.0 (13.0–15.8) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.1 (21.1–21.1) | 816 (815–816) | 0.70 (0.70–0.70) | 993 (992–993) | 19.0 (19.0–19.0) | 21.1 (21.1–21.1) | 5.19 (5.18–5.27) | 12.8 (12.0–14.6) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–44.1) | 779 (779–779) | 1.21 (1.21–1.21) | 887 (887–888) | 42.8 (42.8–42.8) | 44.2 (44.2–44.2) | 11.1 (11.0–11.1) | 178 (176–179) | 5 |  |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–44.1) | 779 (779–779) | 1.20 (1.20–1.30) | 886 (886–887) | 42.9 (42.8–43.0) | 44.2 (44.2–44.2) | 12.8 (12.7–12.8) | 181 (178–184) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.1 (20.1–22.1) | 856 (778–856) | 0.61 (0.60–0.61) | 987 (967–993) | 19.3 (19.2–21.1) | 20.1 (20.1–22.1) | 10.0 (10.0–10.1) | 121 (114–128) | 5 | IQR/median > 10%: clientS, memAnonPeakMiB |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.5 (72.5–73.0) | 946 (940–947) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.63 (0.62–0.64) | 41.7 (41.0–42.2) | 1.00 (1.00–1.00) | 19.5 (19.4–27.1) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 73.0 (72.9–73.9) | 941 (929–942) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.60 (0.60–0.61) | 27.0 (26.5–27.3) | 5 |  |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 78.9 (77.5–79.1) | 870 (868–886) | 1.31 (1.31–1.40) | 999 (997–999) | 10.1 (10.1–10.1) | 91.1 (89.7–93.6) | 1.00 (1.00–1.00) | 26.8 (18.9–27.1) | 5 |  |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 17.1 (16.1–17.1) | 783 (783–831) | 0.41 (0.40–0.41) | 993 (987–1000) | 15.8 (15.8–15.9) | 17.2 (16.2–17.2) | 9.92 (9.86–9.98) | 116 (115–117) | 5 | tainted rounds 1,2,3,4,5 |
