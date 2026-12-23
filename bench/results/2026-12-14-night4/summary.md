# night4: summary

Commit 90dc5bc8439cde4641f2c0099bab558ca35541b1, seed `night4-2026-12-14T13:47:43.403Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.088 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client |  | rounds | notes |
|---||---:|---|
| apitorrent |  | 0 |  |
| rTorrent |  | 0 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| rTorrent | 10000 | 28.9 | 65.0 | 91.8 | 19.7 |
