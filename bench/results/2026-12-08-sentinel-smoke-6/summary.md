# smoke: summary

Commit 864f0b2d94d01e76e13d38cacb52de45259cc87a, seed `smoke-2026-12-08T12:45:34.447Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 948 Mbit/s down, 956 Mbit/s up, ping 20.077 ms

## smoke-seed/equalized/default/enc-off/seed-4x256m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 32.7 (32.7–32.7) | 526 (526–526) | 0.50 (0.50–0.50) | 431 (431–431) | 10.5 (10.5–10.5) | 1116 (1116–1116) | 1.00 (1.00–1.00) | 1 | tainted rounds 1 |

## smoke-utp/equalized/utp/enc-off/single-256m/P1/tmpfs/peers-transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 18.8 (18.8–18.8) | 114 (114–114) | 10.1 (10.1–10.1) | 330 (330–330) | 18.1 (18.1–18.1) | 10.1 (10.1–10.1) | 1 |  |
