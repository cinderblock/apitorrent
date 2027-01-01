# night4: summary

Commit 5582d3a50d0e2052105b3fed6978da0591a442ed, seed `night4-2027-01-01T12:22:47.874Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 947 Mbit/s down, 956 Mbit/s up, ping 20.061 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.84 (0.84–0.86) | 0.81 (0.80–0.83) | 10.2 (9.99–13.9) | 0.93 (0.87–0.96) | 1.70 (1.66–1.74) | 283 (283–285) | 377 (375–380) | 7 | IQR/median > 10%: listP50Ms |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 13.5 | 13.6 | 10.9 | 1.09 |
