# WebTorrent peers

Step 22 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/webtorrent`, from `gaps/ssl-torrents`
(`f8c9ec0d`), and joined with `gaps/i2p` (`907e6651`, which has `batch/full-coverage` as of
`1437d601`), so it merges after both.

## Goal

Exchange pieces with peers in web browsers. They are found through WebSocket trackers (`ws://`,
`wss://`), and connected over WebRTC data channels that carry the ordinary peer protocol, in both
directions. No address leaves this computer that the user's network settings keep in.

## The wire, from webtorrent's source

Read 2026-12-23: `bittorrent-tracker` 11.2.3 (`bd09d7c0`), `webtorrent` 3.0.21 (`dd9f8ae0`), and
`@thaunknown/simple-peer` 10.1.2 (`84f7f829`).

- Messages are JSON. Info hashes, peer ids, and offer ids are strings of 20 characters, one per byte
  (so bytes above 127 are two bytes of UTF-8). The server refuses any other length.
- Announce: `{action: "announce", info_hash, peer_id, uploaded, downloaded, left, event, numwant,
  trackerid?, offers: [{offer: {type, sdp}, offer_id}]}`. No event means an update. At most 5 offers
  at a time in the browser client, 10 in the server; none with `stopped` or `completed`.
- The server passes each offer to one other peer, picked at random, as `{action: "announce", offer,
  offer_id, peer_id, info_hash}`. The answer goes back as `{action: "announce", info_hash, peer_id,
  to_peer_id, answer, offer_id}`, and arrives with `answer`, `offer_id`, and `peer_id`.
- Every announce without an answer gets `{action: "announce", info_hash, complete, incomplete,
  interval}`, `stopped` included. The interval is 2 minutes by default. A failure is `{"failure
  reason", info_hash}`, or without a hash when the message couldn't be read.
- **The server ties a connection to the first peer id it hears on it**, so one connection serves one
  peer id.
- An offer lives 50 seconds.
- No trickle: the SDP has every candidate. The side that offers creates the one data channel,
  ordered and reliable, with binary messages.
- **Both sides send their BitTorrent handshake at once** when the channel opens. No encryption of
  BitTorrent's own: the channel is DTLS.
- When a peer id is already connected, the new connection is the one that goes.

## The library

**str0m 0.26** (2026-11-22; MIT or Apache-2.0; about two million downloads in 90 days). It does no
input or output: we give it datagrams and send what it returns. That is the reason for it. Every
socket, every address offered, and every address sent to is ours to choose, which is what the rules
on leaks need. It uses the same cryptography library as rustls does here, so nothing else is linked in.

| Looked at | Why not |
| --- | --- |
| `webrtc` 0.21 | Opens its own sockets and gathers addresses itself |
| `datachannel` 0.16 | C++ (libdatachannel), MPL-2.0, sockets of its own |
| `libwebrtc` 0.5 | Google's whole library, with a very large C++ build |

Costs, measured on a Linux runner (release build, without the web UI): the program grows by 4.0 MB,
from 156.8 to 160.8 MB (3.4 MB when stripped). With no torrents, its own memory (`RssAnon`) goes from
15.2 to 15.4 MB, about as much as runs differ. A connection's state is about 20 KiB, and a torrent
without WebSocket trackers has none.

## Decisions

1. **One UDP port.** WebRTC uses the peer port that uTP uses. The first bytes of a datagram tell them
   apart (`looks_like_stun` in `apitorrent-utp`). One port is mapped and forwarded, and the interface
   binding holds for it as it does for uTP.
2. **We write our own SDP** (`apitorrent-rtc/src/sdp.rs`), with only the addresses we were given, and
   read others' with a small parser of our own.
3. **What an offer or answer names**: the public address we already know (from trackers, port
   mapping, or peers) with the peer port, and a public address of the interface itself. A LAN address
   only when the tracker itself is on the LAN. Nothing else, so an interface that is not in use is
   never named.
4. **With any proxy, WebRTC is off**, for peers, for trackers, or forced: UDP from the browser side
   can't go through it. WebSocket trackers are then listed as unused, and nothing connects to them.
5. **SSL torrents don't use it.** Their peers must show the publisher's certificate, which a
   browser's data channel has no way to show.
6. **Torrents that are only on I2P don't use it**: it is UDP straight to the peer. One that is on
   both networks uses it on the ordinary one. A WebSocket tracker on I2P is never used.
