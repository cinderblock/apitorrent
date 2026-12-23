# night3: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night3-2026-12-22T15:28:33.046Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 948 Mbit/s down, 956 Mbit/s up, ping 20.056 ms
- Link P2: iperf3 25 Mbit/s down, 92 Mbit/s up, ping 40.06 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.20 (0.20–0.20) | 0.20 (0.20–0.20) | 0.07 (0.07–0.07) | 0.28 (0.26–0.30) | 0.09 (0.08–0.09) | 14.5 (14.5–15.4) | 59.3 (59.3–59.4) | 7 | IQR/median > 10%: stopS |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.31 (0.30–0.32) | 0.30 (0.29–0.31) | 1.41 (1.39–1.53) | 0.29 (0.28–0.29) | 0.31 (0.31–0.32) | 52.8 (52.3–54.0) | 147 (146–147) | 7 |  |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.70 (2.69–2.72) | 1.69 (1.68–1.69) | 2.10 (2.09–2.11) | 1.68 (1.68–1.69) | 3.30 (3.03–3.31) | 1.98 (1.93–2.01) | 100 (100–100) | 0.00 (0.00–0.00) | 7 |  |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.72 (2.71–2.77) | 1.69 (1.69–1.70) | 2.16 (2.12–2.17) | 1.70 (1.69–1.71) | 3.20 (3.15–3.43) | 1.98 (1.93–1.99) | 100 (100–100) | 0.00 (0.00–0.00) | 7 |  |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 259 (255–262) | 16.6 (16.4–16.9) | 0.70 (0.70–0.80) | 16.4 (16.3–17.1) | 258 (254–261) | 259 (255–262) | 6.11 (5.99–6.22) | 23.0 (22.6–23.2) | 7 | IQR/median > 10%: startS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 270 (262–280) | 15.9 (15.3–16.4) | 9.31 (9.31–9.91) | 16.6 (16.0–16.9) | 269 (261–280) | 270 (262–280) | 6.18 (6.12–6.24) | 22.5 (21.9–22.6) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 170 (167–177) | 25.3 (24.2–25.7) | 1.10 (1.01–1.95) | 26.6 (25.0–27.3) | 169 (167–177) | 170 (167–177) | 10.9 (10.8–10.9) | 24.1 (24.0–24.4) | 7 | IQR/median > 10%: startS |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 186 (182–191) | 23.0 (22.5–23.6) | 11.6 (11.6–12.0) | 25.9 (25.6–26.5) | 186 (181–190) | 186 (182–191) | 11.2 (11.2–11.3) | 23.2 (23.1–23.5) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 0.82 | 1.58 | 0.62 | 0.36 |
