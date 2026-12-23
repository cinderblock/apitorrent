# night4: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night4-2026-12-22T19:50:47.253Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.084 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 21.5 (21.5–21.5) | 21.5 (21.5–21.5) | 20.5 (20.5–20.5) | 0.57 (0.57–0.57) | 16.2 (16.2–16.2) | 501 (501–501) | 3114 (3114–3114) | 1 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| rqbit | 10000 | 19.4 | 19.4 | 21.9 | 0.49 |