7. **Private torrents** use their own WebSocket trackers and nothing else. Addresses met over WebRTC
   never go into peer exchange, and are never dialed.
8. **No STUN server unless the user names one.** No TURN. See "Questions".
9. **Limits.** SDP 16 KiB, tracker messages 64 KiB, 5 offers per announce, 50 seconds per offer, 25
   seconds to connect. Of the addresses a stranger names, at most 8 are tried, and 2 with one IP. The
   session takes at most 24 offers at once, and 10 a second, of which one torrent gets 4. That is a budget of its own, so that
   strangers can't use up the one for connections we open ourselves, nor the 24 places for peers that
   took our offers. The torrent is
   asked first whether it wants the peer. An address that isn't public is never tried unless the tracker
   is on the LAN, so a stranger can't point us at a router. Blocklists and bans are checked for every
   address before anything is sent there.
10. **What we know of our public address goes when packets leave from elsewhere.** Bound to an
    interface, the network says when it changes. With any interface, a VPN that comes up changes the
    way out without a word. The address packets leave from is compared before anything is learned or
    offered, so the address from before isn't told to a tracker over the VPN.
11. **When we have the same peer over TCP or uTP too**, that connection stays: it costs less.

## Where it is

- `crates/apitorrent-rtc`: offers, answers, and a data channel as a byte stream.
- `crates/apitorrent-tracker/src/ws.rs`: the tracker's side. One connection per tracker and peer id,
  shared by its torrents, opened again after 10 to 20 seconds and then ever later.
- `crates/apitorrent-engine/src/webrtc.rs`: the two together, for torrents and for magnet links.

## Steps

- [x] Data channels over a shared UDP port (`890e2ed7`)
- [x] WebSocket trackers (`594c0c56`)
- [x] Engine: addresses, the hub of each interface, announces, connections, and magnet links
      (`2cdcf0d4`)
- [x] Settings, API, web UI, translations, docs, README, `features.json` (`e274bf75`)
- [x] Leak tests: a proxy, a bound interface, and what an offer names (`a59ea4b2`)
- [x] Joined with step 20
- [x] Transfers with webtorrent 3.0.21 in headless Chromium 161, both ways, over a
      `bittorrent-tracker` 11.2.3 of our own
- [x] Binary size and idle memory, measured
- [x] A review of the leaks and of what strangers can do: 14 findings, all fixed (`dcc0ebf8`).
      A second one of the fixes: 6 more, all fixed. A third one of those: 5, none serious, all fixed
- [x] The Network page and a torrent's peers and trackers, looked at in a headless browser with mocked
      answers: light and dark, 1280, 390, and 320 px, English and German. Two layout fixes
