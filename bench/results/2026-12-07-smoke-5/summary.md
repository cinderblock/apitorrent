# smoke: summary

Commit b0a3e18093c8c58ae2906809c171591e2dc56d31, seed `smoke-2026-12-08T07:23:52.075Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 943 Mbit/s down, 956 Mbit/s up, ping 20.071 ms

## smoke-dl/equalized/tcp/enc-off/single-256m/P1/ext4/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 12.1 (12.1–12.1) | 177 (177–177) | 8.31 (8.31–8.31) | 899 (899–899) | 10.7 (10.7–10.7) | 12.5 (12.5–12.5) | 8.26 (8.26–8.26) | 534 (534–534) | 1 | tainted rounds 1 |

## smoke-recheck/equalized/default/enc-off/single-512m/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.34 (0.34–0.34) | 0.23 (0.23–0.23) | 0.25 (0.25–0.25) | 0.22 (0.22–0.22) | 0.01 (0.01–0.01) | 0.01 (0.01–0.01) | 100 (100–100) | 0.00 (0.00–0.00) | 1 |  |
| qBittorrent | 0.86 (0.86–0.86) | 1.21 (1.21–1.21) | 0.25 (0.25–0.25) | 0.25 (0.25–0.25) | 1.64 (1.64–1.64) | 0.01 (0.01–0.01) | 0.00 (0.00–0.00) | 100 (100–100) | 1 |  |
