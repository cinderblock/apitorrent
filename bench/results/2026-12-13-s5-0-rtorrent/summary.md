# night3: summary

Commit fb7fd39ea6d5ab93f83d640a9b0e8395a8cc5897, seed `night3-2026-12-13T16:56:40.399Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.075 ms

## S5-0/equalized/default/enc-off/none/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| rTorrent | 0.06 (0.06–0.07) | 0.06 (0.06–0.07) | 0.14 (0.14–0.14) | 0.28 (0.28–0.31) | 0.01 (0.01–0.01) | 2.40 (2.40–2.40) | 2.38 (2.38–2.38) | 7 | IQR/median > 10%: apiReadyS, allReadyS, stopS |
