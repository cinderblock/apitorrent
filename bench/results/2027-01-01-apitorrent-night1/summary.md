# night1: summary

Commit 5582d3a50d0e2052105b3fed6978da0591a442ed, seed `night1-2027-01-01T07:00:13.264Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 947 Mbit/s down, 956 Mbit/s up, ping 20.064 ms
- Link P3: iperf3 34261 Mbit/s down, 34891 Mbit/s up, ping 0.018 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.4–39.4) | 895 (873–896) | 1.10 (1.10–1.10) | 977 (954–977) | 37.6 (37.6–38.3) | 39.4 (38.8–39.5) | 1.39 (1.37–1.40) | 27.3 (27.3–27.3) | 5 |  |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.79–2.79) | 12324 (12320–12329) | 0.20 (0.20–0.20) | 16207 (15728–16666) | 2.40 (2.30–2.50) | 1.34 (1.34–1.35) | 5 |  |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (37.4–38.4) | 895 (895–919) | 1.20 (1.20–1.20) | 979 (978–979) | 37.3 (37.2–37.4) | 38.4 (37.4–38.5) | 4.17 (4.17–4.21) | 135 (41.2–138) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.4–38.6) | 896 (890–896) | 1.10 (1.10–1.10) | 984 (979–985) | 37.7 (37.3–37.8) | 38.4 (38.4–38.7) | 1.50 (1.50–1.54) | 32.6 (31.3–32.9) | 5 |  |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 47.4 (47.4–48.4) | 725 (710–725) | 9.51 (9.42–9.51) | 962 (946–972) | 46.8 (46.4–47.9) | 48.4 (47.4–49.5) | 1.51 (1.50–1.52) | 32.6 (31.0–32.7) | 5 |  |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 46.6 (38.4–47.4) | 737 (725–896) | 1.20 (1.20–2.20) | 797 (770–1000) | 45.4 (37.6–46.5) | 46.7 (38.4–47.4) | 2.70 (2.66–2.71) | 38.0 (33.8–40.8) | 5 | IQR/median > 10%: clientS, wireS, startS, durableS, goodputMbit, steadyMbit, memAnonPeakMiB |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 102 (102–102) | 336 (335–336) | 12.5 (12.3–12.5) | 405 (405–405) | 101 (101–101) | 102 (102–103) | 3.12 (3.03–3.14) | 35.6 (32.2–36.8) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (37.4–38.4) | 896 (895–919) | 1.20 (1.20–1.20) | 979 (969–1000) | 38.0 (36.6–38.3) | 38.4 (37.4–38.4) | 4.22 (4.14–4.26) | 36.1 (32.8–38.0) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 102 (102–103) | 336 (335–336) | 12.5 (12.5–12.5) | 404 (404–405) | 102 (102–102) | 103 (102–103) | 4.62 (4.57–4.64) | 35.3 (34.4–37.4) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 37.6 (37.4–37.9) | 913 (908–920) | 1.20 (1.20–1.20) | 991 (991–995) | 36.9 (36.8–37.0) | 37.9 (37.7–38.4) | 2.97 (2.96–3.08) | 27.1 (26.8–27.2) | 5 |  |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 37.3 (37.3–37.4) | 920 (920–920) | 1.10 (1.10–1.10) | 1000 (993–1000) | 36.9 (36.7–36.9) | 37.7 (37.6–37.7) | 3.24 (3.21–3.30) | 32.7 (30.7–34.7) | 5 | IQR/median > 10%: memAnonPeakMiB |
