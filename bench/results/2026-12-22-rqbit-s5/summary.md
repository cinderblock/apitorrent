# night3: summary

Commit 26b0e17fcf7c66d54632cc210b6fc1da2598a724, seed `night3-2026-12-22T19:15:27.960Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 948 Mbit/s down, 956 Mbit/s up, ping 20.061 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 0.08 (0.08–0.08) | 0.08 (0.08–0.08) | 0.04 (0.04–0.04) | 0.24 (0.23–0.27) | 0.01 (0.01–0.01) | 2.86 (2.85–2.86) | 5.61 (5.60–5.93) | 7 | IQR/median > 10%: stopS, listP50Ms |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 0.63 (0.63–0.66) | 0.63 (0.63–0.66) | 1.70 (1.61–1.75) | 0.23 (0.22–0.24) | 1.68 (1.64–1.70) | 57.4 (56.2–57.4) | 690 (686–732) | 7 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| rqbit | 1000 | 0.65 | 0.65 | 0.79 | 0.26 |
