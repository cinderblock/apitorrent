# night4: summary

Commit df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70, seed `night4-2026-12-21T18:10:42.786Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 945 Mbit/s down, 956 Mbit/s up, ping 20.142 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 1.33 (1.27–1.49) | 1.27 (1.20–1.41) | 31.7 (26.3–36.5) | 1.66 (1.43–6.82) | 5.40 (5.32–5.80) | 449 (433–541) | 617 (616–628) | 7 | IQR/median > 10%: apiReadyS, allReadyS, stopS, listP50Ms, idleAnonMiB |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| apitorrent | 10000 | 25.5 | 25.6 | 20.4 | 1.35 |
