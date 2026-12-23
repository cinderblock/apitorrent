# night1: summary

Commit 59478eb84f5431134ee501a4ef4306b73b2e66be, seed `night1-2026-12-16T12:07:26.870Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.056 ms
- Link P3: iperf3 34302 Mbit/s down, 35091 Mbit/s up, ping 0.017 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.3 (39.1–40.9) | 875 (841–878) | 1.10 (1.10–1.10) | 961 (957–970) | 38.2 (38.0–38.5) | 39.3 (39.2–40.9) | 4.78 (4.75–4.82) | 11.7 (11.7–11.8) | 5 |  |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.79–2.79) | 12331 (12330–12336) | 0.20 (0.20–0.20) | 16930 (16905–17025) | 2.30 (2.20–2.40) | 1.30 (1.28–1.32) | 5 |  |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 41.1 (40.1–41.1) | 836 (836–857) | 1.20 (1.20–1.21) | 908 (903–944) | 39.9 (39.8–40.0) | 41.1 (40.1–41.1) | 10.8 (10.8–10.8) | 34.3 (31.0–128) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.1 (39.1–39.1) | 879 (879–879) | 1.11 (1.11–1.11) | 973 (966–978) | 37.9 (37.8–38.1) | 39.1 (39.1–39.2) | 5.06 (5.03–5.07) | 20.9 (20.6–21.0) | 5 |  |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 49.1 (47.1–50.1) | 699 (685–729) | 9.42 (9.31–9.42) | 938 (938–983) | 48.1 (45.7–48.1) | 49.2 (47.2–50.2) | 5.01 (5.00–5.01) | 20.6 (20.3–20.8) | 5 |  |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 43.1 (42.1–43.1) | 797 (797–816) | 1.11 (1.11–1.21) | 851 (850–876) | 41.9 (40.7–42.2) | 43.1 (42.2–43.2) | 9.60 (9.56–9.76) | 32.9 (29.2–32.9) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.2 (98.2–99.2) | 350 (346–350) | 12.0 (12.0–12.0) | 425 (425–425) | 96.6 (96.6–96.7) | 98.2 (98.2–99.2) | 9.02 (9.00–9.03) | 26.8 (25.2–27.2) | 5 |  |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 41.1 (39.1–44.1) | 836 (779–879) | 1.21 (1.20–1.21) | 901 (834–988) | 39.9 (38.4–42.4) | 41.1 (39.1–44.2) | 10.8 (10.7–10.8) | 30.5 (29.3–32.1) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: clientS, durableS, goodputMbit, steadyMbit |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.2 (98.0–98.2) | 350 (350–351) | 12.0 (11.9–12.0) | 424 (424–424) | 96.7 (96.7–96.7) | 98.2 (98.0–98.2) | 10.3 (10.3–10.3) | 25.3 (25.3–26.0) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.5 (38.5–38.9) | 893 (883–893) | 1.20 (1.20–1.21) | 973 (973–974) | 37.9 (37.9–37.9) | 38.5 (38.5–38.9) | 6.31 (6.29–6.37) | 11.6 (10.3–11.8) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.1 (38.1–38.1) | 902 (902–902) | 1.10 (1.10–1.11) | 983 (983–983) | 37.5 (37.5–37.5) | 38.1 (38.1–38.1) | 6.61 (6.60–6.62) | 21.0 (20.9–22.8) | 5 |  |
