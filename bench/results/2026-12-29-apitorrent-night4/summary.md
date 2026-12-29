# night4: summary

Commit 3e2d8aa192a077f04187328789915462e1d5f9ff, seed `night4-2026-12-29T13:46:29.020Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 951 Mbit/s down, 956 Mbit/s up, ping 20.066 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 1.37 (1.36–1.38) | 1.34 (1.33–1.35) | 15.0 (14.4–15.2) | 1.02 (0.96–1.03) | 2.29 (2.27–2.33) | 285 (281–286) | 613 (610–613) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 13.5 | 13.6 | 11.3 | 1.18 |
