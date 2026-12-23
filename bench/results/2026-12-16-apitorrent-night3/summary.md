# night3: summary

Commit 59478eb84f5431134ee501a4ef4306b73b2e66be, seed `night3-2026-12-16T15:09:52.522Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.056 ms
- Link P2: iperf3 21 Mbit/s down, 184 Mbit/s up, ping 40.054 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.16 (0.16–0.17) | 0.16 (0.16–0.17) | 0.07 (0.06–0.10) | 0.27 (0.26–0.36) | 0.08 (0.08–0.09) | 5.30 (5.30–5.30) | 57.0 (57.0–57.1) | 7 | IQR/median > 10%: stopS, listP50Ms, idleCpuPct |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.30 (0.28–0.30) | 0.29 (0.27–0.29) | 1.24 (1.21–1.44) | 0.35 (0.34–0.36) | 0.28 (0.28–0.31) | 106 (105–107) | 128 (128–128) | 7 | IQR/median > 10%: listP50Ms, idleCpuPct |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.68 (2.67–2.85) | 1.70 (1.70–1.80) | 2.08 (2.07–2.22) | 1.69 (1.69–1.79) | 3.10 (2.94–3.25) | 1.99 (1.81–2.68) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.74 (2.72–2.87) | 1.73 (1.72–1.86) | 2.17 (2.12–2.32) | 1.73 (1.71–1.87) | 3.19 (2.98–3.57) | 2.54 (1.98–2.68) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 257 (253–267) | 16.7 (16.1–17.0) | 0.70 (0.70–0.76) | 16.7 (16.0–17.5) | 256 (252–266) | 257 (253–267) | 6.03 (6.00–6.13) | 11.4 (11.1–12.1) | 7 |  |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 271 (267–275) | 15.8 (15.6–16.1) | 9.02 (8.96–9.36) | 16.8 (16.4–17.2) | 271 (266–274) | 271 (267–275) | 5.99 (5.97–6.20) | 10.9 (10.4–11.3) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 171 (167–176) | 25.1 (24.4–25.7) | 2.31 (0.86–2.56) | 25.4 (25.2–26.5) | 170 (166–175) | 171 (167–176) | 10.8 (10.7–11.0) | 12.5 (11.9–13.0) | 7 | IQR/median > 10%: startS |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 189 (181–193) | 22.7 (22.2–23.8) | 11.1 (10.3–11.5) | 24.9 (24.2–26.2) | 189 (180–192) | 189 (181–193) | 11.2 (11.1–11.6) | 12.3 (11.5–12.6) | 7 | IQR/median > 10%: startS |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 0.80 | 1.31 | 0.58 | 0.69 |
