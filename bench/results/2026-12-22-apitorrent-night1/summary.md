# night1: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night1-2026-12-22T12:20:38.530Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 944 Mbit/s down, 956 Mbit/s up, ping 20.065 ms
- Link P3: iperf3 34067 Mbit/s down, 35184 Mbit/s up, ping 0.016 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.5 (39.3–40.6) | 870 (846–873) | 1.10 (1.10–1.10) | 955 (944–955) | 38.6 (38.5–38.7) | 39.6 (39.4–40.6) | 4.84 (4.83–4.86) | 21.6 (20.0–21.6) | 5 |  |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.78–2.79) | 12335 (12329–12340) | 0.20 (0.20–0.20) | 16539 (15929–17018) | 2.40 (2.30–2.50) | 1.33 (1.32–1.33) | 5 |  |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 40.4 (40.3–43.3) | 851 (793–852) | 1.20 (1.20–1.20) | 908 (880–909) | 39.5 (39.5–42.5) | 40.4 (40.4–43.4) | 10.8 (10.8–10.8) | 44.7 (42.3–74.9) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.3 (38.3–38.4) | 896 (896–896) | 1.10 (1.10–1.10) | 979 (966–982) | 37.6 (37.5–37.8) | 38.4 (38.4–38.4) | 5.15 (5.10–5.20) | 32.8 (29.0–33.0) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 49.4 (49.4–49.4) | 696 (696–696) | 9.51 (9.51–9.52) | 941 (941–942) | 48.1 (48.0–48.1) | 49.4 (49.4–49.4) | 5.02 (5.00–5.03) | 32.7 (32.6–36.4) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.3 (43.4–44.4) | 775 (775–792) | 1.20 (1.20–1.20) | 829 (823–882) | 42.8 (42.7–42.9) | 44.4 (43.4–44.4) | 9.44 (9.38–9.55) | 43.0 (40.8–43.5) | 5 | tainted rounds 1,2,3,4,5 |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.3 (97.3–99.3) | 350 (346–353) | 12.3 (12.3–12.3) | 425 (425–425) | 97.0 (97.0–97.0) | 98.3 (97.3–99.3) | 9.07 (9.06–9.07) | 35.2 (34.8–36.8) | 5 |  |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 41.3 (40.4–41.4) | 831 (831–851) | 1.20 (1.20–1.20) | 931 (900–952) | 39.8 (39.8–39.9) | 41.4 (40.4–41.4) | 10.8 (10.8–10.9) | 43.0 (42.6–43.1) | 5 | tainted rounds 1,2,3,4,5 |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.3 (98.3–98.5) | 349 (349–350) | 12.3 (12.3–12.3) | 424 (423–424) | 97.2 (97.2–97.2) | 98.4 (98.4–98.6) | 10.3 (10.3–10.3) | 37.0 (36.8–37.2) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.7 (38.6–38.7) | 888 (888–890) | 1.20 (1.20–1.20) | 972 (970–973) | 37.9 (37.9–38.0) | 38.7 (38.7–38.7) | 6.28 (6.28–6.32) | 20.3 (20.3–21.6) | 5 |  |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.4 (38.3–38.4) | 896 (896–896) | 1.10 (1.10–1.10) | 984 (983–984) | 37.5 (37.5–37.5) | 38.4 (38.4–38.4) | 6.67 (6.65–6.68) | 30.6 (29.3–31.0) | 5 |  |
