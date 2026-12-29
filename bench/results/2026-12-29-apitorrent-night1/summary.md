# night1: summary

Commit 3e2d8aa192a077f04187328789915462e1d5f9ff, seed `night1-2026-12-29T08:52:17.891Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 947 Mbit/s down, 956 Mbit/s up, ping 20.057 ms
- Link P3: iperf3 34274 Mbit/s down, 34979 Mbit/s up, ping 0.018 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.4–38.4) | 896 (896–896) | 1.10 (1.10–1.10) | 980 (977–982) | 37.5 (37.5–37.6) | 38.4 (38.4–38.8) | 1.38 (1.37–1.44) | 27.2 (26.5–27.2) | 5 |  |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.79–2.79) | 12330 (12326–12336) | 0.20 (0.20–0.20) | 16426 (16068–16732) | 2.40 (2.40–2.60) | 1.37 (1.37–1.38) | 5 |  |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 37.4 (37.4–37.4) | 919 (919–920) | 1.20 (1.20–1.20) | 1000 (1000–1000) | 36.6 (36.6–36.6) | 37.4 (37.4–37.4) | 4.18 (4.18–4.21) | 42.6 (36.7–43.0) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.4–39.4) | 896 (873–896) | 1.10 (1.10–2.10) | 982 (979–982) | 38.0 (37.7–38.4) | 39.1 (38.4–39.4) | 1.54 (1.51–1.55) | 33.4 (31.9–33.7) | 5 | IQR/median > 10%: startS |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 48.4 (48.4–48.4) | 710 (710–710) | 9.61 (9.52–9.62) | 943 (941–946) | 48.0 (47.9–48.1) | 49.3 (48.4–49.5) | 1.55 (1.50–1.55) | 33.0 (31.3–33.1) | 5 |  |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 42.4 (38.4–54.4) | 811 (632–896) | 2.20 (2.20–2.20) | 874 (736–1000) | 41.5 (37.7–54.0) | 42.4 (38.4–55.0) | 2.68 (2.67–2.77) | 37.1 (36.2–38.4) | 5 | IQR/median > 10%: clientS, wireS, durableS, goodputMbit, steadyMbit |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 102 (102–102) | 336 (336–336) | 12.5 (12.5–12.5) | 405 (405–405) | 101 (101–101) | 102 (102–102) | 3.17 (3.14–3.21) | 32.6 (32.1–34.2) | 5 |  |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 37.4 (37.4–38.4) | 919 (896–919) | 1.20 (1.20–2.20) | 1000 (1000–1000) | 36.6 (36.6–37.6) | 37.7 (37.4–38.4) | 4.18 (4.17–4.24) | 33.9 (32.3–34.9) | 5 | IQR/median > 10%: startS |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 102 (102–102) | 336 (336–336) | 12.5 (12.4–12.5) | 404 (404–404) | 101 (101–102) | 102 (102–102) | 4.62 (4.61–4.65) | 37.1 (36.4–38.6) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 37.4 (37.4–37.4) | 920 (920–920) | 1.20 (1.20–1.20) | 988 (986–991) | 37.1 (36.9–37.1) | 37.5 (37.4–37.6) | 3.16 (2.99–3.17) | 27.3 (26.4–27.4) | 5 |  |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.3–38.4) | 896 (896–896) | 1.10 (1.10–2.10) | 990 (988–991) | 37.5 (37.3–37.9) | 38.4 (38.4–38.4) | 3.27 (3.21–3.29) | 35.9 (35.0–36.6) | 5 | IQR/median > 10%: startS |
