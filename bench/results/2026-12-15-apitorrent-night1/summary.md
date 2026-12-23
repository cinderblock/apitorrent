# night1: summary

Commit 1d07d280df80a0df8a7bbc4b1b0d5d922da306be, seed `night1-2026-12-15T12:21:21.751Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.073 ms
- Link P3: iperf3 34353 Mbit/s down, 34432 Mbit/s up, ping 0.025 ms

## S1-1core/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.2 (39.1–40.1) | 877 (856–878) | 1.10 (1.10–1.11) | 965 (960–969) | 38.4 (38.3–39.6) | 39.2 (39.2–40.2) | 4.85 (4.79–4.93) | 11.6 (10.3–11.7) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1-ceiling/equalized/tcp/enc-off/single-4g/P3/tmpfs/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.78 (2.78–2.79) | 12340 (12335–12373) | 0.20 (0.20–0.20) | 16202 (15844–16544) | 2.40 (2.30–2.50) | 1.32 (1.28–1.32) | 5 |  |

## S1-mem512/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4/mem512m

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 40.1 (40.1–40.4) | 857 (851–857) | 1.20 (1.20–1.20) | 919 (906–963) | 39.9 (39.6–40.0) | 40.1 (40.1–40.4) | 10.9 (10.9–11.0) | 31.0 (28.6–35.2) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 43.1 (40.1–43.1) | 797 (797–856) | 1.10 (1.10–1.11) | 952 (884–964) | 38.3 (38.0–42.1) | 43.2 (40.2–43.2) | 5.17 (5.13–5.18) | 18.5 (17.0–24.8) | 5 | IQR/median > 10%: wireS, memAnonPeakMiB |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 51.1 (49.1–51.1) | 672 (672–699) | 9.51 (9.51–9.51) | 937 (936–938) | 48.1 (48.1–48.2) | 51.2 (49.2–51.2) | 5.11 (5.10–5.15) | 20.0 (18.8–20.2) | 5 |  |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 44.1 (44.1–51.1) | 779 (672–779) | 1.10 (1.10–1.11) | 852 (764–875) | 42.9 (42.9–50.3) | 44.2 (44.1–51.2) | 9.57 (9.51–9.60) | 31.9 (27.8–32.9) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: clientS, wireS, durableS, goodputMbit, steadyMbit, memAnonPeakMiB |

## S1/equalized/utp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.2 (98.2–98.2) | 350 (350–350) | 12.1 (12.0–12.1) | 425 (425–425) | 96.8 (96.7–96.9) | 98.3 (98.2–98.3) | 9.12 (9.11–9.13) | 25.4 (24.9–29.2) | 5 | IQR/median > 10%: memAnonPeakMiB |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 40.1 (38.4–41.1) | 857 (836–896) | 1.20 (1.20–1.20) | 912 (906–989) | 39.8 (37.2–39.8) | 40.1 (38.4–41.2) | 10.9 (10.9–11.0) | 31.5 (30.6–33.1) | 5 | tainted rounds 1,2,3,4,5 |

## S1/ootb/default/enc-default/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 98.2 (98.2–98.2) | 350 (350–350) | 12.1 (12.1–12.1) | 424 (424–424) | 96.9 (96.9–96.9) | 98.3 (98.2–98.3) | 10.3 (10.3–10.4) | 26.4 (25.5–26.6) | 5 |  |

## S8-1core/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu1

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 38.5 (38.4–38.6) | 894 (889–894) | 1.20 (1.11–1.20) | 975 (974–975) | 37.9 (37.9–37.9) | 38.5 (38.5–38.7) | 6.32 (6.23–6.32) | 11.8 (11.6–11.8) | 5 |  |

## S8/equalized/tcp/enc-required/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 39.1 (38.1–39.4) | 879 (873–902) | 1.11 (1.11–1.11) | 983 (976–984) | 37.6 (37.6–37.9) | 39.2 (38.2–39.4) | 6.72 (6.69–6.78) | 21.0 (17.3–24.1) | 5 | IQR/median > 10%: memAnonPeakMiB |
