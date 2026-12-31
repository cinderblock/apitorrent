# night4: summary

Commit 466234a26613f8aaf37a549e18340cb8e3156614, seed `night4-2026-12-31T09:04:54.327Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 945 Mbit/s down, 956 Mbit/s up, ping 20.057 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.86 (0.85–0.87) | 0.82 (0.81–0.84) | 15.5 (10.6–15.7) | 0.94 (0.90–1.00) | 1.72 (1.71–1.76) | 285 (278–291) | 379 (376–384) | 7 | IQR/median > 10%: stopS, listP50Ms |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 13.4 | 13.4 | 11.1 | 1.09 |
