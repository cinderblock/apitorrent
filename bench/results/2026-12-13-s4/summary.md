# night2: summary

Commit fb7fd39ea6d5ab93f83d640a9b0e8395a8cc5897, seed `night2-2026-12-13T14:19:16.022Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 950 Mbit/s down, 956 Mbit/s up, ping 20.082 ms

## S4/equalized/tcp/enc-off/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.6 (72.6–73.2) | 946 (938–946) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.62 (0.61–0.62) | 40.6 (40.5–40.9) | 1.00 (1.00–1.00) | 5 |  |
| Deluge | 73.2 (72.7–73.3) | 938 (937–945) | 1.01 (1.01–1.01) | 1000 (1000–1000) | 1.53 (1.48–1.59) | 52.9 (52.9–53.0) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| qBittorrent | 74.5 (72.5–74.5) | 922 (921–947) | 1.10 (1.10–1.11) | 1000 (1000–1000) | 1.42 (1.39–1.45) | 21.1 (20.6–21.3) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| rqbit | 77.5 (76.1–78.0) | 885 (880–902) | 1.10 (1.01–1.11) | 1000 (1000–1000) | 1.11 (1.11–1.14) | 9.23 (9.13–9.34) | 1.00 (1.00–1.00) | 5 |  |
| rTorrent | 73.2 (72.6–73.7) | 938 (932–945) | 1.10 (1.10–1.11) | 1000 (1000–1000) | 0.48 (0.47–0.48) | 4.89 (4.82–5.00) | 1.00 (1.00–1.00) | 5 |  |
| Transmission | 77.5 (77.5–77.7) | 885 (884–885) | 5.81 (5.70–5.81) | 1000 (1000–1000) | 1.05 (1.02–1.08) | 737 (721–744) | 1.00 (1.00–1.00) | 5 | same stack as a reference |

## S4/equalized/tcp/enc-off/seed-3x341m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 72.5 (72.5–73.6) | 947 (933–947) | 1.20 (1.10–1.30) | 1000 (1000–1000) | 0.61 (0.61–0.61) | 5 | IQR/median > 10%: startS |
| Deluge | 74.5 (73.5–74.6) | 921 (920–934) | 1.10 (1.00–1.10) | 1000 (1000–1000) | 1.50 (1.48–1.51) | 5 | same stack as a reference |
| qBittorrent | 73.1 (72.6–73.5) | 939 (934–946) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 1.42 (1.41–1.42) | 5 | same stack as a reference |
| rqbit | 78.0 (78.0–78.4) | 880 (875–880) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 1.25 (1.24–1.26) | 5 |  |
| rTorrent | 73.6 (72.6–76.0) | 933 (903–946) | 1.10 (1.10–1.10) | 1000 (1000–1000) | 0.50 (0.50–0.50) | 5 |  |
| Transmission | 79.7 (79.1–80.7) | 862 (851–868) | 7.21 (7.20–7.21) | 1000 (1000–1000) | 1.09 (1.07–1.13) | 5 | same stack as a reference |

## S4/ootb/default/enc-default/seed-3x341m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 77.6 (77.5–78.1) | 885 (879–886) | 1.40 (1.40–1.61) | 989 (989–997) | 10.5 (10.4–10.5) | 92.1 (92.1–92.2) | 1.00 (1.00–1.00) | 5 | IQR/median > 10%: startS |
| Deluge | 73.6 (73.6–74.1) | 932 (926–933) | 1.01 (1.01–1.10) | 999 (999–999) | 10.2 (10.2–10.2) | 60.7 (60.6–60.8) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| qBittorrent | 79.1 (78.0–79.1) | 868 (868–881) | 1.20 (1.11–1.20) | 997 (997–1000) | 10.4 (10.3–10.4) | 21.1 (21.1–21.2) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| rqbit | 80.4 (80.0–84.0) | 854 (817–858) | 5.01 (4.81–5.01) | 1000 (1000–1000) | 1.12 (1.11–1.14) | 8.91 (8.83–9.01) | 1.00 (1.00–1.00) | 5 |  |
| rTorrent | 76.1 (76.1–76.6) | 902 (896–902) | 4.81 (4.70–4.81) | 1000 (1000–1000) | 0.93 (0.93–0.96) | 5.12 (5.00–5.13) | 1.00 (1.00–1.00) | 5 |  |
| Transmission | 150 (150–150) | 459 (459–459) | 6.41 (6.41–6.41) | 659 (659–659) | 11.4 (11.4–11.4) | 511 (511–511) | 1.00 (1.00–1.00) | 1 | same stack as a reference; failed rounds 2 |