- [x] Full CI on the joined branch (`e6219e0b`), with the leak tests seeing WebRTC:
      [51339344971](https://github.com/cinderblock/apitorrent/actions/runs/51339344971). Again on
      `dc8e806b`, on Linux, Windows, and macOS:
      [51370841911](https://github.com/cinderblock/apitorrent/actions/runs/51370841911)

## Checked with a real browser

2026-12-23, in a throwaway [CI job](https://github.com/cinderblock/apitorrent/actions/runs/51327322735)
on Linux, with a debug build of the daemon, 24 MiB of random data, Chromium's own hiding of addresses
(mDNS) left on, and no STUN server on either side. The data was the same each time.

| | With the connection's start |
| --- | --- |
| apitorrent seeds, the browser downloads | 6.2 MiB/s |
| The browser seeds, apitorrent downloads from a `.torrent` (it took our offer) | 6.0 MiB/s |
| The browser seeds, apitorrent downloads from a magnet link (we took its offer) | 4.7 MiB/s |
| Turned off | The tracker heard nothing, and is listed as not used |

Both were on one machine. A browser behind NAT, Firefox, and Safari weren't tried.

## Findings

- Two apitorrents can't have two WebRTC connections between the same pair of ports: datagrams are
  sorted by address once DTLS runs.
- A struct literal keeps the locks its fields take until it is complete. `new_uplink` held the
  proxy's lock that way while `webrtc()` asked for it, and every session with WebRTC on hung at its
  start. `common()` asks first.
- "Has no socket address" meant "is on I2P" in step 20's peer exchange. A WebRTC peer has none
  either, and would have been sent I2P addresses. `PeerAddr::is_i2p` asks what is meant.
- With full debug info, the Linux CI job ran out of disk space ("No space left on device") once
  this crate and its tests were added. CI now builds with line numbers only.
- A connection opened only to see its local address was closed again before the announce came. It now
  waits 10 seconds for one.

- A `stopped` overtook the `started` before it: that one waits for the peer port and maybe for STUN.
  The tracker then had a stopped torrent for good. Each announce carries a token now, which stopping
  ends at once.
- Not reporting the announces that were given up was wrong: one given up while a private torrent moved
  to another interface left its tier "in flight" for good. Every announce has a number now and is
  always reported, and only the tier that waits for that number listens.
- A WebSocket tracker knows a peer by its id, whatever the connection. So the end of an old connection,
  or the goodbye of another entry of the torrent, also ends what was announced over a new one. The
  goodbye goes first now, and the entry that stays is announced again.
- Comparing the address packets leave from only when it is used wasn't enough: a session that starts
  offline has nothing to compare with. It is looked at every 5 seconds now, and every second while
  offline.
- A tracker that refused a torrent, or didn't answer, gets no `stopped` when it is taken off the list.
  Its connection stayed and went on to bring peers. What the announcers don't use any more is now
  ended by comparing (`Post::only_at`).
- The leak test never saw WebRTC ("never seen: PeerWebRtc/IPv4"), for two reasons of its own. Its
  internet used documentation addresses, which `may_try` refuses. And its seeding peers can't look up
  names where they run, so they never joined the WebSocket tracker, and the daemon had nobody to meet.
  They announce by address now, and that torrent has no web seed: it arrives over WebRTC or not at all.
- Then torrents sometimes met nobody for two minutes after a VPN came back. Our test tracker hung up on
  whoever sent a ping, which we do every minute, and the seeding peers were away for 10–20 seconds each
  time. It answers pings now, as real trackers do. What stays true: an announce that finds nobody is
  only repeated when the tracker's interval is over, 2 minutes by default.
- The leak test's hangs in CI were a deadlock in the engine, older than WebTorrent (since `d0f8ee18`,
  2026-12-20). `SkeyIndex::lookup` kept the table of keys locked while it waited for the torrents: a
  guard made inside an expression lives to the end of the whole expression. `add_torrent` and
  `unregister` lock them the other way around. Stack dumps show both sides stuck. Repeating the test's
  start hung 43 times in 563 ([run](https://github.com/cinderblock/apitorrent/actions/runs/51364904511)),
  on the code before and after the third review alike. Fixed in `dc8e806b`, with a test that
  fails without it. Since then none of 915 repeated starts and none of 24 full runs hung
  ([run](https://github.com/cinderblock/apitorrent/actions/runs/51370811393)). The two hangs noted in
  `ISSUES.md` before left no stacks, so that they were this one is likely, not shown.
- The repeats also found what isn't WebTorrent's either: when the server stops, a DNS or tracker answer
  that comes just after is refused around the VPN. About 1 run in 240, on master too. Fixed on
  `fix/stop-leak`: step 11 of `plans/bind-interface.md`.
- **A WebRTC goodbye could get lost.** `carries_bytes_over_a_bad_line` failed once on Windows
  ([run](https://github.com/cinderblock/apitorrent/actions/runs/51392903441), first attempt). DTLS
  sends `close_notify` once and never again, so without it the other side kept the connection until
  20 seconds after its checks failed. It is sent three times now. With one, the same failure came
  back in 1 of 1,032 runs on Windows; with three, in none of 7,638 on Windows and Linux
  ([run](https://github.com/cinderblock/apitorrent/actions/runs/51409152039)).
- **With any interface and a VPN for IPv4 only, IPv6 still leaves by the ordinary connection**, and an
  offer names that address, as trackers and the DHT see it too. Choosing the VPN's interface in the
  network settings prevents it for everything.

## Questions

1. **On by default?** Recommended: on. Nothing is contacted unless a torrent lists a WebSocket
   tracker. Then the tracker and the peers it picks learn the public address, as with any other
   tracker. It is off with a proxy, and costs next to nothing while unused.
2. **A STUN server by default?** Recommended: none. Without one, a browser behind NAT still reaches us
   when our port is open, which is the usual case for a server. When our port is closed, STUN would
   let more browsers connect, but a company we'd have to pick would see the address of every user.
   The setting takes a server of the user's choice.

## Not to do

- No public trackers or swarms in tests.
- Don't rebase onto `origin/master`: the commits of steps 20 and 21 would get new hashes.
- No TURN server of anyone's.
