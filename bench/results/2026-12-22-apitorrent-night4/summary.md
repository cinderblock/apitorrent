# night4: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night4-2026-12-22T18:40:08.373Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 951 Mbit/s down, 956 Mbit/s up, ping 20.08 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 0.97 (0.96–0.97) | 0.93 (0.93–0.94) | 17.8 (16.6–19.0) | 0.91 (0.84–0.91) | 2.12 (2.08–2.13) | 364 (362–365) | 610 (609–611) | 7 | IQR/median > 10%: listP50Ms |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 13.3 | 13.3 | 10.1 | 0.98 |
