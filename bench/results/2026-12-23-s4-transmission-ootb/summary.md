# night2: summary

Commit b98f5688bfc2e09e75c9602a95eedba72e1c961b, seed `night2-2026-12-23T12:05:29.053Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.072 ms

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | seederStatusMaxMs | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Transmission | 121 (117–125) | 569 (550–588) | 7.12 (7.11–7.31) | 670 (647–709) | 11.6 (11.6–12.2) | 589 (487–655) | 1.00 (1.00–1.00) | 26898 (20482–27466) | 5 | same stack as a reference; IQR/median > 10%: memAnonPeakMiB |
