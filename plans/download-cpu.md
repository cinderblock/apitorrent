# Download CPU and four-seeder speed

Goal (the user, 2026-12-25): use less CPU per download and be faster with four seeders. They asked whether apitorrent now performs better than other clients, were told where it is behind, and said yes to starting here. Earlier: "we want all our performance to be the _BEST_".

Where it stands (published, pinned, 2026-12-22; S2, four seeders, 4 GiB):

- Time: apitorrent 44.4 s, rqbit 39.3 to 39.6 s, rTorrent 40.7 to 41.1 s.
- CPU per GiB: apitorrent 11.1 to 12.9 s, qBittorrent 9.5 s, rqbit 6.7 s, rTorrent 5.5 s.
- rqbit and rTorrent download over TCP there; apitorrent dials uTP first. Its TCP downloads cost about as much CPU as theirs.

## Decisions

- uTP stays the first choice for dialing. It gives way to other traffic on a home line, so the work is to make it cheaper, not to avoid it. Whether to prefer TCP is the user's to decide, once uTP's real cost is known.
- Measure before changing, one change at a time. Speed and memory must not get worse.
- Changes must help every platform where possible. Linux-only batching comes on top.

- Profiling (the user, 2026-12-25: "yes, run sudo perf record on the build host"): only `perf record`, only on apitorrent's own process in a test container. Reading the kernel's function names needs root too, and that wasn't asked for: record system calls instead (`raw_syscalls`).

## Who does what

[adaptive-transport.md](adaptive-transport.md) (branch `t3/adaptive-transport`, not on master yet) already has the user's yes for two parts, so they are not done here: fewer uTP acknowledgements (its step 11), and moving held-back peers from uTP to TCP (its idea 1), which is also the likeliest gain in speed with four seeders. Batching with a new crate (its idea 2) stopped by its own rule.

This plan does what is left: the CPU our own code spends. It changes how `crates/apitorrent-utp/src/socket.rs` receives, and leaves `conn.rs` alone.

## Steps

1. [ ] Baseline of current master: S2 and S1 over uTP, time, CPU (ours and the kernel's), and memory.
2. [x] The uTP driver reads its socket itself: no allocation, channel, or second task per packet. Alone it saves nothing with four seeders (see Findings), so it stays only as the base of step 4.
3. [x] A profile over uTP and over TCP. The largest cost is not our code but waking up for every packet.
4. [ ] Wake less often in fast transfers. uTP: the driver rests about 1 ms between reads, with its socket not watched meanwhile (`halves.rs` in `apitorrent-netif`, `Pace` in `socket.rs`). TCP: Linux wakes us only once about a millisecond's worth has come (`SO_RCVLOWAT`, `gather.rs`), and after 5 ms at the latest. Written, and both crates' tests pass. Next: measure (`cpu-gather` against `cpu-base`), then commit or drop, each on its own.
5. [ ] Before and after with S2, S1, S4 (seeding), and the lossy link (S7), together with the acknowledgement change once that is merged.

## Findings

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
- The benchmark's virtual network has GRO off, so packets come singly. A real network card merges many TCP packets first, so expect a smaller gain there.

## Open questions

None.

## Not to do

- No CPU pinning on the build host without the user's yes for that night.
- Don't turn on "don't fragment" for uTP packets: there is no path MTU discovery, and some paths rely on fragmentation. `quinn-udp` turns it on by itself.
