# night4: summary

Commit 1d07d280df80a0df8a7bbc4b1b0d5d922da306be, seed `night4-2026-12-15T17:44:46.673Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.091 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 1.18 (1.18–1.26) | 1.15 (1.15–1.22) | 14.3 (14.0–15.1) | 0.75 (0.69–0.80) | 2.07 (1.96–2.08) | 898 (895–900) | 507 (506–508) | 7 | IQR/median > 10%: stopS |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 12.0 | 12.0 | 9.49 | 5.53 |
