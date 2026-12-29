# Download CPU and four-seeder speed

Goal (the user, 2026-12-25): use less CPU per download and be faster with four seeders. They asked whether apitorrent now performs better than other clients, were told where it is behind, and said yes to starting here. Earlier: "we want all our performance to be the _BEST_".

Where it stands (published, pinned, 2026-12-22; S2, four seeders, 4 GiB):

- Time: apitorrent 44.4 s, rqbit 39.3 to 39.6 s, rTorrent 40.7 to 41.1 s.
- CPU per GiB: apitorrent 11.1 to 12.9 s, qBittorrent 9.5 s, rqbit 6.7 s, rTorrent 5.5 s.
- rqbit and rTorrent download over TCP there; apitorrent dials uTP first. Its TCP downloads cost about as much CPU as theirs.

## Decisions

- uTP stays the first choice for dialing. It gives way to other traffic on a home line, so the work is to make it cheaper, not to avoid it. The user confirmed it as the default on 2026-12-27, knowing the measured cost: 43.4 s against 39.4 s over TCP with four seeders. `--prefer-tcp` stays for people who want TCP first.
- Measure before changing, one change at a time. Speed and memory must not get worse.
- Changes must help every platform where possible. Linux-only batching comes on top.

- Profiling (the user, 2026-12-25: "yes, run sudo perf record on the build host"): only `perf record`, only on apitorrent's own process in a test container. Reading the kernel's function names needs root too, and that wasn't asked for: record system calls instead (`raw_syscalls`).

## Who does what

[adaptive-transport.md](adaptive-transport.md) (on master since 2026-12-27; moving to TCP is an option, off by default) already has the user's yes for two parts, so they are not done here: fewer uTP acknowledgements (its step 11), and moving held-back peers from uTP to TCP (its idea 1), which is also the likeliest gain in speed with four seeders. Batching with a new crate (its idea 2) stopped by its own rule.

This plan does what is left: the CPU our own code spends. It changes how `crates/apitorrent-utp/src/socket.rs` receives, and leaves `conn.rs` alone.

## Steps

