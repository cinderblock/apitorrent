# Faster peers: choose TCP or uTP by measuring, then batch uTP packets

Approved by the user on 2026-12-23: "Ok. Run them behind the pacer". Branch: `t3/adaptive-transport`.
Background: "Where more speed could come from" in [client-benchmarks.md](client-benchmarks.md).

## Goal

1. When a uTP download is held back by a window and the link has room, move that peer to TCP.
   With Transmission seeding, the benchmark took 98.3 s over uTP and 49.4 s over TCP.
2. Then lower uTP's CPU cost (10.3–12.9 s/GiB, against about 5 over TCP) by moving several
   packets per system call.

uTP stays the first choice, and still gives way when the link is full.

## Decisions already made

- One small step per timed message. No subagents, no repeated reviews (the user: spend little).
- The published benchmark numbers don't change. A new benchmark needs a slot on the build server.
- Builds and tests run on the build server only.

- Idea 1 gets one more try (the user, 2026-12-25: "yes"): fix the handover and repeat `to-tcp-1`. Under 1.25x
  again, or any run that ends up back on uTP, stops it for good.
- Fewer acknowledgements, in place of idea 2 (the user, 2026-12-25: "sure. seems reasonable. why not
  fewer?"). Try every 2nd, 4th, and 8th packet, and keep the fewest that slows no sender and yields no
  worse. Always answer at once for lost or reordered packets, and soon after the last packet of a burst.
  The risks of going lower: burstier sending, slower growth in senders that count acknowledgements, and
  fewer delay samples for LEDBAT. At most about 1 s of 9.7 s per GiB is saved at every 2nd.

## Idea 1: design

**First version: downloads only, on connections we opened.** Uploads stay on uTP, because giving
way on the user's upload link is what uTP is for. Inbound peers come later, if at all: their uTP
port may not be the port they listen on.

**When to switch.** All of these, for about 10 seconds in a row:

- The peer has unchoked us, and we always had requests waiting with it.
- The rate is steady, and worth the trouble (start with 2 MB/s or more).
- Bytes per round trip (rate × smoothed RTT) stay flat. A sender with room to grow would grow.
- Packets reach us with little queuing: well under LEDBAT's 100 ms target.
- Our own limits aren't the cause: no rate limit in force, disk keeping up.

We can't see the sender's window, so this is a guess from its effects. A sender with an upload
limit looks the same. That's why the result is measured after the switch, and each address gets
one try.

**How to switch**, without ever showing the peer two handshaken connections:

1. Open a TCP connection to the same address. Send nothing on it. If it fails, note that and
   stay on uTP: nothing was lost.
2. Stop sending new requests on uTP, and let the outstanding ones arrive (2 s at most).
3. Close uTP and wait for the peer to acknowledge it (or one more round trip).
4. Send the handshake on the waiting TCP connection, encrypted by the same rules as any dial.
5. If the handshake fails, dial uTP again at once, skipping the usual 10 s wait.

**Remember the result** per address, in a capped map like `utp_hints`: TCP was at least 1.25×
faster (dial TCP first next time), no faster (leave it alone), or unreachable.

**Never switch** holepunched, proxied, I2P, WebRTC, or SSL-torrent peers, or when TCP is off.

## Idea 1: risks

- **The second connection is refused.** The handshake goes out only after uTP is closed. Our
  `keep_duplicate` and libtorrent's `peer_list::new_connection` both refuse a second connection
  in the same direction.
- **The peer hasn't noticed the close yet.** Step 3 waits. If it still refuses, go back to uTP.
- **We lose our unchoke, and wait for another.** The biggest cost. A seed with free slots should
  unchoke soon; a busy one may take much longer, or give the slot away. So switch only when
  there's plenty left to download (start with 60 s or more at the current rate), and one peer at
  a time per torrent.
- **The peer is full and gives our place away.** Same limits. It can't be ruled out.
- **TCP fills a link that uTP would have shared.** Switch only while queuing is low. If delay on
  the remaining uTP peers later stays near the target, stop switching. A connection already on
  TCP doesn't go back in this version, so yielding must be measured before this is on by default.
- **A wrong guess repeats.** One try per address, and the outcome is remembered.

## Idea 1: tests

- **Decision** (pure function, no sockets): window-limited, link full, sender-limited, choked, too
  few requests, slow link, nearly finished, rate limited, clock jumps.
- **Receive-side delay** in the uTP simulator (`apitorrent-utp/tests/sim.rs`): a small sender
  window on an empty link reads as low delay; a full queue reads as high; clock drift doesn't
  look like queuing.
- **Switch** (engine loopback tests): succeeds; TCP refused; handshake fails, then back to uTP;
  peer refuses duplicates; the torrent is stopped or the network changes midway; blocks that
  arrived aren't downloaded again; the torrent's totals stay right.
- **Yielding**: a TCP flow shares the bottleneck, with and without the switch.
- **Real clients** on the build server, in a slot: Transmission, qBittorrent, and Deluge seeding; one and
  four seeders; and one run where the seeder's slots are all taken.

**Stop here if** the first real run with Transmission seeding isn't at least 1.25× faster, or
yielding gets clearly worse.

## Idea 2: design

- Receive several datagrams per call and hand them to the driver as one batch. Today each costs a
  `recv_from`, a copy, and a channel send.
- Send the driver's `outbox` in batches: add a batch call to the `Transport` trait, with
  one-at-a-time as its default.
- The workspace denies `unsafe`, so this needs a crate with a safe interface. First candidate:
  `quinn-udp`, not a dependency yet. **Check before choosing:** Linux, Windows, and macOS support,
  its license, and whether it works with `apitorrent_netif::Datagrams`.
- `Datagrams` must keep its interface binding (nothing may go around the VPN) and its late refusals.

Risks: a batch leaves as a burst, which can overflow a small router queue, so cap its size; delay
samples need each packet's own arrival time, and a batch gives them one; merged packets must share
one size and one destination.

Tests: the existing uTP tests with batching on and off; mixed sizes and addresses; a send that is
cut short partway; the VPN binding tests; CPU per GiB and system calls per GiB before and after.

**Stop here if** a profile of the current build doesn't show most uTP CPU going to per-packet
system calls. In a profile of an earlier build, 68% was in the kernel.

## Steps

- [x] 1. This plan.
- [x] 2. Receive-side queuing delay in `apitorrent-utp`, in `Stats`, with simulator tests.
- [x] 3. The engine can read a boxed uTP stream's stats. Nothing acts on them.
- [x] 4. The decision as a pure function, with tests. It only logs what it would do.
- [x] 5a. The switch, behind a setting that is off, with loopback tests that it succeeds and that
      a refused TCP connection changes nothing.
- [x] 5b. The outcome remembered per address, and the other loopback tests of the switch.
- [x] 6a. The run with real clients, prepared (see "The run").
- [x] 6b. The run, in a build server slot. **Stop**: 0.93x, under the 1.25x it needed (see "The first run").
- [x] 7a. The yielding test, prepared, with its limits (see "The yielding test").
- [x] 7b. Run it, in a build server slot. **Stop** for moving to TCP by default: all 4 peers moved while another
      download was running. **Pass** for every 4th packet (see "The yielding run").
- [x] 7c. Both defaults, decided by the user on 2026-12-27: moving to TCP stays off by default, as a documented
      option, and every 4th packet is acknowledged by default. Docs, then merge.
- [x] 8. Idea 2: profile the current build. **Stop**: per-packet system calls are about a quarter of the CPU,
      not most of it (see "Where uTP's CPU goes").
- [ ] 9. Not started, since step 8 said stop. Idea 2: choose the crate, receive batches, send batches: one step each.
- [x] 10. Idea 1, one more try: log why a moved peer closes, find out in Transmission's source what it waits
      for, and fix the handover, with loopback tests (see "The handover, from the source").
- [x] 11. Fewer acknowledgements: every 2nd or 4th packet, set by a hidden option, with simulator tests. Every
      8th was tried and left out (see "Fewer acknowledgements, from the source").
- [x] 12. One slot for both runs: `to-tcp-1` again, and `utp-cpu` with an acknowledgement for every 1, 2, and 4
      packets. **Go** for idea 1: 1.53x, and all 6 moves held. Every 4th packet saves 20–27% of uTP's CPU and
      slows neither seeder (see "The second run").

## The run

Two suites in `bench/src/matrix.ts`, each cell with the switch off and on, same build, shuffled
within each round. The first round is a warmup and isn't counted.

| Scenario | Seeders | Round trip | Rounds |
| --- | --- | --- | --- |
| `to-tcp-1`: T1, decides | 1 Transmission | 20 ms | 5 |
| `to-tcp-2`: T2-qbittorrent, T2-deluge | 1 | 60 ms | 3 |
| `to-tcp-2`: T3-four | 4 Transmission | 100 ms | 3 |
| `to-tcp-2`: T4-slots | 1 Transmission with 3 upload slots, 3 qBittorrent leechers already on them | 20 ms | 3 |

- `apitorrentd --utp-to-tcp` turns the switch on. The flag was hidden from the help until 2026-12-27, and in no UI, API,
  or docs.
- Each run records the time, the traffic, each peer's transport and rate about once a second
  (`peerSamples`), and what the client logged about moving (`moves`). Both sides log at debug level.
- The 4 GiB torrent is big enough for T1: at 98 s over uTP (44 MB/s), about 80 s are left when the
  signs have held for 10 s. In earlier runs a qBittorrent seeder at 20 ms needed only 40–55 s, so no
  peer would ever move; T2 is further away for that reason. Whether T2's seeders are held back by a
  window at 60 ms is not known, and is part of what the run shows.
- The download goes to RAM, so the disk isn't measured and the benchmark's own disk image isn't
  needed. The published runs wrote to disk, so compare on with off, not with those.
- Disk: about 5 GB for the payload, plus the new image and its build cache. RAM: about 25 GB in T4,
  about 9 GB otherwise.
- Time: about 30 minutes for `to-tcp-1`, and 1.5 hours for `to-tcp-2`, before retries.

In a clone of this branch on the build server, with `BENCH_DISK` an empty folder on ext4 and
`BENCH_RESULTS` a new folder for each suite, outside `bench/results/` (no published run changes):

```sh
bench/bench.sh build apitorrent          # the other images are kept from the benchmarks
bench/bench.sh fixtures to-tcp-1
bench/bench.sh run to-tcp-1 --quiet-cores 3 --until <end of the slot>
bench/bench.sh to-tcp "$BENCH_RESULTS"   # exit code 3: under 1.25x, so stop here
bench/bench.sh run to-tcp-2 --quiet-cores 3 --until <end of the slot>   # new BENCH_RESULTS
```

After the warmup runs of each suite, check that the peers were on uTP with the switch off, and that
the log lines are there with it on, before spending the rest of the slot.

## The first run

2026-12-24, 8:06–8:28 PM PST, commit `c9923ade`. Records: `bench/results/2026-12-24-to-tcp-1/`. They are
not part of the published results. All 12 runs finished, and none was tainted.

| Switch | Counted runs | Median |
| --- | --- | --- |
| Off | 97.7, 98.7, 97.7, 97.7, 97.7 s | 97.7 s |
| On | 63.7, 104.7, 104.7, 104.7, 105.7 s | 104.7 s |

**0.93x as fast, so `to-tcp-2` was not run and idea 1 stops here by its own rule.** The median hides two
different results:

- **The move worked in 2 of 6 runs with the switch on** (the warmup, 59.9 s, and round 1, 63.7 s). Then
  the rate went from 51 MB/s over uTP to 105–119 MB/s over TCP. Data came over TCP from second
  28–30, after about 4 s of waiting for the unchoke.
- **It failed in the other 4.** Each time the client saw the signs and tried TCP, at about the same second.
  It was then back on uTP over a new connection, without any data over TCP, and stayed there, because an
  address gets one try. That cost about 7 s: the reconnect, 3 s without an unchoke, and a second slow start.
- With the switch off, the peer stayed on uTP in all 6 runs.
- The decision itself (`held_back.rs`) was right in all 6.

Guess at the time, corrected in "The handover, from the source": Transmission still counted the old uTP connection when the TCP handshake came,
and closed the new one as a duplicate. The 100 ms we wait after the close would then be too short, by an
amount that varies. The client didn't log that TCP failed to open or shake hands, which fits. But the run
kept only the lines about moving, not the reason a peer closed, so the records can't prove it.

## The handover, from the source

Read on 2026-12-25 in the versions the benchmark builds: Transmission 4.1.4 and libtorrent 2.0.16.

**Transmission** (`libtransmission/peer-mgr.cc`):

- It doesn't refuse a second inbound connection at the handshake. `on_handshake_done` makes a new
  `tr_peer_info` for each one, so its "already connected" check never applies.
- The duplicate shows up right after that. Our extension handshake names our listening port
  (`peer-msgs.cc`, `GotPort`). `on_got_port` looks that address up, finds the old uTP connection's entry, and,
  if that still counts as connected, `on_got_port_duplicate_connection` marks one of the two to be closed.
- When uTP closes (`peer-io.cc`, `on_utp_state_change`, `UTP_STATE_EOF`), the old peer is only marked, with
  `disconnect_soon`. `reconnect_pulse` removes marked peers, and runs from `bandwidth_pulse` every 500 ms.
- So the old peer stays for 0–500 ms after it acknowledges our close. We waited 100 ms, so a move would fail
  up to about 80% of the time. It failed in 4 of 6 runs.
- The pulse that closes our new connection also removes the old one, so a new try right after that is safe.

**libtorrent** (`src/peer_list.cpp`, `new_connection`) compares by IP address, and drops the second of two
inbound connections. When a connection closes, it is taken off that list at once, not on a timer.

**The fix** (step 10):

- `SETTLE` is 600 ms instead of 100 ms: one Transmission pulse, and a little more.
- A peer that shakes hands over TCP and closes before it sends any piece data gets one more try over TCP at
  once (`Outcome::Refused`). If that ends the same way, the address is `Unreachable`, and the next dial is uTP
  first, also at once.
- The log says why a moved peer closed and how long after uTP closed ("a peer that moved to TCP closed"), and
  the benchmark keeps that line. So step 12 can show whether this was the cause.

## Where uTP's CPU goes

2026-12-24, 8:49–9:08 PM PST, engine as of `c9923ade`, suite `utp-cpu`: one seeder, 20 ms, 4 GiB to RAM,
the switch off. Records: `bench/results/2026-12-24-utp-cpu/`, not part of the published results. Medians of
rounds 1 and 2, per GiB:

| Seeder, transport | Time | CPU | User | Kernel | Packets in | Packets out |
| --- | --- | --- | --- | --- | --- | --- |
| qBittorrent, uTP | 44.8 s | 9.7 s | 3.8 s | 5.9 s | 769k | 686k |
| qBittorrent, TCP | 37.8 s | 5.2 s | 1.8 s | 3.4 s | 770k | 373k |
| Transmission, uTP | 97.7 s | 9.3 s | 3.8 s | 5.4 s | 800k | 795k |
| Transmission, TCP | 49.9 s | 5.0 s | 1.8 s | 3.1 s | 770k | 382k |

All of the qBittorrent uTP runs are marked tainted, because the seeder's own thread reached 86–96% of a
core. So their time is partly the seeder's limit, but their CPU per GiB is ours, and it is steady.

**Stop, by the rule under "Idea 2".** `perf` needs root on the build server, and this step had no yes for
that. So this is an estimate from totals, not a profile:

- uTP costs 4.3–4.5 s per GiB more than TCP: about 2 s in our own code, and 2.3–2.5 s in the kernel.
- A small C program timed the calls for 1,402-byte datagrams on loopback: `recvfrom` 0.55 µs a packet,
  `recvmmsg` with 32 at a time 0.40 µs, `epoll_wait` 0.9 µs, and `sendto` 2.7 µs. The last one is too high,
  since on loopback it includes delivery to the receiver.
- With the packet counts above, that makes about 0.4 s per GiB for receiving, at most 1.9 s for sending, and
  about 0.4 s for waiting: **at most about 2.7 s of 9.7 s, or 28%**. That matches the extra kernel time over TCP.
- For it to be most of the CPU, these calls would have to be over 80% of all kernel time. A TCP download needs
  3.1–3.4 s of kernel time for the same data, so that is very unlikely, but only a profile would rule it out.
- Plain batched receiving would save about 0.1 s per GiB in the calls themselves. Merged packets (GRO) were
  not measured.

**We send about one acknowledgement for every packet we receive**, twice as many packets out as TCP. The
driver means to answer several packets at once ("so ACKs coalesce" in `socket.rs`), but they reach it one at a
time, so there is rarely anything to combine. Sending is the dearest of these calls, so this is the
larger saving, and it needs no new crate (steps 11 and 12).

## Fewer acknowledgements, from the source

Read on 2026-12-25 in the versions the benchmark builds: libutp in Transmission 4.1.4
(`third-party/libutp/utp_internal.cpp`) and libtorrent 2.0.16 (`src/utp_stream.cpp`).

**Neither counts acknowledgements to grow its window. Both count bytes**, in slow start too:

- libutp, `apply_ccontrol`: the gain is `bytes_acked / max_window` of 3,000 bytes per round trip, and in slow
  start of one packet per round trip if that is more. The new window is cut to whole bytes at each
  acknowledgement, so many small gains lose more than a few big ones: fewer acknowledgements can only help.
- libtorrent, `do_ledbat`: slow start adds `acked_bytes`, and after that the gain is `acked_bytes / in_flight`
  of 3,000 bytes per round trip.

**Delay samples**: one per packet from us, so fewer. Both use the lowest of the last three (libutp
`CUR_DELAY_SIZE`, libtorrent `m_delay_sample_hist`), and we use the last four when we send. With every 8th
packet, three samples span 24 packets instead of 3: 0.7 ms at 50 MB/s, 34 ms at 1 MB/s. We measure the delay
when a packet arrives, so waiting to answer doesn't add to it.

**Loss**: both count a duplicate only when a STATE packet names the same `ack_nr` as before, and three make a
loss (`duplicate_ack` in `utp_process_incoming`, `m_duplicate_acks` in `incoming_packet`). Three later packets
in a selective acknowledgement do the same (`selective_ack`, `parse_sack`). We answer each packet after a gap at
once, so the sender hears of a loss after as many packets as before.

**What it does (step 11)**: `ack_every` in the uTP `Config`, set by the hidden `apitorrentd --utp-ack-every`,
1 to 4. The default was 1 until 2026-12-27, and is 4 since. The last packets of a burst are acknowledged after an eighth of the round trip,
at least 1 ms and at most 10 ms.

**In the simulator** (`tests/sim.rs`), against acknowledging every packet:

| Every | Rate without loss | With 0.1%, 1%, and 5% loss | Mean delay in a full queue, 2 MB/s | Share against a Reno flow, 5 MB/s |
| --- | --- | --- | --- | --- |
| 1 | | | 90.8 ms | 3.3% |
| 2 | same | -0.1%, -2.0%, -0.4% | 92.9 ms | 2.6% |
| 4 | same | 0.0%, -2.7%, -3.1% | 93.6 ms | 3.4% |
| 8 | up to 0.9% less | -2.7%, -4.1%, -5.1% | 93.8 ms | 3.4% |

The limits were set before the run: 2% slower without loss, 5% slower with it, 5 ms more mean delay, and 3
points more share. **Every 8th fails the loss limit, just, so it is left out of step 12**, the option, and the tests.
Its trend is the same at every loss rate. Likely cause, not traced: after losses the window is often under 8
packets, so each round trip waits for the timer. The sender in these tests is ours, not libutp or libtorrent, so
only step 12 shows what those do.

## The second run

2026-12-26, 9:06–10:10 AM PST, engine as of `574aecdd`. Records: `bench/results/2026-12-26-to-tcp-1/` and
`bench/results/2026-12-26-utp-cpu/`. They are not part of the published results. No run failed.

**Moving to TCP (`to-tcp-1`): go.** No run was tainted.

| Switch | Counted runs | Median |
| --- | --- | --- |
| Off | 97.7, 97.7, 97.7, 97.8, 97.7 s | 97.7 s |
| On | 63.9, 65.7, 63.7, 63.7, 63.7 s | 63.7 s |

- **1.53x as fast**, over the 1.25x it needed. In all 6 runs with the switch on, warmup included, the peer moved
  once and stayed on TCP, with data from second 28–30. No moved peer closed early, so the log line from step 10
  never appeared, and the second try wasn't needed.
- So the longer wait after the close was enough, which fits the cause found in "The handover, from the source".
- With the switch off, the peer stayed on uTP in all 6 runs. The warmup took 127.8 s, at 34–42 MB/s instead of 51.
  It isn't counted, and the cause is not known.
- Only one Transmission seeder at 20 ms was measured. `to-tcp-2` (other seeders, longer round trips, four
  seeders, and a seeder with few slots) has not been run.

**Fewer acknowledgements (`utp-cpu`): every 4th.** Medians of rounds 1 and 2, repeats included, CPU and packets
per GiB, time for the whole 4 GiB:

| Seeder, transport | Acknowledged | Time | CPU | User | Kernel | Packets in | Packets out | Runs |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| qBittorrent, uTP | every packet | 45.3 s | 9.8 s | 3.8 s | 6.0 s | 779k | 693k | 6, all tainted |
| qBittorrent, uTP | every 2nd | 43.3 s | 8.0 s | 3.8 s | 4.3 s | 763k | 402k | 6, all tainted |
| qBittorrent, uTP | every 4th | 43.8 s | 7.2 s | 3.5 s | 3.7 s | 785k | 228k | 4, 3 tainted |
| qBittorrent, TCP | | 40.3 s | 5.3 s | 1.8 s | 3.5 s | 770k | 375k | 2 |
| Transmission, uTP | every packet | 97.7 s | 9.3 s | 3.8 s | 5.5 s | 800k | 793k | 2 |
| Transmission, uTP | every 2nd | 97.7 s | 8.2 s | 3.7 s | 4.4 s | 819k | 435k | 2 |
| Transmission, uTP | every 4th | 97.7 s | 7.5 s | 3.5 s | 4.0 s | 832k | 247k | 2 |
| Transmission, TCP | | 48.9 s | 5.1 s | 1.8 s | 3.3 s | 770k | 376k | 2 |

- **Every 4th packet uses 27% less CPU with qBittorrent seeding and 20% less with Transmission**, and slows
  neither. Every 2nd saves 19% and 13%. By the rule set before the run, keep every 4th. That is more than the 1 s
  per GiB expected for every 2nd.
- "Tainted" means the seeder's busiest thread went over 75% of a core, so those times are partly the
  seeder's limit, and a small difference in our speed could hide there. The CPU per GiB is ours, and it is steady
  between runs. qBittorrent's thread also works less with fewer acknowledgements: a median of 89% of a core with
  every packet, 81% with every 2nd, and 78% with every 4th.
- From Transmission, 4% more packets came in with every 4th than with every packet, but only 0.2% more bytes. So
  they were smaller packets, not data sent again. Why they were smaller was not looked into.
- The link had no added loss and no competing traffic. For loss and yielding there is only the simulator.

## The yielding test

Suite `yielding` in `bench/src/matrix.ts`: T1's link and seeder (1 Gbit/s, one Transmission, 20 ms), and one TCP
download from elsewhere (iperf3) that shares the client's link. The switch off and on, each with an
acknowledgement for every packet and every 4th. 8 cells, 2 runs each, about 40 minutes.

| Scenario | The other download runs | Question |
| --- | --- | --- |
| `Y1-before` | from second 2, for 60 s: before the signs could hold | Does the client leave the peer on uTP? |
| `Y2-after` | from second 40, for 30 s: after the move, at 26–30 s in step 12 | How much does the other download lose? |

Each run records the other download's rate every second (`flowSamples`), and ours (`peerSamples`). The first 5 s of
the other download aren't counted. Both rounds count: rates are compared, not whole downloads.
`bench/bench.sh yielding "$BENCH_RESULTS"` applies the limits.

**The limits, set on 2026-12-26 before any run:**

- **Y1.** Pass: no peer moves while the other download runs, and it keeps at least 90% of the rate it has with the
  switch off. Otherwise stop.
- **Y2.** Stop: the other download gets under 0.8x our own rate, which is less than a fair half. Pass: it keeps at
  least 80% of the rate it has with the switch off. In between is a **trade-off** for the user: we take a fair
  share, as any TCP download does, but more than over uTP. Runs in which the peer hadn't moved by second 40 don't
  count.
- **Every 4th packet**, with the switch off: the other download keeps at least 90% of its rate with every packet, in
  both scenarios. This decides the acknowledgement default only.

**Expected, so that a result isn't explained afterwards:** Y2 is likely to be a trade-off, since two TCP downloads
split a link about in half, and a held-back uTP download leaves more than that. Y1 is the open question.
The queue on this link holds about 20 ms, so "queuing of 40 ms at most" can't rule a move out. Only
the unsteady rate next to a TCP download can.

**Not covered:** a link with a long queue (over 100 ms), where uTP gives way by delay. There the queuing limit
should prevent the move, which so far only the decision's unit tests and the simulator show.

## The yielding run

2026-12-27, 5:30–6:00 AM PST, engine as of `574aecdd`. 16 runs, none failed, none tainted. Records:
`bench/results/2026-12-27-yielding/`. They are not part of the published results. Two runs per cell, one seeder, one
link: enough to apply the limits, not to give exact shares.

| Question | Result | Verdict |
| --- | --- | --- |
| Y1: does the client stay on uTP next to another download? | 4 of 4 moved, at 32–35 s | **stop** |
| Y2: what does the other download keep after a move? | 73% of its rate, 0.95x ours | trade-off |
| Every 4th packet, switch off | 99% (Y1) and 100% (Y2) of its rate | pass |

- **Y1.** The other download levels off at about 76 MB/s, and our uTP download then holds a steady 43–44 MB/s next
  to it. The decision takes that for a link with room to spare, and moves. So "steady" doesn't mean "alone", and
  neither sign in use (queuing and steadiness) prevented the move on this link.
- The 97% that the other download kept in Y1 flatters the move: it includes about 5 s in which we downloaded nothing
  while moving, and the other download took the whole link. In seconds 45–62, after every move, it had a median of
  71 MB/s, against 79 MB/s with the switch off: about 10% less.
- **Y2.** After a move the two share the link about in half (58 and 61 MB/s in 3 of 4 runs), as expected. With uTP the
  other download had about 80 MB/s, and we had 37–40. In the fourth run it got 51 against our 69, or 0.74x. The
  limit is on the median, so it isn't a stop, but one run was under it.
- **Every 4th packet** left the other download's rate unchanged in both scenarios. With step 12 (20–27% less CPU,
  neither seeder slower), it has now passed everything set for it. The link with a long queue isn't covered.
