# night4: summary

Commit b98f5688bfc2e09e75c9602a95eedba72e1c961b, seed `night4-2026-12-22T22:41:20.582Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 940 Mbit/s down, 956 Mbit/s up, ping 20.08 ms

## S5-10k/equalized/default/enc-off/loaded-10k/P1/ext4/peers-/cpu4

| client | allReadyS | apiReadyS | listP50Ms | stopS | idleCpuPct | idleAnonMiB | idleWakeupsPerS | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Deluge | 8.22 (8.14–8.37) | 2.18 (2.18–2.21) | 186 (185–187) | 4.11 (4.02–4.17) | 1.19 (1.16–1.21) | 498 (468–504) | 348 (348–349) | 7 |  |
| qBittorrent | 3.18 (3.15–3.23) | 2.46 (2.44–2.51) | 576 (574–579) | 181 (180–181) | 0.76 (0.76–0.78) | 524 (523–534) | 417 (416–421) | 7 |  |
| rqbit | 20.4 (20.0–21.0) | 20.4 (20.0–20.9) | 21.3 (21.1–21.6) | 0.46 (0.46–0.48) | 16.2 (16.0–16.2) | 502 (502–504) | 3087 (3066–3088) | 7 |  |
| rTorrent | 13.8 (13.7–13.9) | 11.6 (11.5–11.7) | 81.2 (80.0–82.6) | 21.1 (20.6–21.4) | 66.2 (66.2–66.3) | 282 (281–282) | 146 (137–158) | 7 | IQR/median > 10%: idleWakeupsPerS |
| Transmission | 1.98 (1.98–2.04) | 1.95 (1.94–2.00) | 27.1 (26.6–27.5) | 6.00 (3.50–6.22) | 0.62 (0.61–0.63) | 135 (135–135) | 58.7 (56.8–59.0) | 7 | IQR/median > 10%: stopS |

## S6/equalized/default/enc-off/single-4g/P1/ext4/peers-/cpu4

| client | coldS | warmS | coldCpuS | warmCpuS | coldApiS | warmApiS | residentPct | warmDiskReadPct | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| qBittorrent (libtorrent 1.2) | 2.33 (2.25–2.53) | 2.12 (1.87–2.19) | 2.52 (2.20–2.53) | 2.22 (2.12–2.26) | 3.07 (3.04–3.45) | 3.01 (2.88–3.01) | 100 (100–100) | 0.00 (0.00–0.00) | 7 | IQR/median > 10%: coldS, warmS, coldCpuS, coldApiS |

## Adding N torrents whose data is in place (once per client, n = 1)

| client | torrents | addApiS | addToSeedingS | cpuS | stopS |
|---|---:|---:|---:|---:|---:|
| Deluge | 10000 | 14.8 | 14.9 | 18.5 | 5.58 |
| qBittorrent | 10000 | 3.99 | 10005 | 2550 | 66.6 |
| rqbit | 10000 | 16.8 | 16.8 | 22.1 | 0.53 |
| rTorrent | 10000 | 22.1 | 36.9 | 46.4 | 21.5 |
| Transmission | 10000 | 6.21 | 6.23 | 2.83 | 1.08 |
