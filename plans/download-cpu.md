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

## Steps

1. [ ] Baseline of current master: S2 time, CPU, and memory, a profile with kernel symbols, and packets, acknowledgements, and wakeups per second.
2. [ ] Receive in batches: empty the socket on each wakeup and hand the uTP driver one buffer, instead of one allocation and one hand-off per packet.
3. [ ] Fewer acknowledgements: one for several packets, but at once when something is missing.
4. [ ] Linux: UDP GRO (the kernel joins packets of one sender), and GSO for sending.
5. [ ] What the profile says is next. Known: the picker's scan of partial pieces took 1.8% in 2026-12-12's profile.
6. [ ] Four-seeder speed: uTP levels off at about 890 Mbit/s against 990 over TCP. Find what limits it.
7. [ ] Before and after with S2, S1 over uTP, S4 (seeding), and the lossy link (S7).

## Findings

- A profile of 2026-12-12 (an earlier build): 68% of the CPU time was in the kernel, one system call per packet.
- From the code: each packet received costs a read, an allocation, and a hand-off to the driver's task. The driver acknowledges after each batch it finds waiting, which is often one packet.
- `nix`'s `recvmmsg` doesn't reset the lengths in its headers between calls, so reused headers can lose the GRO segment size. Plain `recvmsg` with GRO doesn't have that problem.
- UDP GRO needs GRO on the receiving interface. Docker's virtual interfaces have it off by default, so the benchmark may not show what a real network card gains.

## Not to do

- No CPU pinning on the build host without the user's yes for that night.
- Don't turn on "don't fragment" for uTP packets: there is no path MTU discovery, and some paths rely on fragmentation. `quinn-udp` turns it on by itself.
