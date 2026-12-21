# night4: summary

Commit 52d87c4591c8989bf0287587588b5e0a9893103a, seed `night4-2026-12-14T14:43:03.005Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.09 ms

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 38.5 (38.2–39.0) | 893 (882–899) | 1.50 (1.41–1.50) | 984 (975–984) | 37.6 (37.5–37.9) | 39.3 (39.0–39.5) | 6.73 (6.73–6.76) | 3229 (3229–3230) | 5 | same stack as a reference |

## S1/equalized/tcp/enc-off/single-4g/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 49.0 (47.5–50.3) | 701 (684–723) | 9.31 (9.21–9.41) | 919 (896–965) | 48.5 (46.3–48.7) | 50.2 (47.7–50.6) | 6.92 (6.71–6.94) | 3216 (3215–3216) | 5 |  |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 72.9 (72.6–73.9) | 941 (929–946) | 1.00 (1.00–1.01) | 1000 (1000–1000) | 0.51 (0.50–0.52) | 1038 (1038–1038) | 1.00 (1.00–1.00) | 2.60 (2.20–3.12) | 5 | same stack as a reference |

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 1.30 (1.26–1.33) | 1.28 (1.23–1.30) | 11.6 (11.4–12.8) | 0.94 (0.89–1.01) | 7.53 (7.26–7.59) | 892 (891–893) | 3829 (3754–3864) | 7 | IQR/median > 10%: stopS, listP50Ms |
| Deluge | 8.91 (8.74–9.71) | 2.38 (2.30–2.41) | 203 (193–293) | 4.34 (4.19–5.74) | 1.35 (1.29–1.37) | 511 (505–511) | 339 (338–340) | 7 | IQR/median > 10%: allReadyS, stopS, listP50Ms |
| qBittorrent | 3.27 (3.22–3.48) | 2.55 (2.47–2.71) | 600 (595–638) | 182 (181–186) | 0.82 (0.82–0.83) | 536 (525–536) | 422 (418–424) | 7 |  |
| rqbit | 25.0 (22.9–31.2) | 24.9 (22.9–31.1) | 6.82 (5.47–11.4) | 0.65 (0.47–0.70) | 19.2 (19.1–20.1) | 432 (431–432) | 3071 (3070–3088) | 7 | IQR/median > 10%: apiReadyS, allReadyS, stopS, listP50Ms |
| rTorrent | 14.3 (14.3–15.3) | 12.1 (12.1–13.1) | 88.6 (85.9–117) | 21.5 (21.2–22.4) | 67.9 (67.6–68.2) | 268 (268–282) | 147 (132–157) | 7 | IQR/median > 10%: listP50Ms, idleWakeupsPerS |
| Transmission | 2.09 (2.07–2.20) | 2.06 (2.03–2.16) | 30.6 (29.9–35.8) | 6.30 (3.81–6.52) | 0.84 (0.83–0.85) | 135 (135–135) | 61.2 (60.9–62.2) | 7 | IQR/median > 10%: stopS, listP50Ms |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 2.77 (2.47–2.87) | 2.23 (2.05–2.74) | 2.51 (2.31–2.66) | 2.16 (2.04–2.20) | 3.43 (3.33–3.48) | 3.00 (2.96–3.01) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldS, warmS, coldCpuS |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 195 | 195 | 252 | 4.86 |
| Deluge | 10000 | 15.4 | 15.5 | 19.1 | 5.42 |
| qBittorrent | 10000 | 2.85 | 10004 | 2437 | 52.3 |
| rqbit | 10000 | 22.5 | 22.5 | 24.3 | 0.47 |
| rTorrent | 10000 | 25.0 | 46.2 | 59.9 | 21.4 |
| Transmission | 10000 | 6.25 | 6.28 | 2.90 | 1.24 |
