# night3: summary

Commit 5582d3a50d0e2052105b3fed6978da0591a442ed, seed `night3-2027-01-01T09:22:48.320Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 943 Mbit/s down, 956 Mbit/s up, ping 20.061 ms
- Link P2: iperf3 27 Mbit/s down, 118 Mbit/s up, ping 40.061 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.20 (0.20–0.21) | 0.20 (0.20–0.21) | 0.07 (0.07–0.07) | 0.25 (0.24–0.30) | 0.02 (0.02–0.02) | 9.40 (9.35–9.41) | 10.0 (10.0–10.1) | 7 | IQR/median > 10%: stopS |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.33 (0.32–0.34) | 0.32 (0.32–0.33) | 1.22 (1.16–1.24) | 0.31 (0.29–0.34) | 0.23 (0.22–0.23) | 46.0 (45.2–47.7) | 67.6 (65.3–67.7) | 7 | IQR/median > 10%: stopS |

## S6-1core/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu1

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.71 (2.69–2.74) | 1.69 (1.69–1.70) | 2.11 (2.10–2.12) | 1.69 (1.69–1.70) | 3.31 (2.90–3.41) | 1.98 (1.98–2.64) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 2.72 (2.69–2.76) | 1.69 (1.69–1.71) | 2.12 (2.10–2.17) | 1.69 (1.69–1.71) | 2.85 (2.85–3.40) | 2.49 (1.99–2.57) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldApiS, warmApiS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 257 (251–266) | 16.7 (16.2–17.1) | 0.91 (0.80–1.40) | 16.5 (16.5–17.4) | 256 (250–265) | 257 (251–266) | 6.05 (5.97–6.06) | 24.1 (24.1–24.2) | 7 | IQR/median > 10%: startS |

## S7/equalized/tcp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 275 (259–282) | 15.6 (15.2–16.6) | 8.91 (8.86–9.51) | 16.6 (15.8–17.4) | 274 (259–281) | 275 (259–282) | 6.06 (6.01–6.11) | 23.9 (23.9–24.5) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 174 (166–175) | 24.7 (24.5–25.9) | 0.80 (0.80–0.86) | 25.8 (25.2–27.0) | 173 (165–174) | 174 (166–175) | 8.36 (8.29–8.52) | 26.0 (25.4–26.4) | 7 |  |

## S7/equalized/utp/enc-off/single-512m/P2/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 193 (187–195) | 22.2 (22.1–23.0) | 11.6 (11.6–11.9) | 25.2 (24.5–25.8) | 192 (187–193) | 193 (187–195) | 8.88 (8.80–9.01) | 24.8 (24.5–24.9) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 1.05 | 1.30 | 0.69 | 0.31 |