- One run with the switch off took 130.8 s instead of about 109 s, at 31 MB/s, like the slow warmup in step 12. The
  cause is still not known.

**What another try would need:** a sign that somebody else is using the link. That is a new idea, not a different
threshold, and nothing here shows that one works. It isn't started, and needs the user's yes.

## Findings

From reading code on 2026-12-23. None of it has been tested against a running client.

- `run_outbound` gets a boxed stream (`BoxIo`), so `UtpStream::stats()` is out of reach afterwards.
  Step 3 added `UtpStream::stats_handle()`, and `Link.utp` carries it to the torrent's `Peer` for
  uTP connections we opened. It reads `None` once the connection is gone, and doesn't keep it open.
- `Stats.queuing_delay` is about packets we send. For downloads we need the delay of packets
  coming in. Step 2 added it as `Stats.receive_queuing_delay`.
- Clock drift looks like a slowly growing queue: 100 parts per million add 60 ms in ten minutes.
  Drift moves the two directions' delays apart, and a queue doesn't, so that part is taken out
  once a minute. In the simulator, at 100 parts per million for ten minutes on an empty link, the
  reading stayed at 12 ms or less. With a full queue it read 94–95 ms (the real mean was 83–110 ms),
  and a 256 KiB sender window on a fast link read under 10 ms. So the decision's "little queuing"
  limit should sit well above 12 ms.
