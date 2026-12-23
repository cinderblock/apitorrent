# night3: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night3-2026-12-21T15:21:35.127Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.087 ms
- Link P2: iperf3 14 Mbit/s down, 146 Mbit/s up, ping 40.054 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.19 (0.18–0.23) | 0.19 (0.18–0.23) | 0.08 (0.08–0.10) | 0.36 (0.26–0.62) | 0.10 (0.09–0.13) | 6.64 (6.60–7.47) | 59.3 (59.3–59.4) | 7 | IQR/median > 10%: apiReadyS, allReadyS, stopS, listP50Ms, idleCpuPct, idleAnonMiB |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.32 (0.31–0.35) | 0.32 (0.31–0.34) | 1.78 (1.57–2.15) | 0.46 (0.35–0.51) | 0.35 (0.35–0.38) | 73.9 (71.5–74.4) | 147 (147–148) | 7 | IQR/median > 10%: allReadyS, stopS, listP50Ms |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.94 (2.91–3.26) | 1.86 (1.84–2.01) | 2.38 (2.38–2.69) | 1.86 (1.83–2.01) | 3.63 (3.52–3.78) | 1.99 (1.98–2.62) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldS, coldCpuS, warmApiS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 3.13 (2.98–3.45) | 1.90 (1.84–1.97) | 2.45 (2.30–2.63) | 1.91 (1.85–1.98) | 3.81 (3.56–4.16) | 2.01 (2.00–2.80) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldS, coldCpuS, coldApiS, warmApiS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 264 (260–270) | 16.3 (15.9–16.5) | 0.70 (0.70–0.76) | 16.7 (16.3–16.8) | 263 (259–269) | 264 (261–270) | 6.82 (6.52–7.98) | 14.9 (14.3–15.1) | 7 | IQR/median > 10%: cpuSPerGiB |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 280 (276–283) | 15.3 (15.2–15.6) | 9.21 (8.78–9.96) | 16.3 (16.2–16.5) | 279 (275–282) | 280 (276–283) | 6.61 (6.33–9.37) | 14.4 (14.2–14.9) | 7 | IQR/median > 10%: startS, cpuSPerGiB |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 166 (165–170) | 25.8 (25.2–26.1) | 1.01 (0.85–1.66) | 26.6 (26.3–27.3) | 165 (164–170) | 166 (165–171) | 11.7 (11.1–12.8) | 16.1 (16.1–16.5) | 7 | IQR/median > 10%: startS, cpuSPerGiB |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 187 (185–188) | 23.0 (22.8–23.2) | 10.4 (10.2–10.7) | 24.9 (24.7–25.6) | 186 (184–187) | 187 (185–188) | 12.0 (11.8–13.8) | 15.2 (15.1–15.3) | 7 | IQR/median > 10%: cpuSPerGiB |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 0.87 | 1.38 | 0.61 | 0.35 |
