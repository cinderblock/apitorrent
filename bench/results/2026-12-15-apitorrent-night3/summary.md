# night3: summary

Commit 1d07d280df80a0df8a7bbc4b1b0d5d922da306be, seed `night3-2026-12-15T15:02:55.444Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 948 Mbit/s down, 956 Mbit/s up, ping 20.09 ms
- Link P2: iperf3 19 Mbit/s down, 187 Mbit/s up, ping 40.079 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.17 (0.16–0.17) | 0.17 (0.16–0.17) | 0.07 (0.06–0.08) | 0.25 (0.23–0.27) | 0.09 (0.08–0.09) | 5.29 (5.29–5.31) | 57.1 (57.1–57.2) | 7 | IQR/median > 10%: stopS, listP50Ms, idleCpuPct |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.29 (0.28–0.29) | 0.28 (0.28–0.29) | 1.24 (1.20–1.34) | 0.29 (0.28–0.32) | 0.29 (0.29–0.29) | 106 (105–106) | 128 (128–129) | 7 | IQR/median > 10%: stopS, listP50Ms |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.79 (2.75–2.80) | 1.78 (1.76–1.85) | 2.20 (2.14–2.22) | 1.77 (1.74–1.84) | 3.41 (3.01–3.41) | 2.51 (1.98–2.72) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.87 (2.78–2.93) | 1.81 (1.79–1.82) | 2.28 (2.18–2.30) | 1.81 (1.79–1.82) | 3.59 (3.36–3.62) | 1.99 (1.99–2.00) | 100 (100–100) | 0.00 (0.00–0.00) | 7 |  |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 257 (256–262) | 16.7 (16.4–16.8) | 0.80 (0.70–1.41) | 17.0 (16.6–17.4) | 257 (255–261) | 258 (256–262) | 6.11 (6.00–6.23) | 11.3 (11.1–11.8) | 7 | IQR/median > 10%: startS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 273 (268–274) | 15.7 (15.7–16.0) | 9.02 (8.86–9.11) | 16.9 (16.7–17.1) | 273 (267–273) | 273 (268–274) | 6.18 (6.16–6.24) | 10.9 (10.6–11.5) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 172 (170–176) | 25.0 (24.4–25.3) | 0.91 (0.90–1.01) | 25.9 (25.5–26.4) | 171 (169–175) | 172 (170–176) | 10.8 (10.6–10.8) | 12.7 (12.4–12.8) | 7 | IQR/median > 10%: startS |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 186 (180–191) | 23.1 (22.6–23.9) | 11.3 (11.1–11.6) | 25.5 (25.2–26.8) | 185 (179–190) | 186 (180–191) | 11.2 (10.9–11.2) | 12.4 (12.1–13.0) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 0.82 | 1.33 | 0.60 | 0.68 |
