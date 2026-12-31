# night3: summary

Commit 466234a26613f8aaf37a549e18340cb8e3156614, seed `night3-2026-12-31T08:30:08.156Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.064 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.20 (0.20–0.21) | 0.20 (0.20–0.21) | 0.07 (0.07–0.08) | 0.25 (0.24–0.28) | 0.02 (0.02–0.02) | 9.37 (9.32–10.4) | 10.1 (9.99–10.1) | 7 | IQR/median > 10%: stopS, idleCpuPct, idleAnonMiB |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.32 (0.31–0.33) | 0.32 (0.31–0.32) | 1.24 (1.15–1.26) | 0.33 (0.32–0.34) | 0.22 (0.22–0.23) | 47.1 (46.1–47.3) | 66.6 (66.5–66.8) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 1000 | 1.09 | 1.09 | 0.67 | 0.37 |
