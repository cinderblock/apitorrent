# night4: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night4-2026-12-21T19:20:54.455Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 919 Mbit/s down, 956 Mbit/s up, ping 20.181 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 99.3 (99.3–99.3) | 99.2 (99.2–99.2) | 48.9 (48.9–48.9) | 1.19 (1.19–1.19) | 42.3 (42.3–42.3) | 475 (475–475) | 3402 (3402–3402) | 1 | failed rounds 2 |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| rqbit | 10000 | 88.7 | 88.7 | 115 | 1.22 |
