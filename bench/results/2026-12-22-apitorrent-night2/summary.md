# night2: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night2-2026-12-22T14:01:08.676Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 946 Mbit/s down, 956 Mbit/s up, ping 20.055 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.3 (20.3–21.3) | 806 (806–846) | 0.70 (0.70–0.70) | 991 (948–995) | 19.0 (19.0–19.6) | 21.4 (20.4–21.4) | 5.61 (5.59–5.62) | 25.3 (25.2–27.2) | 5 |  |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.3 (20.3–21.3) | 806 (806–846) | 0.70 (0.70–0.70) | 974 (972–992) | 19.2 (19.1–19.4) | 21.4 (20.4–21.4) | 5.27 (5.23–5.27) | 24.0 (24.0–25.0) | 5 |  |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.4 (44.4–44.4) | 775 (775–775) | 1.20 (1.20–1.20) | 885 (885–885) | 42.9 (42.9–42.9) | 44.4 (44.4–44.4) | 11.1 (11.1–11.1) | 174 (174–176) | 5 |  |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.4 (44.4–44.4) | 775 (774–775) | 1.30 (1.20–1.30) | 884 (884–884) | 43.0 (42.9–43.0) | 44.4 (44.4–44.4) | 12.9 (12.8–12.9) | 177 (176–181) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 21.3 (21.3–21.3) | 806 (805–806) | 1.60 (1.60–1.60) | 970 (969–972) | 20.9 (20.9–21.0) | 21.4 (21.4–21.4) | 10.1 (10.1–10.2) | 114 (101–118) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 73.0 (73.0–73.4) | 940 (935–940) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.63 (0.63–0.63) | 61.9 (61.9–62.5) | 1.00 (1.00–1.00) | 27.0 (18.5–27.4) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.9 (72.9–72.9) | 941 (941–942) | 1.10 (1.10–1.20) | 1000 (1000–1000) | 0.61 (0.60–0.62) | 27.0 (26.9–27.0) | 5 |  |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 76.4 (76.0–77.0) | 898 (891–903) | 1.30 (1.30–1.31) | 994 (993–998) | 10.2 (10.2–10.2) | 108 (106–110) | 1.00 (1.00–1.00) | 27.0 (26.7–27.2) | 5 |  |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 17.4 (16.5–17.4) | 771 (771–815) | 0.50 (0.41–0.50) | 995 (985–998) | 16.0 (15.5–16.1) | 17.4 (16.5–17.5) | 9.94 (9.91–9.97) | 126 (125–134) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: startS |