- Step 4 is `held_back.rs` in the engine: `Watch::look` takes one `Sample` a second, and
  `TorrentActor::watch_utp` feeds it from `on_tick`. Only peers that could move have a `Watch`
  (uTP, dialed by us, not holepunched, not an SSL torrent's). First values, none tried on a real
  link yet:
  - Two halves of 5 s, whose mean bytes per round trip differ by 5% at most.
  - Within a half, the fastest second is at most a third faster than the slowest.
  - Queuing of 40 ms at most.
  - Requests outstanding for at least two round trips.
  - The disk is behind when more than two pieces, and more than a second's worth, wait to be
    checked and written.
- Any download limit that applies to the torrent rules out a switch, even one far above the
  current rate. That is simple and safe, but people who set a limit never get the faster path.
- An answer comes again every 5 s while the signs hold. After it is acted on (now: logged), the
  peer's `Watch` is dropped, so each connection gets one try. Step 5 must remember it per address.
- Step 5a is `torrent/to_tcp.rs`, behind `SessionConfig::utp_to_tcp` (off, and in no UI or API;
  `apitorrentd --utp-to-tcp` turns it on, a documented option since 2026-12-27). With it off, no peer has a `Watch`.
  - Only peers that download nothing from us (seeds and `upload_only`) move, so that uploads stay
    on uTP.
  - The next peer waits until the last one that moved is unchoked again or gone.
  - The moved peer keeps its connection slot and its totals. It isn't moved again
    (`Peer.moved`), and neither is a later connection to the same address (step 5b).
  - After the peer acknowledges the close, we wait 600 ms more before the handshake (100 ms until step 10).
    Its uTP layer acknowledges before its torrent has dropped the old connection.
- Step 5b remembers how the move went, per address and torrent (`tcp_tries`, 2,000 at most; when it
  is full, no more peers move). A network change forgets it.
  - The rate over uTP (the mean of the last 5 s before the move) is compared with 5 s over TCP, after
    5 s to warm up. It starts over if the peer chokes us or a download limit applies.
  - 1.25 times as fast or more: the next dial tries TCP first, but only while we download.
  - No faster, or unreachable: later connections to that address aren't watched.
  - A peer that shakes hands over TCP and closes before it sends any piece data gets one more try
    over TCP (since step 10). Then it counts as unreachable, and is dialed again at once, uTP first.
- In the loopback test of a network change, the seeder has to drop its old uTP connection by hand.
  Without that, the leecher wasn't connected again within 30 s. Likely cause, not traced: the old
  connection only falls silent, and the leecher comes back from the same address, so it is refused
  as a duplicate.
- libtorrent 2.0.11 looks for duplicates by IP address in `new_connection`. An open TCP connection
  with no handshake shouldn't count as one, because the peer doesn't know its torrent yet.
- Transmission makes a new peer record for each inbound connection when its handshake ends. It
  also has a duplicate check when it learns a peer's listening port.
- `ISSUES.md` lists uTP links failing now and then in the engine tests on Windows. Check there
  before blaming this work.

## Open questions

None. The user answered both on 2026-12-27:

1. Moving to TCP is an option (`apitorrentd --utp-to-tcp`), **off by default**, for people who have the link to
   themselves. Step 7b was a stop: it moves even while another download is using the link.
2. Every 4th packet is acknowledged **by default**. It passed step 12 and step 7b.

## Things not to do

- Don't name machines, domains, or addresses here, in comments, results, or commit messages.
  Describe machines by role.
- Don't open a second handshaken connection to compare speeds.
- Don't switch uploads.
- Don't merge with the switch on by default: step 7b was a stop.
