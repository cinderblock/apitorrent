# night3: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night3-2026-12-21T18:42:48.945Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 942 Mbit/s down, 956 Mbit/s up, ping 20.16 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 0.09 (0.09–0.09) | 0.09 (0.09–0.09) | 0.09 (0.08–0.29) | 0.80 (0.55–7.50) | 0.02 (0.02–0.02) | 2.86 (2.86–2.86) | 5.63 (5.53–5.71) | 7 | IQR/median > 10%: stopS, listP50Ms, idleCpuPct |

## S5-1k/equalized/default/enc-off/loaded-1k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rqbit | 0.89 (0.85–1.06) | 0.88 (0.84–1.05) | 2.96 (2.90–3.93) | 0.63 (0.61–0.73) | 4.23 (4.13–4.26) | 55.4 (54.9–55.6) | 1113 (1097–1119) | 7 | IQR/median > 10%: apiReadyS, allReadyS, stopS, listP50Ms |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| rqbit | 1000 | 1.36 | 1.38 | 1.22 | 0.69 |
