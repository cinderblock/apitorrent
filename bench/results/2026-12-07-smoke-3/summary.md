# smoke: summary

Commit 3b9bdfa5d2467cb8757202de641ff3bb07bd1e0d, seed `smoke-2026-12-08T06:12:50.839Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 918 Mbit/s down, 955 Mbit/s up, ping 20.115 ms

## smoke-dl/equalized/tcp/enc-off/single-256m/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 3.58 (3.58–3.58) | 600 (600–600) | 0.30 (0.30–0.30) | 881 (881–881) | 3.20 (3.20–3.20) | 3.61 (3.61–3.61) | 5.29 (5.29–5.29) | 279 (279–279) | 1 |  |
| rqbit | 3.51 (3.51–3.51) | 612 (612–612) | 0.30 (0.30–0.30) | 722 (722–722) | 3.41 (3.41–3.41) | 3.70 (3.70–3.70) | 7.26 (7.26–7.26) | 272 (272–272) | 1 | tainted rounds 1 |
| rTorrent | 4.27 (4.27–4.27) | 503 (503–503) | 1.11 (1.11–1.11) | 743 (743–743) | 4.02 (4.02–4.02) | 4.44 (4.44–4.44) | 5.09 (5.09–5.09) | 271 (271–271) | 1 | tainted rounds 1 |
| Transmission | 16.3 (16.3–16.3) | 132 (132–132) | 11.1 (11.1–11.1) | 476 (476–476) | 16.1 (16.1–16.1) | 16.5 (16.5–16.5) | 5.26 (5.26–5.26) | 274 (274–274) | 1 | tainted rounds 1 |

## smoke-dl/equalized/tcp/enc-off/single-256m/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Deluge | 10.6 (10.6–10.6) | 203 (203–203) | 8.02 (8.02–8.02) | 891 (891–891) | 10.5 (10.5–10.5) | 10.8 (10.8–10.8) | 9.11 (9.11–9.11) | 309 (309–309) | 1 | tainted rounds 1 |
| qBittorrent | 12.1 (12.1–12.1) | 177 (177–177) | 8.21 (8.21–8.21) | 1000 (1000–1000) | 10.6 (10.6–10.6) | 12.4 (12.4–12.4) | 5.53 (5.53–5.53) | 281 (281–281) | 1 | tainted rounds 1 |
| qBittorrent (libtorrent 1.2) | – | – | – | – | – | – | – | – | 0 |  |

## smoke-loaded/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.31 (0.31–0.31) | 0.30 (0.30–0.30) | 0.99 (0.99–0.99) | 0.33 (0.33–0.33) | 0.78 (0.78–0.78) | 102 (102–102) | 413 (413–413) | 1 |  |
| qBittorrent | 0.61 (0.61–0.61) | 0.55 (0.55–0.55) | 56.7 (56.7–56.7) | 18.3 (18.3–18.3) | 0.65 (0.65–0.65) | 59.2 (59.2–59.2) | 345 (345–345) | 1 | tainted rounds 1 |

## smoke-recheck/equalized/default/enc-off/single-512m/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.24 (0.24–0.24) | 0.25 (0.25–0.25) | 0.23 (0.23–0.23) | 0.23 (0.23–0.23) | 0.01 (0.01–0.01) | 0.02 (0.02–0.02) | 104 (104–104) | 0.00 (0.00–0.00) | 1 |  |
| qBittorrent | 0.86 (0.86–0.86) | 1.26 (1.26–1.26) | 0.25 (0.25–0.25) | 0.29 (0.29–0.29) | 1.64 (1.64–1.64) | 0.01 (0.01–0.01) | 4.55 (4.55–4.55) | 100 (100–100) | 1 |  |

## smoke-seed/equalized/default/enc-off/seed-4x256m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 331 (331–331) | 52.0 (52.0–52.0) | 0.50 (0.50–0.50) | 0.00 (0.00–0.00) | 11.7 (11.7–11.7) | 1119 (1119–1119) | 1.00 (1.00–1.00) | 1 | tainted rounds 1 |
| qBittorrent | 32.1 (32.1–32.1) | 535 (535–535) | 1.00 (1.00–1.00) | 435 (435–435) | 10.5 (10.5–10.5) | 1048 (1048–1048) | 1.00 (1.00–1.00) | 1 | same stack as a reference; tainted rounds 1 |

## smoke-utp/equalized/utp/enc-off/single-256m/P1/tmpfs/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 18.8 (18.8–18.8) | 114 (114–114) | 10.1 (10.1–10.1) | 327 (327–327) | 18.1 (18.1–18.1) | 10.00 (10.00–10.00) | 1 | tainted rounds 1 |
| qBittorrent | 22.2 (22.2–22.2) | 96.9 (96.9–96.9) | 10.1 (10.1–10.1) | 227 (227–227) | 20.9 (20.9–20.9) | 8.86 (8.86–8.86) | 1 | tainted rounds 1 |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 44.4 | 44.4 | 6.44 | 3.32 |
| qBittorrent | 1000 | 0.32 | 1000 | 176 | 18.8 |
