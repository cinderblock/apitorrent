# night1: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night1-2026-12-21T12:05:28.596Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.069 ms
- Link P3: iperf3 34552 Mbit/s down, 34473 Mbit/s up, ping 0.021 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.8 (38.9–43.5) | 864 (790–883) | 1.10 (1.10–1.10) | 932 (874–965) | 39.1 (38.2–42.6) | 39.8 (39.0–43.6) | 4.92 (4.91–4.98) | 13.8 (12.4–14.0) | 5 | IQR/median > 10%: clientS, wireS, durableS, goodputMbit, memAnonPeakMiB |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.78–3.79) | 12324 (9063–12338) | 0.20 (0.20–0.20) | 16001 (15457–16536) | 2.40 (2.40–2.80) | 1.35 (1.31–1.43) | 5 | IQR/median > 10%: clientS, wireS, goodputMbit |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 41.4 (41.4–43.1) | 831 (797–831) | 1.20 (1.20–1.21) | 939 (909–950) | 40.3 (40.2–42.2) | 41.4 (41.4–43.2) | 11.1 (11.0–11.1) | 34.1 (33.6–37.3) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.9 (38.4–40.6) | 883 (846–896) | 1.11 (1.10–1.11) | 976 (957–977) | 38.0 (37.7–39.2) | 39.0 (38.4–40.6) | 5.27 (5.21–5.29) | 21.2 (19.3–23.3) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 49.9 (48.9–50.1) | 689 (685–702) | 9.32 (9.21–9.51) | 938 (935–953) | 48.0 (47.6–48.0) | 49.9 (49.0–50.2) | 5.31 (5.19–5.31) | 21.1 (20.1–23.1) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 52.4 (48.6–54.4) | 656 (632–706) | 1.20 (1.20–1.20) | 768 (747–838) | 51.0 (46.5–52.7) | 52.5 (48.7–54.4) | 9.72 (9.62–9.78) | 33.4 (32.6–33.6) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: clientS, wireS, durableS, goodputMbit, steadyMbit |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.3 (97.6–98.4) | 349 (349–352) | 12.3 (12.2–12.4) | 425 (424–425) | 97.2 (96.8–97.6) | 98.4 (97.6–98.4) | 9.25 (9.24–9.29) | 29.3 (27.9–29.7) | 5 |  |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 41.6 (41.6–42.1) | 826 (816–826) | 1.20 (1.20–1.21) | 888 (885–942) | 40.9 (40.5–41.2) | 41.7 (41.7–42.1) | 11.0 (11.0–11.0) | 31.8 (30.6–32.3) | 5 | tainted rounds 1,2,3,4,5 |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.4 (98.1–98.5) | 349 (349–350) | 12.2 (12.1–12.4) | 421 (421–424) | 97.6 (97.1–97.6) | 98.4 (98.1–98.5) | 10.5 (10.4–10.6) | 27.2 (27.2–27.3) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.6 (38.3–38.9) | 890 (883–897) | 1.20 (1.20–1.21) | 972 (969–979) | 37.9 (37.6–38.0) | 38.7 (38.3–39.0) | 6.44 (6.41–6.46) | 14.0 (13.9–14.1) | 5 |  |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.9 (38.4–38.9) | 884 (884–896) | 1.10 (1.10–1.10) | 982 (982–984) | 37.5 (37.4–37.5) | 38.9 (38.4–38.9) | 6.75 (6.70–6.84) | 23.1 (22.8–28.8) | 5 | IQR/median > 10%: memAnonPeakMiB |
