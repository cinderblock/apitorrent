# night2: summary

Commit 52d87c4591c8989bf0287587588b5e0a9893103a, seed `night2-2026-12-14T21:42:05.439Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 943 Mbit/s down, 956 Mbit/s up, ping 20.104 ms

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Transmission | 170 (165–171) | 403 (401–417) | 4.63 (4.63–11.8) | 621 (611–626) | 14.0 (13.7–14.1) | 721 (659–726) | 1.00 (1.00–1.00) | 21298 (20293–22194) | 5 | same stack as a reference; IQR/median > 10%: startS |
