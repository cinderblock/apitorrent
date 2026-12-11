# night2: summary

Commit 09da82f866fba2ef3b3eebb9c9f3663ef89c5212, seed `night2-2026-12-10T12:01:45.449Z`. Median (IQR) over the measured rounds; warmup excluded.
Generated from the raw records in `runs/`; every point is in `points.csv`.

- Link P1: iperf3 944 Mbit/s down, 956 Mbit/s up, ping 20.445 ms

## S10-hybrid/equalized/tcp/enc-off/single-2g-hybrid/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | – | – | – | – | – | – | – | – | 0 |  |
| Deluge | 23.1 (23.1–23.1) | 743 (742–743) | 5.02 (4.91–5.02) | 1000 (999–1000) | 22.9 (22.9–22.9) | 23.6 (23.6–23.6) | 9.23 (9.23–9.40) | 56.7 (56.7–58.7) | 5 | same stack as a reference |
| qBittorrent | 19.9 (19.9–20.2) | 863 (852–863) | 1.10 (1.10–1.10) | 1000 (999–1000) | 18.9 (18.9–19.0) | 20.6 (20.4–20.6) | 5.72 (5.71–5.80) | 32.0 (31.7–32.6) | 5 | same stack as a reference |
| rqbit | 24.8 (24.8–24.8) | 693 (693–693) | 0.50 (0.50–0.50) | 735 (734–735) | 24.7 (24.7–24.7) | 25.2 (25.2–25.2) | 6.39 (6.35–6.43) | 4.52 (4.50–4.55) | 5 |  |
| rTorrent | 20.1 (19.8–20.1) | 857 (856–868) | 1.00 (0.90–1.01) | 997 (993–998) | 19.1 (19.0–19.1) | 20.5 (20.3–20.5) | 5.16 (5.16–5.17) | 3.58 (3.57–3.58) | 5 | IQR/median > 10%: startS |
| Transmission | 45.8 (45.6–46.3) | 375 (371–377) | 12.1 (12.1–12.1) | 529 (521–532) | 45.7 (45.4–46.4) | 46.9 (46.4–46.9) | 5.10 (5.08–5.12) | 9.92 (9.89–9.97) | 5 |  |

## S10-v2/equalized/tcp/enc-off/single-2g-v2/P1/ext4/peers-qbittorrent/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 20.1 (20.1–20.1) | 855 (855–855) | 0.70 (0.70–0.70) | 991 (982–995) | 19.1 (19.0–19.2) | 20.1 (20.1–20.1) | 5.26 (5.25–5.29) | 11.6 (11.4–12.5) | 5 | IQR/median > 10%: memAnonPeakMiB |
| Deluge | 23.4 (23.1–23.4) | 735 (735–743) | 5.02 (5.02–5.02) | 984 (971–1000) | 23.2 (23.0–23.2) | 23.8 (23.6–23.8) | 8.73 (8.60–8.85) | 56.4 (56.4–56.4) | 5 | same stack as a reference |
| qBittorrent | 20.2 (20.2–20.2) | 852 (852–852) | 1.11 (1.11–1.11) | 1000 (999–1000) | 18.9 (18.9–19.0) | 20.6 (20.6–20.6) | 5.35 (5.29–5.58) | 33.3 (31.5–33.3) | 5 | same stack as a reference |

## S2/equalized/default/enc-off/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 52.1 (52.1–52.1) | 659 (659–659) | 1.20 (1.20–1.20) | 758 (758–758) | 50.7 (50.7–50.8) | 52.2 (52.2–52.2) | 11.0 (11.0–11.1) | 156 (146–159) | 5 |  |
| Deluge | 58.2 (57.5–59.4) | 590 (578–598) | 1.21 (1.21–1.21) | 663 (662–664) | 57.6 (57.0–58.7) | 58.6 (57.8–59.9) | 12.6 (12.5–12.7) | 42.2 (42.0–42.8) | 5 | same stack as a reference |
| qBittorrent | 53.2 (53.2–53.3) | 645 (645–645) | 1.70 (1.70–1.70) | 760 (760–760) | 52.2 (52.2–52.2) | 53.7 (53.6–54.2) | 9.46 (9.44–9.46) | 20.9 (20.9–21.0) | 5 | same stack as a reference |
| rqbit | 39.6 (39.6–39.6) | 869 (868–869) | 1.00 (1.00–1.01) | 988 (988–988) | 39.1 (39.1–39.2) | 40.8 (40.8–40.9) | 6.66 (6.60–6.76) | 5.28 (5.25–5.28) | 5 |  |
| rTorrent | 40.7 (40.6–40.9) | 843 (841–847) | 1.31 (1.31–1.61) | 998 (998–998) | 39.1 (38.9–39.1) | 40.8 (40.7–40.9) | 5.48 (5.46–5.59) | 4.39 (4.38–4.49) | 5 | IQR/median > 10%: startS |
| Transmission | 149 (149–149) | 231 (231–231) | 13.0 (12.9–13.0) | 274 (274–274) | 147 (147–147) | 149 (149–149) | 7.41 (7.40–7.49) | 10.3 (10.3–10.4) | 5 | same stack as a reference |

