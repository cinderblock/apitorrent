# night4: summary

Commit 59478eb84f5431134ee501a4ef4306b73b2e66be, seed `night4-2026-12-16T17:52:20.732Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 918 Mbit/s down, 956 Mbit/s up, ping 20.09 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 1.30 (1.28–1.32) | 1.26 (1.24–1.28) | 16.6 (16.5–16.8) | 1.02 (0.94–1.08) | 2.25 (2.18–2.38) | 906 (903–908) | 506 (503–507) | 7 | IQR/median > 10%: stopS |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 14.5 | 14.6 | 10.4 | 5.12 |
