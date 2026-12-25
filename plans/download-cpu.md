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
2. [ ] The uTP driver reads its socket itself: no allocation, channel, or second task per packet. Written, and the crate's tests pass. Next: compare with the baseline (`cpu-base` and `cpu-direct`), then commit or drop.
3. [ ] A profile, then the largest item in our own code, over uTP and over TCP.
4. [ ] Before and after with S2, S1, S4 (seeding), and the lossy link (S7), together with the acknowledgement change once that is merged.

## Findings

- A profile of 2026-12-12 (an earlier build): 68% of the CPU time was in the kernel, one system call per packet.
- From the code: each packet received costs a read, an allocation, and a hand-off to the driver's task. The driver acknowledges after each batch it finds waiting, which is often one packet.
- `nix`'s `recvmmsg` doesn't reset the lengths in its headers between calls, so reused headers can lose the GRO segment size. Plain `recvmsg` with GRO doesn't have that problem.
- UDP GRO needs GRO on the receiving interface. Docker's virtual interfaces have it off by default, so the benchmark may not show what a real network card gains.

- From adaptive-transport.md (2026-12-24, S1 with qBittorrent seeding, per GiB): uTP 9.7 s of CPU, 3.8 of it in our code; TCP 5.2 s, 1.8 of it ours. So our own code spends 2 s more per GiB over uTP. System calls for packets are at most 28% of the total.
- Risk of step 2: when the driver is busy, packets wait in the socket's buffer instead of our queue of 4,096. The system may cap that buffer well below the 4 MiB we ask for (Linux allows about 208 KiB by default), so watch for retransmissions, above all while seeding.

## Open questions

None.

## Not to do

- No CPU pinning on the build host without the user's yes for that night.
- Don't turn on "don't fragment" for uTP packets: there is no path MTU discovery, and some paths rely on fragmentation. `quinn-udp` turns it on by itself.