## S2/ootb/default/enc-default/single-4g/S2/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 52.1 (52.1–52.1) | 659 (659–659) | 1.30 (1.30–1.30) | 756 (755–757) | 50.8 (50.8–50.9) | 52.1 (52.1–52.1) | 12.8 (12.8–13.4) | 164 (154–172) | 5 | IQR/median > 10%: memAnonPeakMiB |
| Deluge | 58.2 (56.5–58.5) | 590 (588–608) | 1.21 (1.21–1.21) | 669 (659–686) | 57.7 (56.0–58.0) | 58.6 (56.9–58.9) | 12.6 (12.6–12.6) | 42.5 (42.4–42.6) | 5 | same stack as a reference |
| qBittorrent | 53.2 (53.0–53.8) | 645 (639–648) | 1.70 (1.70–1.70) | 761 (760–761) | 52.2 (51.9–52.3) | 53.6 (53.5–54.1) | 9.45 (9.44–9.59) | 20.8 (20.7–20.9) | 5 | same stack as a reference |
| rqbit | 39.3 (39.3–39.6) | 874 (869–874) | 1.01 (1.00–1.01) | 988 (987–988) | 39.2 (39.1–39.2) | 40.5 (40.3–40.5) | 6.68 (6.67–6.68) | 5.40 (5.40–5.41) | 5 |  |
| rTorrent | 41.1 (40.9–41.1) | 836 (835–840) | 2.11 (1.70–2.11) | 999 (999–999) | 39.5 (39.3–39.5) | 41.3 (41.0–41.3) | 5.44 (5.42–5.46) | 4.47 (4.41–4.55) | 5 | IQR/median > 10%: startS |
| Transmission | 150 (150–150) | 229 (229–230) | 13.0 (13.0–13.0) | 271 (271–271) | 148 (148–149) | 150 (150–150) | 9.16 (9.15–9.28) | 10.2 (10.2–10.4) | 5 | same stack as a reference |

## S3/equalized/default/enc-off/files-1000/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 224 (224–232) | 76.6 (74.1–76.6) | 0.90 (0.80–0.91) | 97.5 (94.7–98.6) | 217 (217–225) | 224 (224–232) | 11.0 (11.0–11.0) | 122 (120–122) | 5 | IQR/median > 10%: startS |
| Deluge | 19.9 (19.9–19.9) | 864 (864–864) | 0.52 (0.51–0.52) | 924 (922–924) | 19.7 (19.7–19.7) | 20.3 (20.3–20.3) | 11.2 (11.2–11.3) | 41.7 (41.5–42.2) | 5 | same stack as a reference |
| qBittorrent | 20.2 (20.2–20.2) | 852 (852–852) | 1.01 (1.01–1.10) | 966 (964–966) | 19.6 (19.5–19.7) | 20.5 (20.5–20.5) | 8.65 (8.64–8.67) | 17.1 (15.5–17.7) | 5 | same stack as a reference; IQR/median > 10%: memAnonPeakMiB |
| rqbit | – | – | – | – | – | – | – | – | 0 |  |
| rTorrent | 20.1 (19.9–20.6) | 855 (835–864) | 1.10 (0.91–1.51) | 999 (999–1000) | 19.0 (18.8–19.4) | 20.5 (20.3–20.9) | 5.54 (5.48–5.64) | 6.12 (5.98–6.21) | 5 | IQR/median > 10%: startS |
| Transmission | 53.8 (53.6–53.9) | 319 (319–320) | 11.9 (11.9–11.9) | 430 (430–431) | 53.6 (53.5–53.6) | 54.1 (53.9–54.2) | 6.65 (6.65–6.66) | 9.47 (9.46–9.52) | 5 | same stack as a reference |

## S4/equalized/default/enc-off/seed-4x256m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 77.6 (77.0–77.6) | 886 (886–893) | 1.20 (1.20–1.40) | 992 (992–994) | 10.6 (10.5–10.7) | 235 (230–236) | 1.00 (1.00–1.00) | 5 | IQR/median > 10%: startS |
| Deluge | 75.2 (74.2–81.3) | 914 (846–926) | 1.00 (1.00–1.00) | 999 (996–1000) | 10.4 (10.4–10.5) | 65.1 (64.9–65.2) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| qBittorrent | 73.6 (73.6–76.6) | 934 (897–934) | 1.20 (1.20–1.21) | 996 (996–997) | 10.5 (10.4–10.5) | 32.2 (32.1–32.2) | 1.00 (1.00–1.00) | 5 | same stack as a reference |
| rqbit | – | – | – | – | – | – | – | 0 |  |
| rTorrent | – | – | – | – | – | – | – | 0 |  |
| Transmission | – | – | – | – | – | – | – | 0 | same stack as a reference |

