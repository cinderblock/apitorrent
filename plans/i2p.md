# Torrents over I2P

Step 20 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/i2p`.

## Goal

Torrents over I2P, through the SAM interface of an I2P router the user already runs (i2pd or
the Java router). An I2P torrent never touches the ordinary network, unless the user mixes the
two for that torrent.

## Decisions

- **I2P is an uplink** (`crates/apitorrent-engine/src/uplink.rs`), beside the network
  interfaces. A torrent already does everything through the uplinks its route has, and holds a
  lease on each. An I2P torrent's route has the I2P uplink and nothing else, so the DHT, local
  discovery, incoming connections, and port mapping of the other uplinks can't find it, and
  nothing has to remember to skip it.
- **The I2P uplink's `Net` refuses every ordinary socket and lookup**, up or not. Code that
  forgets about I2P fails instead of leaking.
- **A peer is a `PeerAddr`**: an IP address and port, or the hash of an I2P destination. Bans
  and reputation go by `PeerHost`. An address is no larger than a `SocketAddr`, so ordinary
  peers cost the same.
- **Which networks** is a choice per torrent and space (`Via`): the ordinary network, I2P, or
  both. When the user doesn't say:
  - every tracker is `.i2p`: I2P, whether or not I2P is turned on. It waits, and says why.
  - some are, and I2P is turned on: I2P. The ordinary trackers aren't used.
  - some are, and I2P is off: the ordinary network. The `.i2p` trackers aren't used.
  - none: the ordinary network.
  Torrents from before this change stay as they are.
- **Mixed torrents have an I2P address of their own**, one for all of them. The same address as
  the I2P-only torrents would tie those to our IP address. The same goes for a torrent one
  space has over I2P and another over the ordinary network, and for one that has been on the
  ordinary network before: whoever saw it there could link the address it uses now.
- **Nothing tells who we are**: a random peer id without a client name, no client name, port, or
  `yourip` in the extension handshake, and the user agent of I2P's own HTTP proxy.
- **No BitTorrent encryption over I2P**: I2P encrypts end to end already, and its clients don't
  speak it.
- **Names ending in `.i2p` are never looked up in DNS**, for any torrent or request.
- **The destination's keys** are stored beside the other secrets and survive a restart.
- **Left out: I2P's DHT.** The I2P project calls its description preliminary and subject to
  change. It needs streams and two kinds of datagram on one destination, which is SAM 3.3's
  primary sessions. The project's page says i2pd doesn't have them, though i2pd's current source
  has code for them. A magnet link needs a tracker, or a peer added by hand.
- **Left out: UDP trackers over I2P**, for the same reason (datagrams).

- **Two addresses, brought up when needed.** *Alone* is for torrents that are only on I2P,
  *mixed* for the rest. Once up, each stays up.
- **Totals.** Bytes over I2P don't count in what we tell ordinary trackers, and the other way
  around. A tracker is only announced to over its own network; one that isn't used is listed as
  such (`TrackerInfo.unused`).
- **Peer exchange stays on its network**: `i2p_pex` with I2P peers, `ut_pex` with the others.
- **I2P dials have their own limit** (32 at once for each address, 16 for one torrent), since
  each can take over a minute.
- **The router's connection.** One on loopback is reached directly. Any other goes over the
  server's network interfaces, so it fails closed like the rest. Never through the proxy. Force
  proxy doesn't turn I2P off.
- **Bring-up**: keys are loaded, or made and saved before going online. Damaged keys are
  reported, never replaced. Tries again after 5 seconds, up to every 2 minutes.
- **Stored** as `torrents.network` (migration 37: 0 ordinary, 2 both, 3 I2P after having been on
  the ordinary network, anything else I2P). Keys
  in `meta` (`i2p_keys`, `i2p_keys_mixed`), left out of backups: a backup restored on another
  server gets new addresses there.
- **API**: `Settings.i2p`, `SessionStats.i2p`, `TorrentSummary.network`, `AddTorrentRequest.network`,
  `TorrentPreview.network`, watch folders' `network`, `PUT /torrents/{id}/network`. Not in bulk
  edits. A settings update without `i2p` keeps what is stored.
- "Trackers for new torrents" only gives I2P-only torrents its `.i2p` ones. A newer version
  added beside a torrent on I2P gets its network.

## Every way a torrent talks to the network

Each one gets a test that an I2P torrent doesn't use it over the ordinary network.

1. HTTP and HTTPS trackers: announce, scrape, and the `stopped` at the end
2. UDP trackers
3. Name lookups for trackers and web seeds
4. Outgoing peers, TCP
5. Outgoing peers, uTP
6. Incoming peers, TCP and uTP: the torrent isn't there for them
7. DHT: announce and lookup, for torrents and for magnet links; the `PORT` message
8. Peer exchange, both ways
9. Local discovery
10. Holepunching
11. Web seeds
12. Port mapping (the peer port's, not a torrent's)
13. Fetches of the torrent's own URLs
14. Peers added by hand, and those in a magnet link
15. Tracker plugins, which look a torrent up on its tracker's website: never asked about a torrent
    that is only on I2P. The same goes for cross-seeding, which asks indexers through search
    plugins. Other plugins, and programs the user runs on events, do what the user
    set them up for, and may tell others about any torrent.

## Steps

1. [x] The seam: `PeerAddr`, `PeerHost`, `Transport`; pushed (`2cd31283`), coordinating thread told
2. [x] `apitorrent-i2p`: names, SAM client, stand-in router for tests
3. [x] Engine: the I2P uplinks, `Via`, trackers, peers in and out, peer exchange, magnet links
4. [x] Leak tests
5. [x] Core, database, API: settings, keys, the choice per torrent, status, bans, peers by hand
6. [x] Web, translations, qBittorrent-compatible API
7. [x] Docs, `features.json`, OpenAPI, README, text review
8. [x] A real transfer through i2pd in a container on the build host (2026-12-23 2:15 AM PST)
9. [x] Clean up, report; merged into `batch/full-coverage` (`d911c740`)

## Findings

- 2026-12-23: libtorrent (RC_2_0) keeps one session for everything, with a new destination each
  start, 3 tunnels each way of 3 hops, `SIGNATURE_TYPE=7`, and `i2cp.leaseSetEncType=4,0`. It
  takes a torrent with any `.i2p` tracker for an I2P torrent.
- qBittorrent 5.3.1 has one setting for the whole client that lets I2P torrents use ordinary
  peers too. Its defaults are the same 3 tunnels of 3 hops, and `127.0.0.1:7656`. Its web API
  gives an I2P peer `i2p_dest` (the whole `.b32.i2p` name) and no `ip` or `port`; our plugin
  does the same.
- BiglyBT's I2P Helper plugin has separate tunnels for mixed torrents, as we do. It has a router
  of its own, or uses one through I2CP. It can put ordinary torrents on I2P by itself; we leave
  that to the user, for each torrent.
- The I2P project asks clients for one session, or two at most, that live as long as the
  program, and not to give up on a connection before a minute.

- 2026-12-23 2:11–2:15 AM PST (10:11–10:15Z): a real transfer over the I2P network, on
  the build host. Two daemons, each with an i2pd of its own, in a Docker network with no way out;
  only the routers were on the internet. The tracker was a small one behind an I2P address.
  - 3 MB found through the tracker: 122 kB/s on average, finding the peer included. 1 MB from a
    magnet link with a peer added by hand: 44 kB/s.
  - A new router was ready after 30 s; each daemon had its address 8 to 31 s after asking.
  - The daemons' only connections were to their own router. The tracker saw a random peer id,
    port 6881, our I2P address, and nothing else about us.
  - With the router stopped, the state was `problem` at once. Back up, and after a restart of the
    daemon, it had the address it had before. Right after such a restart i2pd still held the old
    session (`another program uses this I2P address`), and the next try worked.
  - i2pd closes the other waiting `STREAM ACCEPT`s whenever one gets a connection. We ask again
    a second later, and the one that got it asks again at once.
  - The daemon doesn't start in such a network with local discovery on; see `ISSUES.md`.
- 2026-12-23 8:12–8:14 AM PST (16:12–16:14Z): the same transfer again, with `batch/full-coverage`
  at `37cd1dbb` (a debug build), i2pd 3.0.0, and the same script. Passed at the first try: 3 MB by
  the tracker at 104 kB/s, 1 MB by magnet link at 49 kB/s, finding the peer included. The daemons
  were connected only to their own routers. After the router's restart, and after the daemon's,
  the address was the one from before.
- 2026-12-23: an independent review found no way from an I2P-only torrent to the ordinary
  network. It did find that a torrent moved from the ordinary network to I2P, or whose other
  entry was paused, went on at the *alone* address, which linked that address to our IP address.
  Fixed: it keeps to the *mixed* one. Also fixed: requests under way outlived a move to I2P; a
  router that vanished without closing its connections was taken for a working one; made-up peers
  could fill the dial limit; and a few smaller ones.
- 2026-12-23: a second review, of those fixes, found narrower ways to the same link: a hybrid
  torrent that one space has by its v1 hash and another by its v2 hash; a magnet link to I2P for
  a torrent another space already has, which went by that torrent's trackers; requests of a magnet
  link that was moved while they were under way; and limits that both addresses shared. All fixed.
- 2026-12-23: merging with cross-seed search made a new leak: it would have asked indexers on the
  ordinary network about torrents that are only on I2P. It never searches for those now. The
  same question is worth asking of every later feature that names a torrent to somebody.
- What remains: a torrent added on I2P that later goes on the ordinary network, because its user
  moves it or another space adds it, was seen at the *alone* address until then. The UI warns
  before the first. A torrent that is removed and added again is a new one.

## Open questions

1. A router in another container or on another machine isn't reachable while torrents are bound
   to a VPN's interface, since its connection is bound too. Recommended: leave it so. An
   exception would be a way around the binding, and the connection isn't encrypted.

## Things not to do

- Don't install a router on the Windows machine.
- Don't build anything for steps 21 and 22 beyond the seam.
