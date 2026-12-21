# night2: summary

Commit 7b5fe1e6c57e1c8c35f99d589507a52d0201279c, seed `night2-2026-12-13T02:22:29.528Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 947 Mbit/s down, 956 Mbit/s up, ping 20.085 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.9 (20.9–21.9) | 824 (786–824) | 0.70 (0.70–0.70) | 993 (959–993) | 19.0 (19.0–19.4) | 20.9 (20.9–21.9) | 5.73 (5.67–5.75) | 13.8 (13.1–15.7) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 43.9 (43.9–43.9) | 783 (782–783) | 1.21 (1.21–1.21) | 889 (889–890) | 42.8 (42.8–42.8) | 43.9 (43.9–43.9) | 11.4 (11.4–11.4) | 171 (170–177) | 5 |  |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 43.9 (43.9–43.9) | 783 (783–783) | 1.30 (1.30–1.31) | 889 (889–889) | 42.8 (42.8–42.9) | 43.9 (43.9–43.9) | 13.1 (13.0–13.1) | 175 (173–179) | 5 |  |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.9 (19.9–22.9) | 824 (751–865) | 0.61 (0.61–0.61) | 972 (968–994) | 20.1 (19.6–22.1) | 20.9 (19.9–22.9) | 10.3 (10.3–10.4) | 92.6 (65.9–94.8) | 5 | IQR/median > 10%: clientS, wireS, durableS, goodputMbit, memAnonPeakMiB |
| rqbit | 18.4 (18.4–18.6) | 935 (923–936) | 0.51 (0.51–0.51) | 1000 (999–1000) | 18.3 (18.3–18.3) | 18.8 (18.6–18.9) | 6.74 (6.73–6.74) | 5.99 (5.96–6.02) | 5 |  |