## S4/equalized/default/enc-off/seed-4x256m/P1/tmpfs/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 77.5 (76.5–78.1) | 887 (880–898) | 1.30 (1.20–1.70) | 993 (987–994) | 10.7 (10.6–10.8) | 5 | IQR/median > 10%: startS |
| Deluge | 74.1 (73.6–75.1) | 928 (915–934) | 1.10 (1.10–1.10) | 1000 (997–1000) | 10.5 (10.4–10.6) | 5 | same stack as a reference |
| qBittorrent | 75.5 (75.2–78.2) | 910 (879–914) | 1.10 (1.00–1.20) | 1000 (1000–1000) | 10.5 (10.4–10.5) | 5 | same stack as a reference; IQR/median > 10%: startS |
| rqbit | – | – | – | – | – | 0 |  |
| rTorrent | – | – | – | – | – | 0 |  |
| Transmission | – | – | – | – | – | 0 | same stack as a reference |

## S4/ootb/default/enc-default/seed-4x256m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | cpuSPerGiB | memAnonPeakMiB | blockReadAmp | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 77.5 (76.2–78.4) | 887 (876–902) | 1.30 (1.20–1.30) | 991 (977–993) | 11.2 (11.1–11.2) | 241 (241–244) | 1.00 (1.00–1.00) | 5 |  |
| Deluge | 79.2 (77.7–85.7) | 868 (802–884) | 1.00 (1.00–1.00) | 1000 (999–1000) | 10.2 (10.1–10.2) | 65.6 (64.8–65.7) | 1.00 (1.00–1.00) | 5 | same stack as a reference; IQR/median > 10%: clientS |
| qBittorrent | – | – | – | – | – | – | – | 0 | same stack as a reference |
| rqbit | 81.6 (79.5–82.0) | 842 (838–865) | 5.11 (5.01–5.11) | 1000 (1000–1000) | 1.14 (1.13–1.14) | 9.71 (9.43–9.88) | 1.00 (1.00–1.00) | 5 |  |
| rTorrent | 76.3 (76.1–76.5) | 901 (898–903) | 4.81 (4.71–4.91) | 1000 (1000–1000) | 0.91 (0.91–0.92) | 5.51 (5.34–5.58) | 1.00 (1.00–1.00) | 5 |  |
| Transmission | 154 (118–158) | 446 (435–584) | 8.22 (8.12–8.31) | 730 (729–744) | 10.7 (10.6–10.9) | 727 (726–785) | 1.00 (1.00–1.00) | 5 | same stack as a reference; IQR/median > 10%: clientS, goodputMbit |

## S9/equalized/default/enc-off/burst-100x16m/P1/ext4/peers-qbittorrent+transmission/cpu4

| client | clientS | goodputMbit | startS | steadyMbit | wireS | durableS | cpuSPerGiB | memAnonPeakMiB | rounds | notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| apitorrent | 19.6 (19.3–20.3) | 686 (662–697) | 0.51 (0.50–0.60) | 997 (997–998) | 19.0 (18.2–19.0) | 19.6 (19.3–20.3) | 11.2 (11.2–11.4) | 154 (148–165) | 5 | tainted rounds 1,2,3,4,5; IQR/median > 10%: startS, memAnonPeakMiB |
| Deluge | 71.3 (68.2–130) | 188 (103–197) | 0.40 (0.40–0.41) | 1000 (1000–1000) | 68.1 (67.9–130) | 71.3 (68.3–130) | 12.3 (12.1–12.4) | 66.8 (58.9–68.7) | 5 | same stack as a reference; tainted rounds 1,2,3,4,5; IQR/median > 10%: clientS, wireS, durableS, goodputMbit, memAnonPeakMiB |
| qBittorrent | 17.2 (15.9–23.3) | 782 (576–845) | 0.90 (0.90–0.90) | 1000 (1000–1000) | 15.5 (15.0–22.9) | 17.4 (16.2–23.3) | 8.52 (8.49–8.71) | 45.8 (45.1–49.3) | 5 | same stack as a reference; tainted rounds 1,2,3,4,5; IQR/median > 10%: clientS, wireS, durableS, goodputMbit |
| rqbit | 20.1 (18.4–20.7) | 666 (650–729) | 0.31 (0.31–0.31) | 1000 (1000–1000) | 19.9 (18.3–20.4) | 20.2 (18.7–21.4) | 6.59 (6.59–6.65) | 32.1 (31.0–32.1) | 5 | IQR/median > 10%: clientS, wireS, durableS, goodputMbit |
| rTorrent | 17.0 (16.7–17.2) | 791 (780–803) | 0.61 (0.61–0.70) | 999 (998–1000) | 16.7 (16.6–16.9) | 17.2 (17.0–17.5) | 6.44 (6.27–6.52) | 13.1 (12.0–13.2) | 5 | IQR/median > 10%: startS |
| Transmission | 48.7 (27.6–82.6) | 275 (162–486) | 11.2 (11.2–11.2) | 887 (875–897) | 39.0 (27.3–82.6) | 48.8 (27.9–82.7) | 6.89 (6.89–6.95) | 20.9 (20.6–21.3) | 5 | same stack as a reference; IQR/median > 10%: clientS, wireS, durableS, goodputMbit |
