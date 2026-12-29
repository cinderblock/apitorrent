# night3: summary

Commit 3e2d8aa192a077f04187328789915462e1d5f9ff, seed `night3-2026-12-29T11:02:25.595Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.064 ms
- Link P2: iperf3 21 Mbit/s down, 46 Mbit/s up, ping 40.063 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.24 (0.24–0.24) | 0.24 (0.24–0.24) | 0.07 (0.07–0.07) | 0.25 (0.24–0.28) | 0.09 (0.09–0.09) | 9.66 (9.63–9.69) | 59.9 (59.8–59.9) | 7 | IQR/median > 10%: stopS |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.39 (0.37–0.40) | 0.38 (0.37–0.39) | 1.26 (1.25–1.29) | 0.31 (0.31–0.35) | 0.35 (0.35–0.36) | 43.5 (43.4–43.6) | 147 (146–148) | 7 | IQR/median > 10%: stopS |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.69 (2.66–2.70) | 1.71 (1.71–1.72) | 2.10 (2.09–2.10) | 1.71 (1.70–1.71) | 3.61 (3.28–3.69) | 1.98 (1.98–1.99) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.69 (2.68–2.70) | 1.69 (1.69–1.71) | 2.12 (2.12–2.12) | 1.70 (1.69–1.71) | 3.30 (2.93–3.56) | 1.99 (1.98–2.24) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 260 (253–264) | 16.5 (16.3–16.9) | 0.70 (0.70–0.76) | 16.7 (16.6–17.3) | 259 (252–263) | 260 (253–264) | 6.36 (6.33–6.38) | 24.8 (24.3–25.1) | 7 |  |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 272 (271–277) | 15.8 (15.5–15.8) | 9.01 (8.91–9.07) | 16.4 (16.3–16.8) | 271 (270–276) | 272 (271–277) | 6.41 (6.39–6.43) | 23.6 (23.4–24.1) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 173 (173–174) | 24.8 (24.7–24.9) | 1.01 (0.96–1.41) | 25.9 (25.4–26.2) | 172 (171–173) | 173 (173–174) | 8.65 (8.59–8.69) | 25.5 (25.4–26.1) | 7 | IQR/median > 10%: startS |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 192 (189–197) | 22.4 (21.9–22.7) | 11.4 (11.2–11.7) | 24.1 (24.0–24.8) | 191 (188–196) | 192 (189–197) | 9.14 (9.11–9.24) | 25.3 (24.8–25.7) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 1.06 | 1.32 | 0.70 | 0.35 |
