# night4: summary

Commit a99d5ffbbbd13a18d56cc96c748808a0f24f4c8e, seed `night4-2026-12-13T12:01:49.750Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 949 Mbit/s down, 956 Mbit/s up, ping 20.08 ms

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client |  | rounds | notes |
|---||---:|---|
| qBittorrent (libtorrent 1.2) |  | 0 | same stack as a reference |

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client |  | rounds | notes |
|---||---:|---|
| Deluge |  | 0 |  |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| Deluge | 10000 | 14.7 | 14.8 | 18.3 | 5.91 |