1. [x] Baseline of current master: S2 and S1 over uTP, time, CPU (ours and the kernel's), and memory.
2. [x] The uTP driver reads its socket itself: no allocation, channel, or second task per packet. Alone it saves nothing with four seeders (see Findings), so it stays only as the base of step 4.
3. [x] A profile over uTP and over TCP. The largest cost is not our code but waking up for every packet.
4. [x] Wake less often in fast transfers. uTP: the driver rests about 1 ms between reads, with its socket not watched meanwhile (`halves.rs` in `apitorrent-netif`, `Pace` in `socket.rs`), and answers each connection after four datagrams at most. TCP: Linux wakes us only once about a millisecond's worth has come (`SO_RCVLOWAT`, `gather.rs`), and after 5 ms at the latest. TCP waits only after 50 ms of steady speed, or it slows a lossy link down. Both work (see Findings).
5. [x] Before and after with S2, S1, S4 (seeding), and the lossy link (S7). The acknowledgement change is not part of these numbers.
6. [x] Four-seeder speed: why a download takes so long to reach full speed. Measured 2026-12-27, 7:00–7:28 AM PST. The cause is the far senders' uTP window (see Findings), not how we ask for data, so there is nothing to fix in our requests.
7. [x] Rerun apitorrent's side of the published client comparison (29 cells, about 7 h), so that it includes the CPU and memory work. It measures the release 0.6.5 (`3e2d8aa1`). The other clients keep their published runs. Quiet slot on the build host: 2026-12-29, 12:30–8:00 AM PST (08:30–16:00Z).
   - Don't start after 1:00 AM, with a reboot scheduled, or while the build host is busy. Last push to master before it: 11:15 PM PST on 2026-12-28.
   - The user said yes on 2026-12-28 to that night's CPU pinning and to mounting the benchmark disk. Both are undone when the run ends.
   - Two system timers fall in the slot, at about 4:35 and 6:12 AM. Leave them on, and repeat the cells that ran then if they look disturbed.
   - It runs from its own clone, so the benchmark work's clone (client-benchmarks.md) stays as it is. Afterwards: copy the results to `bench/results/2026-12-29-apitorrent-night{1,2,3,4}`, point `SOURCES` in `bench/src/report.ts` at them, refill `RESULTS.md`, and check its prose against the new numbers.

## Findings

The comparison of 2026-12-29 (0.6.5, pinned, quiet host, 12:52–6:16 AM PST, 192 runs kept, no cell failed; medians against the published run of 2026-12-22). Two attempts were repeated because the seeder was near its own limit. Neither system timer disturbed a run: the rest of the host never averaged half a core.

- CPU per GiB: S2 12.9 to 4.79 s (default) and 11.1 to 3.37 s (equalized); S1 over TCP 5.15 to 1.54 s, over uTP 9.44 to 2.68 s; S3 10.1 to 3.34 s; S4 with default settings 10.2 to 8.41 s. Least of all clients in every download test but two, where Transmission uses less (no link limit, and uTP over the lossy link).
- Memory: S2 177 to 52.5 MiB, S3 114 to 39.1, S9 126 to 96.8, idle with 10,000 torrents 364 to 285, idle with none 14.5 to 9.66. Up by 6 to 7 MiB in the one-core downloads.
- Time: S2 44.4 to 44.1 s, still behind rqbit (39.3) and rTorrent (41.1). S10 21.3 to 20.1 s, now level with the first.
- Worse: restart with 10,000 torrents 0.97 to 1.37 s (ISSUES.md). S1 over uTP from Transmission 98.3 to 102 s; the likely cause is fewer acknowledgements (every 4th packet), not tested. S1 over uTP from qBittorrent varies more, 38.3 to 57.4 s.
- S7 over uTP: the tie rule calls every client level there. Without its link condition, qBittorrent would be ahead of us with Transmission seeding (179 against 192 s).

Earlier findings:

- A profile of 2026-12-12 (an earlier build): 68% of the CPU time was in the kernel, one system call per packet.
- From the code: each packet received costs a read, an allocation, and a hand-off to the driver's task. The driver acknowledges after each batch it finds waiting, which is often one packet.
- `nix`'s `recvmmsg` doesn't reset the lengths in its headers between calls, so reused headers can lose the GRO segment size. Plain `recvmsg` with GRO doesn't have that problem.
- UDP GRO needs GRO on the receiving interface. Docker's virtual interfaces have it off by default, so the benchmark may not show what a real network card gains.

- From adaptive-transport.md (2026-12-24, S1 with qBittorrent seeding, per GiB): uTP 9.7 s of CPU, 3.8 of it in our code; TCP 5.2 s, 1.8 of it ours. So our own code spends 2 s more per GiB over uTP. System calls for packets are at most 28% of the total.
- Risk of step 2: when the driver is busy, packets wait in the socket's buffer instead of our queue of 4,096. The system may cap that buffer well below the 4 MiB we ask for (Linux allows about 208 KiB by default), so watch for retransmissions, above all while seeding.

Measured on 2026-12-25 (unpinned, 4 CPUs, 1 Gbit/s; not comparable with the published tables):

- Step 2 alone. S2, three clean runs each: 43.4 s and 12.8 s of CPU per GiB, against 43.4 s and 12.7 s for master. S1: about 9.5 s against 10.4 s, but every run was flagged (qBittorrent, the seeder, was near its own limit) and master's ran on a busier host.
- Profile of an S1 download, uTP: about 69% of samples in the kernel, 21% in our binary, 10% in libc. SHA-1 is 4.4%, the largest item of ours. Per second: 64,000 `recvfrom` (11,000 of them found nothing), 20,000 `epoll_wait`, 13,000 `sendto`. So a thread wakes for every two or three datagrams.
- The same over TCP: 78% in the kernel. 60,000 `epoll_wait` and 55,000 `recvfrom` a second: one wake-up for nearly every packet.
- Not reading for a while isn't enough: Linux wakes whoever watches a socket for each datagram, read or not (edge-triggered epoll). In a small test with 2,000 datagrams: 1,987 wake-ups while resting with the socket still watched, 308 when it was only watched between rests.
- Step 4, medians of clean runs, master against the new build, CPU per GiB:
  - S2, four seeders: 12.4 s against 3.8 s, both 43.6 s. No drops. Peak memory 52 to 55 MiB against 42 to 52.
  - S1 over TCP, six clean runs each with the final rule: 4.9 s against 1.7 s, in 38.5 s and 38.4 s.
  - S1 over uTP: 2.8 s (two clean runs). Master had one run on a quiet host, 10.4 s. The times vary with the seeder (37 to 57 s), so they compare nothing.
  - S4, seeding with default settings (uTP): 11.0 s against 7.7 s, 77.6 s against 77.0 s. Over TCP: 0.68 s against 0.67 s, 73.0 s for both.
  - S7, lossy link, over uTP: 170 to 181 s against 168 to 180 s, 25 to 28 s of CPU against 20 to 30 s.
  - S7 over TCP: master 244 to 278 s. The first version was about 5% slower in four of four pairs (251 to 274 s), at the same CPU. See the next finding.
- Over the lossy link, the first TCP rule (one fast look of 5 ms was enough) switched on and gave up again 4 to 5 times a second, 359 `setsockopt` calls in 40 s, and each time cost 5 ms. Asking for frequent reads as well didn't help. Now it takes ten fast looks in a row: no such call in 40 s, and 259 and 266 s, like master. It costs a little of the gain: 1.4 s of CPU per GiB for S1 before, 1.7 s now.
- How often to answer (S2): every 2nd, 4th, or 64th datagram costs 4.8, 3.8, or 3.0 s, at the same speed. 4 it is: adaptive-transport.md found in the simulator that every 8th is too slow with losses.
- A tokio timer rounds up to the next millisecond, even one that has already ended. With such a "rest" after every full batch, the driver could read 64 datagrams a millisecond at most: 690 Mbit/s, 57 s for S2, and drops in the socket's buffer. There is a test for it now.
- Four-seeder speed is unchanged. The runs start at 600 Mbit/s and take about 25 s to reach 900, on master too, so the ramp is where the time goes.
- The benchmark's virtual network has GRO off, so packets come singly. A real network card merges many TCP packets first, so expect a smaller gain there.

## Open questions

None.

## Not to do

- No CPU pinning on the build host without the user's yes for that night.
- Don't turn on "don't fragment" for uTP packets: there is no path MTU discovery, and some paths rely on fragmentation. `quinn-udp` turns it on by itself.

Four-seeder speed, measured on 2026-12-27 (unpinned, 4 CPUs, 1 Gbit/s, each seeder up to 300 Mbit/s, three runs per case, none failed). Two seeders run qBittorrent (15 and 60 ms) and two run Transmission (30 and 100 ms):

- All four together, 4 GiB: 43.4, 43.4, and 44.4 s with uTP first, 39.4 s three times over TCP only.
- One seeder alone, 512 MiB, median times:
  - qBittorrent, 15 ms: 17.6 s with uTP first, 15.6 s over TCP.
  - Transmission, 30 ms: 31.6 s against 24.6 s.
  - qBittorrent, 60 ms: 17.6 s against 16.6 s.
  - Transmission, 100 ms: 80.5 s against 25.6 s.
- qBittorrent is at full speed within seconds over uTP, even at 60 ms. So neither distance alone nor our requests or receive window hold a download back.
- Transmission over uTP speeds up in a straight line: about 23 Mbit/s more each second at 30 ms, about 2.2 at 100 ms. Both come to 2.6 to 2.8 KB more per round trip, so the time to full speed grows with the square of the distance. Alone, it levels off at 260 and 82 Mbit/s, about 1 MB per round trip in both cases. Both limits are the sender's; we can't raise them from our side.
- In the four-seeder download the one at 100 ms only reaches about 80 Mbit/s by the end. Over TCP it has about 200 within 10 s.
- Transmission also starts late, over uTP and TCP alike: it first lets us download after 3 to 7 s with four seeders, and after 9 s alone.
- Moving to TCP (`--utp-to-tcp`, image of `574aecdd`), same download: 42.4, 43.4, and 43.4 s with it on, 43.4 s three times with it off. No peer moved. The rule waits for a rate that no longer grows, and the far seeder's grows until the end. For the near one, the likely reason is that less than a minute's worth is left by then; that wasn't traced.
