# apitorrent architecture

apitorrent is a download server: torrents first, and files from links and Usenet beside them. It takes the
best features of existing clients, without being held to their old decisions, and adds new ones
for the communities that use them. It has its own Rust BitTorrent engine, a native desktop app (Tauri), and a full web
UI. The daemon, the desktop app and the web UI share one API and one security model.

This document describes the target design. `plans/` tracks what is built so far.

## Goals

1. **A core you can trust for years.** It is correct, survives crashes, and stays fast with
   10,000+ torrents. State is never lost on power failure.
2. **Every UI is a client of one API.** The web UI, the desktop UI, the CLI and plugins all
   go through the same versioned API. The desktop app can embed the core, or act as a thin
   client to a remote daemon.
3. **Secure by default.** It never accepts an unverifiable certificate. Passkeys are the
   primary login. Plugins are sandboxed, and get only the capabilities you grant them.
4. **Files are first class.** A file belongs to the library, not to one torrent. Several
   torrents can share it, and one can keep seeding after a newer pack supersedes it.
5. **Automation is first class.** Plugins provide sources such as feeds, release watchers
   and scrapers. The core provides rules, retention and distribution to other instances.
6. **Windows, macOS and Linux all get full support**, without WSL.

## Process model

```
           ┌──────────────────────────────── apitorrent-core ────────────────────────────────┐
           │  TorrentRegistry · Queue · Rules · ContentLibrary · Feeds · Distribution        │
           │  EventBus (revisioned state store)          Persistence (SQLite, WAL)           │
           │                              │                                                  │
           │                     apitorrent-engine (pure Rust)                               │
           │   session · peer wire (sans-IO) · picker · choker · storage · trackers · DHT    │
           └──────────────────────────────┬──────────────────────────────────────────────────┘
                                          │
                                  apitorrent-server (axum)
                 HTTP API + WebSocket sync · auth · static web UI · optional TLS/ACME
                                          │
     ┌──────────────────┬─────────────────┼────────────────┬──────────────┬────────────────────┐
apitorrentd        desktop app       web UI (browser)     CLI      TS plugins (V8      external tools
(headless       (embedded core, or                                  isolates,           (scoped API
 daemon)         thin client to a                                   in-process)          tokens)
                 remote daemon)
```

- **`apitorrentd`** is the headless daemon. It runs as a systemd service, a Windows
  service, a launchd agent or a container.
- **The desktop app** runs in one of two modes, chosen per profile:
  - **Local**: the core runs inside the app process. The app can also serve the web UI and
    API on the LAN, like a daemon.
  - **Remote**: a thin client to one or more daemons. Path mappings let you open remote
    download folders in Explorer, Finder or your file manager (see "Remote file access").
- **The web UI** is the same frontend as the desktop app, built once. Release builds of the server embed it (`apitorrent-webui`).
  Desktop-only features, such as revealing a file in Explorer, are behind a capability
  check (`isDesktop()` in `web/src/desktop/`), and live in that directory.

### The desktop app (built in M7)

- **The webview never talks to the network.** It loads only the bundled UI (navigation
  elsewhere opens the default browser). Every API call goes through a Tauri command and
  the sync WebSocket through a Tauri channel, so Rust does the TLS (with the profile's
  trust setting) and adds the API token, which JavaScript never sees. The web app has one
  seam for this, `web/src/api/transport.ts`.
- **Remote mode signs in as a paired device (or with a scoped API token), not a
  passkey.** A passkey's relying party must be the page's own host, and the app's page is
  `tauri.localhost`. Loading the daemon's origin instead would put TLS in the webview's
  hands (so pinned keys and private CAs couldn't work), would need IPC for a remote
  origin, and still fails on macOS (WKWebView allows WebAuthn only for an app's signed
  Associated Domains, which can't name every user's server) and Linux (WebKitGTK has no
  WebAuthn). So the app pairs (see "Device pairing"): the approval happens in the user's
  own browser, on the daemon's origin, where passkeys work. The credential (or a pasted
  API token) is kept in the OS keychain (`keyring`); the page never sees it, nor the poll
  secret (`pairing.rs`).
- **Native dialogs come from Rust.** The folder picker (`tauri-plugin-dialog`) is reached
  only through the app's own `pick_folder` command; the page has no plugin permissions.
  `save_torrent` saves the `.torrent` of a torrent, or several in a zip: it fetches the file
  itself, only from those API paths, and writes it where the user says.
  The folder picker is offered for local paths only: Local mode's folders, path mappings, and the Add
  dialog's folder in Local mode (where the server's paths are this computer's).
- **Local mode** runs the core in the app process and talks to it through
  `apitorrent_server::Embedded`: requests go straight through the router, the sync socket
  over an in-memory HTTP connection, and nothing listens on a port. Such requests carry a
  marker type no network request can, and are the machine's owner. Serving the UI on the
  LAN starts a normal listener next to it, with the daemon's rules.
- Profiles (`profiles.json`, atomic writes) are Remote (URL, trust, path mappings) or Local
  (folders, peer port, optional LAN listener). The window closes to the tray; a second
  launch hands its arguments (magnet links, `.torrent` files) to the first; finished
  downloads raise a notification.
- `apps/desktop/src-tauri` is a workspace member but not a default member, so plain
  `cargo build`/`cargo test` skip Tauri.

## Crates and packages

| Path | Role |
|---|---|
| `crates/apitorrent-bencode` | A strict, depth-limited, zero-copy bencode codec. Fuzzed (see `fuzz/`). |
| `crates/apitorrent-metainfo` | `.torrent` and magnet parsing for v1, v2 and hybrid torrents. Info-hashes, file trees, merkle trees, path sanitising, torrent creation. |
| `crates/apitorrent-wire` | The sans-IO peer wire protocol: handshake, messages, extension protocol. Pure state machines, no sockets. |
| `crates/apitorrent-mse` | Message Stream Encryption (MSE/PE): sans-IO initiator and receiver handshakes, and `MseStream` over any async byte stream. |
| `crates/apitorrent-utp` | uTP (BEP 29) with LEDBAT congestion control: a sans-IO connection, a socket multiplexer and tokio streams. |
| `crates/apitorrent-rtc` | WebRTC data channels as byte streams (`str0m`, sans-IO): offers and answers that name only the addresses they are given, on a UDP port shared with uTP. |
| `crates/apitorrent-engine` | The engine: session, peer manager, piece picker, choker, storage, announce scheduling, LSD/PEX, rate limiting. Runs connections over TCP, uTP, or WebRTC, encrypted or not, and drives the DHT. |
| `crates/apitorrent-tracker` | Tracker clients: HTTP/HTTPS (strict TLS through the OS trust store) and UDP (BEP 15), announce and scrape, direct or through a proxy, and WebSocket trackers for WebRTC peers. A small WebSocket tracker for tests is behind the `testing` feature. Pure codecs plus a shared async client. |
| `crates/apitorrent-fetch` | Downloads that aren't torrents: one file over HTTP(S), resumed, throttled, and checked, with credentials that stay with their server. No database and no queue. See "Files from links". |
| `crates/apitorrent-transfer` | One large file from another apitorrent over several connections: how many are worth it, which part each one gets, and what comes first. No network and no disk of its own. See "Several connections for one file". |
| `crates/apitorrent-usenet` | Usenet: reading NZB files, decoding yEnc, an NNTP client (strict TLS, direct or through a proxy), a pool of connections to several servers, and downloading and placing the files of a post, as a backend of `apitorrent-fetch`. A stand-in news server behind the `test-server` feature. |
| `crates/apitorrent-netif` | The sockets and name lookups of everything torrents send: unbound, or pinned to a network interface and failing while it is down or not in use. |
| `crates/apitorrent-i2p` | Names and keys on I2P, and a client for the SAM interface of an I2P router: our address there, streams to peers, and streams from them. A stand-in router and tracker behind the `testing` feature. |
| `crates/apitorrent-proxy` | Outgoing connections through SOCKS4/4a, SOCKS5 (`tokio-socks`) and HTTP `CONNECT`, and SOCKS5 UDP associations. Test proxy servers behind the `testing` feature. |
| `crates/apitorrent-dht` | The Mainline DHT: BEP 5, 32 (IPv6), 33 (scrape), 42 (secure IDs) and 43 (read-only). A sans-IO node plus a tokio driver; persistence as opaque bytes the core stores. |
| `crates/apitorrent-log` | Logs in memory: the ring that plugins' logs and the server's own share, and taking secrets out of the server's. |
| `crates/apitorrent-types` | Shared domain and API DTO types. Exported to TypeScript. |
| `crates/apitorrent-core` | Orchestration: registry, persistence, queue, labels, tags, seed limits, content library, the event store, and automation (candidates, rules, aliases, channels and subscriptions). |
| `crates/apitorrent-auth` | Users, passkeys (WebAuthn), optional passwords (Argon2id), sessions, scoped API tokens, device pairing. |
| `crates/apitorrent-webui` | The built web UI, compiled into release binaries (`embed` feature) with brotli and gzip copies and ETags. |
| `crates/apitorrent-server` | axum HTTP/WS API, static web UI, TLS (rustls), ACME. |
| `crates/apitorrent-client` | A Rust client for the API with strict TLS and certificate pinning. Used by the desktop thin client and the CLI. |
| `crates/apitorrent-plugin-api` | The plugin contract without V8: manifests, capabilities and their expansion, network grants, the settings-schema subset, and the `AppApi` (core implements), `PluginService` (host implements, server calls) and `SourceFetcher` (host implements, core's rules call) traits. |
| `crates/apitorrent-plugins` | The plugin host on embedded V8 (`deno_core`): one isolate per plugin, capability-checked ops, curated globals, the plugin lifecycle. Only it and `apitorrentd` link V8. |
| `crates/apitorrent-unpack` | Finds the archives in a list of files, and reads and unpacks RAR, ZIP, 7z, and tar archives that come from strangers. See "Archives, read in place" and "Unpacking archives". |
| `crates/apitorrent-mount` | The finished files as a read-only folder for other programs, through FUSE. See "The read-only folder". |
| `crates/apitorrent-dlna` | What TVs speak, without I/O: SSDP, device and service descriptions, SOAP, DIDL-Lite, and search. See "Media for TVs, and between servers". |
| `crates/apitorrent-remux` | MKV films as MP4, without decoding, without I/O, and without the whole film: any part of the MP4 is made from the part of the MKV it comes from. |
| `crates/apitorrent-tv` | The media server that TVs find, on the interfaces that were chosen. What it shows comes from a `Library`: the daemon's core, or the one server of `apitorrent-dlnad`. |
| `crates/apitorrent-media` | What TVs see besides a server's own media: other servers, the copies of what plays from them, and covers on disk. `Everything` puts it together with the server's own (`Own`). |
| `crates/apitorrent-http` | What the HTTP servers share: listeners that come and go and can outlive the process, and files sent whole or in parts. |
| `crates/apitorrent-disk` | Reading and writing at a place in a file, sparse files, and free space. |
| `crates/apitorrent-quic` | Large files between two servers over QUIC (UDP): pieces on streams of their own, a pinned key, and a congestion control for lines that lose packets. See "Media for TVs, and between servers". |
| `crates/apitorrent-update` | The daemon's signed self-updates: the compiled-in update key, the latest published GitHub release, the signed manifest, download, verify, swap and restart. See "Updates". |
| `crates/apitorrentd` | Daemon binary. |
| `crates/apitorrent-dlnad` | The media server for TVs on its own, for one apitorrent server elsewhere: a config file, and no core, database, API, or web UI. |
| `crates/apitorrent-cli` | The `apitorrent` command, which controls a server through its API. `apitorrentd` started under the name `apitorrent` is the same command. |
| `apps/desktop` | Tauri 2 app. |
| `web/` | The web UI (TypeScript, React, Vite, Bun), shared with the desktop app. |
| `packages/plugin-sdk` | `@apitorrent/plugin-sdk`: types, a `bun test` harness and a build script for plugin authors. |
| `plugins/` | First-party plugins: `rss`, `ubuntu-releases`, `qbittorrent-api`, `sabnzbd-api`, `cloudflare-dns`, `remote-add`, `notifications` and `torznab`; planned: Raspberry Pi images. Release daemons embed them (the `first-party-plugins` feature). |

## Engine

### Choice: our own Rust engine

Decided 2026-11-06. libtorrent was the first choice. We dropped it because the features that
set apitorrent apart, packs and shared files above all, depend on owning the storage layer.
In libtorrent that means a custom `disk_interface` written in C++, across an FFI boundary.

| Option | Verdict |
|---|---|
| libtorrent through cxx | Proven, but the storage work would be in C++ behind FFI, and the Windows build needs Boost. Rejected. |
| Fork rqbit's `librqbit` | Its session and storage design is sequential-only, with no encryption and partial v2 support. We'd rewrite exactly the parts we forked it for. Rejected as a base. |
| **Our own engine, reusing leaf crates** | We own the session, peer manager, picker, choker and storage. We meant to depend on proven, separable crates (rqbit's DHT, uTP, UPnP and LSD crates, Apache-2.0) once each one passed evaluation; the DHT and uTP crates didn't (see the bootstrap plan's findings), so those are our own. **Chosen.** |

Dependencies beat forks: we keep getting upstream fixes. If a leaf crate needs changes, we
propose them upstream (each post needs the owner's approval), or vendor a fork with its
licence notices intact.

### Design principles

- **Sans-IO protocol core.** The wire protocol, the per-torrent state, the picker and the
  choker are deterministic state machines. They take events (bytes received, timer fired,
  disk write finished) and return actions (send, connect, read, write). A thin tokio layer
  does the I/O. This makes the hard parts unit-testable, and allows **deterministic network
  simulation**: thousands of virtual peers, packet loss and churn, reproducible from a
  seed, all inside `cargo test`.
- **Storage is ours.** A storage layer built on placements (see "Content library")
  replaces "a torrent owns its save path". The write path stages every piece and verifies
  its hash **before** any byte lands in a file another torrent shares. This removes the
  corruption hazard that cross-seed and qui warn about.
- **Never trust the network.** Every parser has length and depth limits and a fuzz target.
  No panics on peer input; a misbehaving peer costs us only its connection.
- **Interop is tested, not assumed.** CI runs the engine against libtorrent (qBittorrent-nox),
  Transmission and rqbit in containers: download from each, seed to each, v1, v2 and hybrid,
  TCP and uTP, with and without encryption.

### Feature scope

| Area | BEPs / features |
|---|---|
| Core protocol | BEP 3, 6 (fast), 10 (extension protocol), 20 (peer id), 21 (partial seeds: `upload_only` in the handshake and libtorrent's `upload_only` message), libtorrent's `lt_donthave` |
| Metadata | BEP 9 (magnet metadata), 12 (multitracker), 47 (pad files, attributes), 52 (v2, hybrid), 53 (magnet file selection) |
| Discovery | BEP 5 (DHT), 11 (PEX), 14 (LSD), 15 (UDP tracker), 23 (compact), 7 / 32 (IPv6), 48 (scrape) |
| Transport | TCP, BEP 29 (uTP), WebRTC data channels (WebTorrent), BEP 55 (holepunch), MSE/PE encryption, TLS for SSL torrents, SOCKS4/SOCKS5/HTTP proxy, IPv6 |
| Data | BEP 19 (webseeds), 17 (HTTP seeds). Not BEP 30, the superseded v1 merkle extension. |
| Picking | rarest-first with availability tracking, priorities, sequential and streaming deadlines, first and last pieces first, endgame |
| Choking | tit-for-tat with optimistic unchoke, a rate-based seed choker, upload slots (per session, or per torrent), BEP 16 super-seeding (libtorrent's non-strict mode: a peer gets a new piece once it has one it was shown) |
| NAT | UPnP IGD, NAT-PMP / PCP |
| Limits | global, per-torrent and per-peer-class rate limits, connection limits, scheduling |
| Later | I2P, share mode |

**Ports.** The peer port (TCP, and UDP for uTP) and the DHT's UDP port are picked at random
from 20000–48999 on the first start, checked free, and stored in the settings
(`peerPort`, `dhtPort`), so a port forward keeps working and another client on the same
machine, which most likely holds 6881, is never in the way (`apitorrent_core::ports`). A
stored port that is taken at start is replaced, with a warning. `--peer-listen`,
`--dht-port` and a desktop profile's port override them and aren't stored; a change in
Settings applies on restart. The peer port listens on IPv4 and IPv6 alike (`0.0.0.0` and
`[::]` by default; `--peer-listen` takes a comma-separated list, all on one port): one
socket per family, the IPv6 one IPv6-only on every OS, for TCP and for uTP, the way the
DHT has a node per family. A port picked at random must be free on all of them. An
address that can't be bound for a reason other than the port being taken (a host without
IPv6) is left out with a warning, and the status bar's reachability shows no line for
that family.

**uTP.** Outgoing connections try uTP before TCP, because uTP leaves room for other traffic
(`--prefer-tcp` reverses this). We acknowledge every 4th uTP packet, which takes less CPU than
acknowledging each one. Lost, reordered, and duplicate packets are still acknowledged at once.
`--utp-to-tcp`, off by default, switches a peer's download to TCP when uTP's window appears to
limit it. On an otherwise idle fast link this measured about 1.5 times as fast, but it also
switches while another download is using the link, and leaves that download with less bandwidth than
uTP would. The measurements are in `plans/adaptive-transport.md`.

**SSL torrents.** A `.torrent` with an `ssl-cert` in its info dictionary has peers with a
certificate its publisher signed, and nobody else. It works as in libtorrent
(`apitorrent_engine::ssl`):

- Every peer connection is TLS 1.2 or 1.3 over TCP or uTP, and both sides show a certificate. Its
  only root is the torrent's: no system roots, and the torrent's root counts for nothing else, not
  even the torrent's own trackers and web seeds. The certificate must name the torrent, exactly, or
  say `*`, in a DNS name or else the last common name.
- That name isn't a host name, so rustls can't compare it, and `ssl/verify.rs` does. The chain, the
  dates, the purpose, and the signatures stay with rustls and webpki. The root's own dates are
  checked too. Sessions aren't resumed, so each connection is checked anew.
- The side that connects names the torrent in the TLS server name: 40 hex digits of its info hash.
- There is no second port. TLS is told from BitTorrent's own handshakes by its first six bytes, so
  the interfaces, port forwarding, and proxy apply to it unchanged. The first bytes are looked at only
  while the session has an SSL torrent.
- Ordinary connections and SSL torrents never meet, in either direction: each is answered as if the
  torrent weren't there, also in the encryption handshake.
- The DHT, PEX, and LSD work as for any torrent that isn't private: they pass on addresses, which lead
  nowhere without a certificate.
- Without a certificate that works now, the torrent does nothing on the network and shows why
  (`certificateProblem`). It starts by itself once it can, and stops when its certificate expires.
- The user's certificate belongs to a torrent in a space (`certificates` table, `PUT
  /torrents/{id}/certificate`). Its private key is stored like the proxy password: never given back,
  logged, or exported, but in backups. Imports from qBittorrent and Deluge bring certificates along.

**WebTorrent.** Peers in web browsers speak the ordinary peer protocol over WebRTC data channels, and
WebSocket trackers (`ws://`, `wss://`) introduce them (`apitorrent_engine::webrtc`,
`apitorrent_tracker::ws`, `apitorrent-rtc`; the wire details are in
[`plans/webtorrent.md`](../plans/webtorrent.md)):

- A WebSocket tracker is in the tiers like any other. An announce that wants peers carries up to five
  offers, which the tracker passes to peers of its choice; their answers, and other peers' offers, come
  back over the same connection. TLS certificates are checked as for HTTPS trackers.
- WebRTC shares the peer port's UDP socket with uTP; the first bytes of a datagram tell them apart. So
  the network interfaces and the port forward hold for it as they do for uTP. Nothing is opened until a
  torrent has a WebSocket tracker to announce to.
- An offer or answer names only the peer port on public addresses we already know, or the LAN address
  when the tracker itself isn't on a public address. No server is asked for more unless the user names
  a STUN server (`Settings::webrtc`). There is no TURN.
- WebRTC can't go through a proxy. With any proxy set, with the setting off, and for SSL torrents, whose
  peers must show the publisher's certificate, WebSocket trackers are listed as unused
  (`TrackerInfo::unused`) and never contacted.
- An offer from a stranger is only answered while the torrent wants peers, and within the connection
  limits and rate. Addresses on the blocklist, banned ones, and ones that aren't public (unless the
  tracker isn't either) are never sent anything. Sizes, counts, and times have limits.
- These peers aren't dialed again, aren't passed on over PEX, and don't count as proof that the port is
  open. A peer that is connected over TCP or uTP as well keeps that connection.

**Requests and uploads.** A peer may queue up to our `reqq` requests (2000). Queued requests are read from disk only as its send budget allows: piece
bytes being read or not yet written to its socket stay under about one second of its
upload rate (512 KiB to 4 MiB), and consecutive blocks of a piece are read in one go. The
connection reports what it wrote, which frees budget, so a throttled or slow peer holds no
more than that in memory. Choking a Fast peer rejects its queue; a cancel gets a reject
(BEP 6). Downloads keep three seconds of each peer's rate in requests, at least
`request_queue` and at most 500 or the peer's `reqq`.

**Holepunching (BEP 55).** For each peer PEX lists with the holepunch flag, we remember
who listed it. If dialing it fails, that peer is asked for a rendezvous, once; the relay sends
each side the other's address, and both dial over uTP at the same moment, so each NAT lets
the other's packets in. As a relay we answer with the errors BEP 55 defines. Both ends
usually end up with two connections; the one started by the peer with the lower peer id
stays, at both ends. Private torrents take no part (BEP 27).

**Turns at a tracker.** A start with thousands of torrents has an announce due for each at the same
moment. A tracker gets at most 50 at once from seeds, and 50 from torrents that want peers, so a
download doesn't wait for thousands of seeds (`engine::turns`). A turn ends with the answer, or after a
second without one, so a tracker that is down doesn't keep torrents from their next tracker for long.
Each tracker has lines of its own. A `stopped` goes at once, and takes what the torrent still has in
line there out of it. WebSocket trackers need none of this: they have one connection for all torrents.

**Reachability.** Whether peers on the internet can connect in is judged from what
happens, with no outside service (`apitorrent_engine::reachability`, on `SessionStats`).
A completed BitTorrent handshake on an accepted TCP connection from a public address
proves the TCP port open: no NAT or stateful firewall lets an unrequested SYN through
without a forward. uTP and the DHT are UDP, where our own packets open a hole for the
answers, so only a uTP connection or DHT query from an IP we haven't sent to in the last
10 to 20 minutes counts (`apitorrent_dht::Contacted`). No proof half an hour after the
swarms learned our address (a successful tracker or DHT announce; for the DHT, its start)
reads as probably closed, never certain. Our public address comes from DHT votes
(BEP 42), peers' `yourip` (BEP 10, by majority) and HTTP trackers' `external ip`
(BEP 24); when it changes, the proof starts over. A router (NAT-PMP or UPnP) whose public
address differs, or isn't public, means another NAT is in front of it. When the user
asks (`POST /api/v1/port-check`), the daemon has a public service (Transmission's port
test or ifconfig.co) connect back to the TCP port, with one request bound to each family
it listens on, straight rather than through a proxy, since the service tests the address
asking (`apitorrent_engine::port_check`). The newer of its answer and the last incoming
connection decides: one that got through means open, one that didn't means closed.

**Proxy.** `Settings::proxy` (SOCKS4, SOCKS5 or HTTP; Deluge's options) goes to the engine
through `Session::set_proxy` and applies to new connections at once. Proxied peers and web
seeds use TCP only (`peer::Dialer`); HTTP trackers go through any kind of proxy, and UDP
trackers through a SOCKS5 UDP association (through HTTP or SOCKS4 they fail with
`UdpNotProxied` rather than going direct). Nothing falls back to a direct connection when
the proxy is down. Force proxy also closes the listener, shuts the DHT down, stops LSD,
removes the router's port forwards and refuses incoming uTP, whatever `Settings::discovery`
says; those can't restart in a running session, so turning it off brings
them back on the next start, and a daemon that starts with it stored starts without them.
The password is write-only, like plugin secrets: `GET /settings` leaves it out and says
`passwordSet`; a `PUT` without it keeps it, and `""` removes it. When trackers go through the
proxy, so do the server's own requests: the blocklist, the country database, files and
torrents added by a link, and plugins' requests and mail to the internet. What a plugin may reach on
the server's own network is reached directly. If the proxy looks names up, none is looked up here, so a service on
the local network with a public-looking name has to be given by its IP address then.

**Ways** (`engine::networks::Way`). A proxy, and an I2P router on another machine, are things to
connect to before anything else can be reached, and need not be where torrents' interfaces lead.
So each has a way of its own (`ProxySettings::way`, `I2pSettings::way`):

- *As torrents*, the default: over the interfaces of what goes through it. The router is also
  reached through the proxy, when peers are.
- *Its own*: over one interface, which fails closed like the others. For the router, through a
  proxy of its own instead, or both.
- *Direct*: wherever the system routes it. For the router, through no proxy.

Nothing goes from one way to another by itself. The way to a proxy is only about its first hop:
torrents wait while their own interfaces are down, also when the proxy can be reached. A router on
the server itself is always reached directly. A proxy there isn't unless *Direct* is chosen: no
interface leads to it, and `GET /network` says so. A `PUT` without a way keeps the stored one.

**Which way everything goes** (`core::routes`). `GET /network` has a picture of it: the stops (a
proxy, an interface, the I2P router, the internet), a path through them for each kind of traffic,
and what is wrong with it. It is made from the engine's own state, so the diagram in the settings
always shows what happens. A proxy keeps in mind whether the last connection to it
worked (`apitorrent_proxy::Health`). A space with interfaces of its own has a
picture of its own: its torrents, and what it downloads from links and Usenet.

**Network interfaces.** `Settings::networks` is a *set*: the interfaces for everything
torrents send and receive, each main or backup, with its own DNS servers and, optionally, peer
port. Empty means any interface. A space follows the server's set or has its own
(`SpaceSettings::networks`). Only server admins change either, because a space's own admin
could otherwise take its torrents off the VPN. The server's also covers what isn't a space's:
the port check and the blocklist download.

A set is for peers over TCP and uTP, the DHT, LSD, HTTP and UDP trackers, web seeds, port
forwarding, the port check, the blocklist download, what plugins fetch from the internet,
and the connection to a proxy or an I2P router, unless that has another way (see "Ways" above).
`apitorrent-netif` opens every such socket. `Net` is either
unbound (the system routes), or bound to an interface that is up or down right now, and then
each socket is both pinned to the device (`SO_BINDTODEVICE`, `IP_BOUND_IF`,
`IP_UNICAST_IF`) and bound to the interface's own address, one per family.

- Every main interface that is up is used. With none up, the first backup in the list that is
  up is used, alone, until a main one has been up for 30 seconds: one that comes and goes
  shouldn't drop every peer each time. `route.rs` has that rule, as a pure function. A VPN
  whose server stopped answering still counts as up: WireGuard has no notion of a connection.
- What the session has per interface is an *uplink* (`uplink.rs`): a `Net`, the listeners,
  uTP, the DHT, LSD, port forwarding, the tracker and web seed clients, and a peer id. Spaces
  that share an interface share its uplink. One that no set uses now is on *standby*: its
  `Net` refuses everything, as if the interface were down, so a backup is kept closed by the
  same lock that stops leaks.
- What a set uses now is its *route*, published to its torrents. A connection, announce, or
  web seed runs for as long as its route has its uplink. An incoming connection on an uplink
  its torrent doesn't use is refused as if the torrent weren't there, also in the encryption
  handshake, and the DHT and LSD on an uplink name only torrents that use it.
- Each uplink has a peer id of its own, so it doesn't tie two addresses together. Every
  announce goes out once per uplink in use, and only the first reports transfer, as for a
  hybrid torrent's second hash.
- Private torrents, and trackers with a passkey, use one address at a time, the first main
  interface that is up, because some trackers flag an account seen at several. Their voice
  (`voices.rs`) keeps one peer id when it moves, so the tracker sees one peer move.
  `private_on_all` turns this off, and then each uplink reports the bytes that went over it.
- "Any interface" and a single one can't share a peer port on every system. When one space
  uses the first and another the second, the one that opens later gets a free port,
  and the usual one back once the other is gone.
- It fails closed. While the interface is missing, off, or without an address, opening a
  socket fails, the uplink has nothing open, and torrents neither announce nor dial there; a
  family the interface has no address in is refused. There is no other path to fall back to.
  `Net` looks at the interface every 2 seconds, which decides how soon the session notices
  and the UI says why (`SessionStats::networks`). It isn't what stops a leak: the system
  itself refuses a socket pinned to an interface that is gone.
- No socket closes while the other side may still send. Linux answers for a socket that a
  program has closed, and routes some of those answers as if it had never been pinned: the
  last ACK over IPv6, resets, and ICMP "port unreachable". All of them show the address of a
  peer, tracker, or DNS server to the ordinary network, and an "unreachable" also quotes the
  datagram it refuses: the name that was looked up, say. So
  `apitorrent_netif::Connection` says goodbye and keeps its socket until the other side has
  closed too, also when the connection is given up while it opens; one cut short, by a slow
  peer or the end of the program, is reset, which goes through the pin and leaves nothing to
  resend. `Datagrams`, which every UDP socket but LSD's is, stays open 5 seconds for what comes
  late, and gives its port up at once when a new socket of ours needs it. A peer port that closes
  tells its uTP and WebRTC peers, so they stop sending to it. A WebRTC peer that is still
  connecting can't be told before it has our keys, so that connection is finished first, if that
  takes less than half a second. Until the port is gone, it resets uTP peers that still send. When
  the program ends, `Session::stop` closes everything bound to an interface, then waits 1.5 seconds
  with the sockets still open (on Linux, and only if an interface is up). reqwest opens and closes
  its own sockets, so bound HTTP requests go through hyper over `Connection`s instead
  (`apitorrent-tracker`'s `bound` module), with the same rules.
- What stays out of a program's hands is Linux's answers to packets that come later, or to a
  program that was killed: a DHT node or a peer that still knows the address, or a tracker that
  took longer to answer. They go wrong only where the machine's default
  route isn't the interface's, and a rule for the interface's addresses ends it:
  `ip rule add from <address> lookup <table>`, with a default route through the interface in
  that table (and the same with `ip -6`).
- A different device or address starts a new *generation*. Connections, requests, listeners,
  and the DHT from an earlier one are dropped (`Net::hold_from`), and the same ports open
  again on the new one (`apitorrent_engine::online`). Changing a set needs no restart.
- Names are looked up through the interface too, never by the system's resolver, which may
  ask over any interface. The DNS servers are the setting's, else the ones the system has for
  that interface, else the system's list without loopback ones. With none, lookups fail, and
  the UI asks for a server.
- Port forwarding is NAT-PMP only, to the interface's own gateway: the UPnP library opens its
  own connections, which can't be bound.
- Not bound, on purpose: the web UI and API (they have their own choice, below, so they can be
  reached while the interfaces are down), update checks, the web UI's certificates (ACME),
  imports from clients on this machine or network, the check of a storage root's web link,
  and a plugin's requests to a local address it was granted.
- Linux lets an unprivileged program pin sockets since 5.7; before that it takes
  `CAP_NET_RAW`. Windows and macOS need nothing. There, bound HTTPS requests are verified with
  webpki against the system's trust store, because the system's own verifier may fetch
  revocation lists over any interface.
- Stored settings that don't parse are replaced by the defaults, except for the interfaces. If
  those can't be read either, the daemon doesn't start. A `PUT /settings` without `networks`
  keeps them, so a client that doesn't know the setting can't clear it.
- `crates/apitorrentd/tests/interface_leak.rs` proves it on the wire, in CI on Linux: the
  daemon runs between an ordinary network and two VPNs in network namespaces, and nothing but
  the web UI's answers may reach the ordinary one. It also takes a main interface away and
  back with a backup beside it, and checks that a space's torrents never show on another
  space's interface. A torrent on I2P only is put through all of it too, with a stand-in for the
  router: its hash, trackers, web seeds, and peers may show nowhere on the wire, whether the
  router is up, gone, or turned off. And a proxy and a router elsewhere are given each way in turn:
  only that one may have a connection to them.

**I2P** (`engine::i2p`, `core::i2p`). Torrents can be on I2P through the SAM interface of a
router the user runs (`Settings::i2p`); apitorrent contains none. The rule is that a torrent on
I2P only never touches the ordinary network, and that nothing has to remember it:

- **I2P is an uplink of its own**, beside the network interfaces. A torrent on I2P only has a
  route with that uplink and no other, so the DHT, local discovery, web seeds, and incoming
  connections of the others don't know it. The uplink's `Net` refuses every ordinary socket and
  name lookup. Code that forgets about I2P fails instead of leaking.
- **The networks are chosen once**, when a torrent is added, and stored with each space's entry
  of it (`TorrentNetwork`): what the user says, or what its trackers suggest. After that only
  the user changes them. A value the database doesn't know counts as I2P only. The same torrent
  can be on I2P in one space and not in another.
- **There are two addresses on I2P**: one for torrents that are only there, and one for those
  that are on the ordinary network too. Whoever links the second to our IP address learns nothing
  about the first. Each is brought up when a torrent first needs it. A torrent that has been on
  the ordinary network, in any space, keeps to the second (`Via::I2pApart`), also after it is
  moved to I2P only and after a restart. That is forgotten with its last entry. Torrents are
  compared by each of their hashes, since a hybrid torrent and a link for it can have different
  IDs. One that goes the other way gives the first address away, and the UI says so.
- **A move takes effect at once**: every request and connection of a torrent holds a `Lease`,
  which ends when the torrent leaves that network. Only its goodbyes to the trackers there are
  still sent.
- **Nothing we send there says who we are**: a random peer ID, no client name, port, or
  `yourip`, and the user agent that I2P's own HTTP proxy sends. Peer exchange with peers on I2P
  is only about peers on I2P (`i2p_pex`). Connections aren't encrypted again, as I2P does that.
- **When the router can't be reached**, those torrents wait. It is tried again after 5 seconds,
  and then less often, up to every 2 minutes. `SessionStats::i2p` says how each address is doing.
- **Addresses there cost nothing to make up**, so what strangers can cause is limited: a torrent
  keeps track of 1000 peers on I2P, of which peer exchange can add 200, and forgets the ones it
  couldn't reach to make room. It dials 16 at once, of 32 in all, and at most 64 incoming
  connections may be on their first message. Both of those are counted for each address on its
  own, so that using one up doesn't show at the other.
- **Names ending in `.i2p` are never looked up**, whichever torrent or request they come from.
- **The keys of the addresses** are in the database's `meta` table. They are never shown,
  logged, or put in a backup, and damaged ones are reported, not replaced.
- A router on the server's own machine is reached directly. Any other is reached as torrents
  are, or by a way of its own (see "Ways" above). Force proxy leaves I2P on.
- I2P's DHT and UDP trackers there aren't supported.

**The web UI's interfaces** (`apitorrent_server::listen`). `--api` takes several places, each
an address or an interface with a port. An interface stands for the addresses it has at the
moment, looked at every 2 seconds. The interfaces chosen in the settings replace `--api`, on
its first port, and `127.0.0.1` stays open beside them.

- A connection lasts as long as the address it came in on is listened on, so taking an
  interface away also ends what came through it.
- When a change closes the address its request came in on, it is on *trial* for a minute: the
  old addresses stay open beside the new ones, and it is undone unless the link in the answer
  (`/keep-network#token=…`) is opened at a new address. It is stored only then, so a restart
  undoes it too. The token is the permission: the browser may not be signed in at that address.
- Plain HTTP without `--trusted-proxy` or `--allow-insecure-lan`, or with sign-in off, can't be
  opened to other machines from the settings, as it can't be by `--api`.
- The `Host` check accepts the literal address a request came in on, so an interface's address
  works without `--public-url`.
- A self-signed certificate doesn't name the interfaces' addresses: that would show one
  network's address to anyone who connects on another. Clients pin its key instead.
- It covers the whole server. A space's set is for its torrents only.

**Alternative speeds.** `Settings::alt_speeds` holds a second pair of server-wide rates and
a weekly schedule (`apitorrent_core::speeds`). Whichever pair is in force goes to
`Session::set_rate_limits`; the limits of spaces, groups and torrents apply either way. A
period is days, a start and an end, in minutes after midnight by the server's clock (`TZ`,
else the system's zone; UTC when it has none), and one that ends at or before its start runs
into the next day. The daemon looks every second, so clocks that change and a moved system
clock need nothing more. The switch (`PUT /alt-speeds {on}`, server admins; the status bar
and Settings → Transfers) is kept in `meta`. With a schedule it holds until the schedule's
next change; changing the schedule clears it. `SessionStats::alt_speeds` says which pair is
in force, until when, and in which time zone.

### Engine API

The core talks to the engine through a Rust API: commands (`add`, `pause`,
`set_file_priorities`, `relocate`, `recheck`, …) and an event stream (state changes, stat
batches, errors). The engine knows nothing about labels, users, feeds or libraries.
Resume state is a versioned, serialisable struct that the core stores.

## Persistence

- **SQLite in WAL mode**, three databases per instance: `apitorrent.db` for spaces,
  torrents (keyed by space and id), files, labels and library entries, `automation.db` for
  release candidates, rules, aliases, channels and subscriptions (see "Automation"), and
  `auth.db` for users, credentials, space memberships, sessions, tokens and the security
  audit log (see "Authentication"). Each has its own
  migrations, so work on one never collides with another's schema versions.
- Resume state (piece bitfields, file mtimes and sizes for quick validation, stats) is
  saved every 30 seconds. Each torrent flushes its written files first, and only the
  pieces had then are saved, so after a power failure resume state never claims a piece
  whose bytes didn't reach the disk; at most about 30 seconds of progress downloads
  again.
- A shutdown stops every torrent at once: each drops its peers, finishes the piece writes
  under way, saves the blocks of pieces it had started (beside the part store; the next
  start picks them up and downloads only the rest), and flushes. Resume state is then
  saved from what they had. A torrent still busy after 20 seconds is left as it is.
- The torrent info-dict is stored once and keyed by info-hash. A v2 hash or a hybrid hash
  pair both count as identity.
- Schema migrations are embedded and forward-only, and a backup is taken before each
  upgrade.

## API

- **Commands**: JSON over HTTP, `POST /api/v1/<area>/<verb>`. Typed DTOs live in
  `apitorrent-types`, and TypeScript types are generated from them so the UI cannot drift.
- **State sync**: `GET /api/v1/sync` as a WebSocket. The server holds a **revisioned
  store**. A client gets a snapshot at revision N, then a stream of patches (upserts and
  removes per entity kind). It subscribes to field sets, such as the summary columns for the
  list view or the full detail of the selected torrent, so 10,000 torrents cost only what
  the UI shows. After reconnecting, a client resumes from its last revision, or gets a
  fresh snapshot if that revision has been compacted away.
  A client that asks with `?chunks=1` gets a large snapshot in parts, newest-added first
  (100 torrents, then 1,000 per part): the `snapshot` message carries `total`, and
  `snapshotPart` messages follow until that many have come, before any patch. The web UI
  shows the parts as they land; during a resync it keeps the old list up and swaps in the
  exact new one at the last part. Older clients, which don't ask, get one message.
- **Versioning**: `/api/v1` stays stable once released, and capabilities are negotiated in
  the hello message (`server_capabilities`).
- **The reference** is an OpenAPI 3.1 document: [`openapi.json`](openapi.json) here, and
  `GET /api/v1/openapi.json` from a server, for the version it runs. It is made from the code
  (`utoipa`): the schemas from the types in `apitorrent-types`, as the TypeScript ones are, and
  the operations from the handlers in `apitorrent-server`, whose `#[utoipa::path]` is also
  their route, so a route can't be left out (clippy refuses a plain `.route`). Tests keep the
  rest true: every request and answer in the server's tests is checked against the document
  (`tests/common/contract.rs`), and `tests/openapi.rs` fails while the copy here is out of
  date. After a change to the API, write it again:
  `UPDATE_OPENAPI=1 cargo test -p apitorrent-server --test openapi`.
- **Metrics**: `GET /metrics` (`metrics.rs`) is outside `/api/v1`, where Prometheus looks for it,
  and behind the same sign-in, space, and `Host` checks. `apitorrent_space_*` are the figures of
  the spaces the caller may use, so an API token's are its own space's. The rest are the whole
  server's, for server admins, and name no space. `?torrents=true` adds `apitorrent_torrent_*`.

## Adding torrents

`Core::add` takes a `.torrent` file's bytes, a magnet link, or a URL, with the options in
`AddTorrentRequest`.

- **From a URL** (`AddSource::Url`, `core::from_url`). The server downloads it, so the bytes
  needn't pass through the browser. Anyone who can add torrents may ask for this, so it is
  guarded as plugins' `fetch` is, by the same code (`apitorrent_tracker::guarded`): public
  addresses only, checked again at every redirect and for the address actually connected to,
  at most 16 MiB, 45 seconds, and 8 at once. It goes through the proxy and the network
  interfaces in the settings. A redirect to a magnet link is followed. `inspect` answers with
  what the URL led to, and the Add dialog adds that, so a link that works once is enough.
  Error messages leave the URL out: it may hold a passkey. Plugins can't use it; they fetch
  within their own grants.
- **From a search** (`AddSource::Search`): a result's id and its search's. See "Torrent
  search".
- **Trackers for new torrents** (`Settings::new_torrent_trackers`) go in tiers after the
  torrent's own. A private torrent never gets them. A magnet link doesn't say whether it is
  private, so it gets them only once its metadata is here. Imported torrents keep the lists
  they came with.
- **Watch folders** (`Settings::watch_folders`, `core::watch_folders`) add the `.torrent`,
  `.magnet`, and `.nzb` files put in a folder on the server, each folder with its own space and options.
  - They are polled every 5 seconds: change notifications don't cross NFS or SMB.
  - A file is read once its size and time were the same on two looks in a row. One that
    doesn't parse may still be arriving, so it has failed only after a minute without a
    change. Half a `.magnet` file can pass for a whole one, so those wait 15 seconds.
  - Once its torrent is here (added, or here already), the file is renamed to end in
    `.added`, deleted, or left, as the folder says. One that isn't valid is renamed to
    end in `.failed`. Anything that may pass, such as a full disk, leaves the file as it is,
    and it is tried again.
  - Files that stay are remembered in `apitorrent.db` by name, size, and time, so they aren't
    added again after a restart, or when a drive comes back. Taking the folder out of the
    settings forgets them.
  - Each folder has a thread of its own for its I/O. A call to a network drive that is gone
    can hang for minutes; it holds up neither the other folders nor a shutdown, and
    `GET /watch-folders` says which folder doesn't answer.

## Files from links

A link that doesn't lead to a torrent is a download (`core::downloads`, `/api/v1/downloads`), with
its own table and type. A torrent has info-hashes, pieces, peers, and seeding, and a download has
none of them, so it isn't a torrent with blanks. The web UI shows both in one list
(`web/src/state/downloads.ts` turns a download into a row).

- **What a link is** goes by its content: a bencoded dictionary is a torrent, a redirect to a
  magnet link is one too, and everything else is a file. An HTML page is refused with `web_page`
  unless the request allows it, because it is often a page for signing in.
- **`POST /downloads/inspect`** keeps the open answer for 2 minutes, and adding takes it over. So a
  link that works once is asked for once.
- **Where it may go** is guarded as for `.torrent` URLs, by the same code
  (`apitorrent_tracker::guarded`): public addresses only, checked at each redirect, no HTTPS to
  HTTP, through the proxy and the network interfaces in the settings.
- **Resuming** uses `Range` with `If-Range` on a strong `ETag`, else on `Last-Modified`. Without
  either, the length must be the same, and the end of what is here is fetched again and compared. A
  file that changed starts from the beginning. What is written is synced before the database says
  that it is there.
- **Trying again** waits from 5 seconds up to 10 minutes, or as long as `Retry-After` says. 401,
  403, 404, and 410 stop the download with a `problem`, because waiting wouldn't help.
- **The queue** (`apply_queue`) counts downloads and torrents together, in one order and for the
  same slots, or gives downloads slots of their own (`Settings::downloads`). The limits for
  everything and for the space always count them. A finished download takes no slot.
- **Credentials** are saved for a space and an origin (scheme, host, and port). They go to exactly
  that origin: a redirect elsewhere goes without them. The API gives only their kind, never the
  secret. A user and password in a link are taken out of it and used the same way.
- **The link** may hold a secret. It stays out of the log, error messages, and the list, and
  `GET /downloads/{id}/link` gives it only to those who may change the download.
- **On disk** it has its own name from the start, with a number if that is taken, so that it can be
  watched while it comes. With a folder or an ending for unfinished files (`Settings.unfinished`), it
  is `<name>.<id>.part` until it is complete and has the checksum it should have. Nothing is
  overwritten.
- **Removing** one, and its files, works as for a torrent, trash included. What is there of an
  unfinished one goes only when its files are to go. "Files that nothing uses" counts the files of
  downloads as used.

## Usenet

An `.nzb` file lists the articles that make up a post. Adding one makes a download of kind `usenet`:
the same table, queue, limits, and API as a file from a link, with another backend
(`apitorrent_usenet::download::Fetch`). A link that leads to an NZB file does the same.

- **The NZB file** is kept, compressed, in `apitorrent.db`: it is what a restart and a retry go by.
  Whoever wrote it is a stranger. File names in it become names without a path, and an article ID
  that could carry a command to the server is refused.
- **News servers** (`core::usenet`, `/api/v1/news-servers`) are for server admins, and shared by all
  spaces. The API says that there is a password, never which. A change of host or port, or turning
  encryption off, needs it again, so nobody can have a saved one sent elsewhere. An address in a
  private network is fine: an admin chose it.
- **Connections** are kept in one pool for all downloads, at most as many for each server as its
  account allows. Requests are pipelined. Connections nobody uses are closed after a while. A server
  that can't be reached or refuses the login rests, for longer each time, and its problem shows in
  the settings.
- **Which server is asked** goes by priority. The next ones are asked only for the articles that the
  first don't have.
- **Each article** is one piece of a file, in yEnc. Its size and CRC must be right, or it counts as
  missing on that server and the next one is asked.
- **On disk** an unfinished post is a folder, `<name>.<id>.part`, with its files by number and
  `record.json`, which has a bitmap of the articles that are written. A bitmap is saved only after
  what it says is synced. Once all is there, the files get their names in a new folder. That is
  planned in `plan.json` first, so it can be interrupted and go on. Nothing is overwritten.
- **After the download** (`apitorrent_usenet::post`) a post is checked and repaired, then unpacked,
  and only then are its files placed. The steps show as the states `checking` and `unpacking`, with
  `stepDone`. Each works in a folder of its own inside the `.part` folder (`repaired`, `unpacked`),
  so one that is interrupted starts that step again and loses nothing.
- **PAR2** (`apitorrent_usenet::repair`, over the `oxipar-core` library) also gives files with
  scrambled names their real ones. Recovery volumes (`.vol…par2`) aren't downloaded at first: when
  blocks are missing, just enough volumes are fetched to rebuild them. A set's claims about sizes
  are held against what the post can contain before the library sees them, because a stranger
  wrote them.
- **Unpacking** goes through `apitorrent-unpack`, with the same safety checks as for torrents.
  Archives that aren't supported, or that it refuses, are left as they are. The archives and PAR2
  files that were used are left out of what is placed, unless `usenet.keepArchives` is on.
- **A password** given for a download is kept in `apitorrent.db` until it is done, and never shown
  again. One that stopped with `needsPassword` goes on when it gets one
  (`PUT /downloads/{id}/password`).
- **Removing** a post and its files takes the files it placed, and its folder only if nothing else
  is in it. Of an unfinished one it takes the `.part` folder. Without its files, both stay.

## Creating torrents

`POST /torrents/create/jobs` makes a torrent from a file or folder on the server
(`core::create`, over `apitorrent_metainfo::TorrentBuilder`), as v1, v2, or hybrid.

- **Who may.** It reads any file the server may read, so it takes what browsing the server's
  folders takes: a server admin, who must also be an admin of the space. Only they see these
  jobs: to a space's other admins, `GET /jobs` leaves them out and `GET /jobs/{id}` says 404.
  `GET /folders?files=true` lists files as well, for picking one.
- **A background job** hashes the files, counting bytes, one per space at a time.
  `POST /jobs/{id}/cancel` stops it, and so does stopping the server. Files open as their turn
  comes, so a folder of any size needs one open file. A file that changes meanwhile (its size
  or modification time) fails the job: its hashes would be of something nobody has.
- **What goes in.** Every file in the folder. Symlinks inside it aren't followed, since one
  could share something by accident: they are skipped and counted, like special files, and
  the result names the first 20. apitorrent's own temporary files are skipped. Anything that can't be read
  fails the job. v2 has no way to write a folder with nothing but one file in it, so a v2 or
  hybrid torrent of such a folder becomes a single-file torrent.
- **The result** stays with the job, in memory: `GET /jobs/{id}/torrent` downloads the
  `.torrent`, and the job's outcome has the magnet link. `DELETE /jobs/{id}` forgets it.
- **Seeding in place.** `POST /jobs/{id}/seed`, or `seed` in the request, adds the torrent
  with every piece present, so nothing is read again, copied, or moved. The folder it is
  saved in (the parent of what was chosen) must be in the space's storage roots, and the
  files unchanged since they were hashed. Names that aren't portable are kept as they are on
  disk (`torrents.file_paths`), and moving finished files is turned off for this torrent, so
  no group's or instance's setting moves them.

### Packs

`POST /torrents/packs/jobs` makes one torrent of several the space has, such as a season of
single episodes (`core::pack`). `POST /torrents/packs/preview` says first what it would be.

- **Who may.** Whoever may add torrents to the space: it reads only the files of the space's
  own torrents, and writes only inside its storage roots. It is a job kind of its own
  (`pack`), which the space's users see.
- **Which torrents.** Those named in the request. A preview of a single episode takes in the
  rest: the space's torrents whose names say the same show, season, resolution, kind of
  source, and release group (`core::episode`). Of several releases of an episode it picks the
  finished one, then the most fixed (PROPER, REPACK), then the newest.
- **Which files.** From a torrent with video in it: the videos, subtitles, and sound tracks.
  Samples, `.nfo` files, and pictures go in only with `extras`. A torrent without video, or a
  disc's folder, goes in whole. The files lie side by side when every torrent is a file or a
  flat folder of video and no names clash; otherwise each torrent keeps its folder.
- **Links, not copies.** The files are hard-linked (or cloned, on filesystems that can) into
  the pack's folder before the job starts, so a problem is the request's answer. When they
  can't be, the answer is 409 `needs_copy`, and nothing is left behind; with `copy`, the job
  copies them first, if there is room. The engine knows which files are shared
  (`torrents.linked`), so it never writes through a link.
- **The rest is making a torrent** of that folder, as above. A pack that fails or is cancelled
  takes its folder along. After a crash, the same request picks up the links left there.
- **What it replaces.** Once it seeds, every torrent it has all files of is marked as
  replaced by it, as for a pack someone else made (see the content library): the setting
  there decides whether they are retired when their tracker drops them.

## Torrent events, and running a program

`apitorrent_core::events` turns the state store's changes into events: added, removed, state
changed, finished. Plugins get their space's events, and the program runner every space's.

- *Finished* comes from the recorded completion date, not from progress: after a restart a
  torrent reads 0 % until its task has looked at its pieces. A date from before the stream
  began, such as one brought from another client, isn't news.
- *Added* is held back for a second, so it knows whether the torrent was imported.
- Downloads that aren't torrents have events of their own (`download.added`, `download.finished`, and
  `download.failed`), sent by `downloads` itself: there is one place where each happens.
- A receiver that falls behind the store compares with how things are now, so it misses only
  what was undone in between.

`--on-added` and `--on-finished` name programs the daemon runs (`apitorrent_core::programs`).
They are options of the daemon only. `GET /programs` shows server admins their paths, without
the arguments, and no route or setting can change them: whoever could would be able to run
anything on the server. A value is a full path or a JSON list, so there are no quoting rules. It
is checked at start, and a wrong one stops the daemon. Torrent values are passed in environment
variables only. Names come from strangers, and on a command line one could be read as an option;
nothing goes through a shell, and batch files and `cmd` are refused. Other downloads have the
same variables as a torrent, with `APITORRENT_KIND` to tell them apart, so a script that moves or
unpacks what is done works for both. The daemon's own
`APITORRENT_*` variables aren't passed on. The desktop app's local server has no such options.

## Seeing what's going on

### The server's log

Server admins read the server's own log in the settings (`GET /log`, and `GET /log/file` for a
text file). `apitorrent_log::init` sends each `tracing` event the filter lets through to the
console, as ever, and to a ring in memory: the newest 8,192 lines, and at most 1 MiB of text. The
console, the journal, or the container's log is the full record, so nothing is written to disk
for this. The page asks for what came after the last line it has, and filters by itself.

A line's secrets are taken out before it is kept, whatever the code that logged it did: tokens in
URLs' paths and queries, who signs in to a proxy, `Authorization` and `Cookie` headers, and the
value of anything named like a password, a token, or a key. It would rather hide a word too many.
Libraries' debug lines, which can hold whole requests, go to the console alone. A test signs in,
sets a proxy, and announces to a tracker with a passkey, all with the finest logging there is,
and looks for each secret in what an admin gets.

### A torrent's pieces

`GET /torrents/{id}/pieces` is a byte for each piece: here, on its way, missing, or not wanted,
and how many connected peers have it (up to 63). It comes as run lengths, so 100,000 pieces of
which few are missing take a few hundred bytes. With `?since=` and the revision an answer gave,
it is only what changed since. The server keeps a torrent's last map, and the revision each byte
changed at, only while someone looks at it: 30 seconds after the last question it is dropped.

The page draws at most a few thousand squares, each for one piece or as many as needed. A
square's fill height, stripes, and cross say what its colour does, and the same numbers are there
in words.

### Totals and speed history

The engine counts the bytes of torrents' data per space, at the same place where it counts them
for a torrent. Once a second the core adds what is new to that space's totals and to the server's
own. So nothing that happens to a torrent changes a total: not removing it, adding it again,
moving it, or importing it with numbers of its own. Deleting a space deletes its numbers, and the
server's stay as they are.

A server from before this starts its totals with what its torrents had transferred, except those
imported from another client, whose numbers were made there. The answer says since when it counts
and what it started with, and the page says so too.

Every 30 seconds, and at shutdown, what is new goes to `transfer_totals` and `transfer_history`.
The history has three widths: five minutes for three days, an hour for 400 days, and a day for
ever. A space that never rests has about 10,500 rows and gets one more a day; one that does nothing
gets none. `GET /transfer?range=…` answers with bytes per stretch of time: a day in steps of five
minutes, a week of one hour, a month of four hours, and longer ranges in days of the caller's time
zone. A member sees their space, and a server admin also the whole server.

There is no history per torrent: with 900 of them, the hours alone could be 7.9 million rows a
year. A backup doesn't have the totals or the history; it is for setting up the torrents again.

### Peers' countries

A peer's country is looked up on the server, in a file in MaxMind's database format. No address is
ever sent anywhere to find out. By default the file is
[DB-IP's IP to Country Lite](https://db-ip.com/db/download/ip-to-country-lite), which comes out
each month under CC BY 4.0. The licence asks for a link to DB-IP where its data shows, so that is
under the peer list and in the settings.

The daemon and the desktop app download it (about 4 MB, from `download.db-ip.com`, with no key)
when someone looks at a torrent with peers that have an IP address, and again in a new month while
someone does. A server nobody looks at downloads nothing, and neither does looking at peers on I2P,
which have no country. The download goes the way the blocklist's does: through the
torrents' network interface and the proxy. It is kept in `<data dir>/countries`, and in memory
(about 8 MB) until ten minutes after the last look. The settings can switch it off, or name a file
of one's own; then nothing is downloaded. Without a database the list simply has no countries.

## Security model

### Transport

- **The daemon binds plain HTTP only to loopback by default.**
- **Behind a reverse proxy** (Caddy, …) is the expected deployment. Configure
  `--trusted-proxy` (addresses or networks); `X-Forwarded-For` and `X-Forwarded-Proto` are
  honoured only from those peers. The client address is the right-most untrusted entry of
  `X-Forwarded-For`. The proxy must pass the `Host` header through, because the Host,
  Origin and passkey checks all use it. `--public-url https://…` names the public origin.
- **Under a path** (`--public-url https://example.com/torrents/`, `base_path.rs`): the path
  belongs to requests whose `Host` is that URL's, and is taken off before routing, if the proxy
  hasn't done so. Nothing behind that knows of it, and the Host, Origin and sign-in checks are
  the same ones. What a browser is given has the path back on: the web UI's page (its files'
  addresses, and a `<meta name="apitorrent-base">` that `spaces/prefix.ts` reads), cookies'
  `Path`, a plugin's cookies and the `url` it is told, links, and the OpenAPI document's
  `servers`. Other apps on that host are the same origin to a browser, which no check of ours
  can tell apart; the README says so.
- **Built-in TLS** (rustls, `crates/apitorrent-tls`) is for direct exposure. It runs on the
  **aws-lc-rs** provider, which rustls recommends and which has post-quantum key exchange
  (X25519MLKEM768). It is passed explicitly, so nothing in the daemon depends on rustls's
  process-wide default. It builds with only a C compiler: Windows gets its assembly prebuilt. ALPN offers `h2` and `http/1.1`; the sync WebSocket works over
  both (HTTP/1.1 `Upgrade`, or HTTP/2 extended CONNECT per RFC 8441). Handshakes run off
  the accept loop with a 10-second timeout and at most 512 in flight. The certificate is
  resolved per handshake from a store that is swapped atomically, so a new certificate
  applies to the next connection with no restart. Certificates come from one of:
  - **Bring your own** (`--tls-cert`, `--tls-key`): a PEM chain (leaf first) and key.
    The files are polled every 10 seconds (polling sees in-place rewrites, renames and
    repointed symlinks on every platform and filesystem). A replacement must load, have a
    matching key and be within its validity period; otherwise it is refused with a loud
    error and the previous certificate keeps serving.
  - **Self-signed** (`--tls-self-signed`): for LAN use with pinning. Its P-256 key is
    kept in `<data dir>/tls/self-signed/` so the pairing code survives restarts; the
    certificate (one year) is reissued with the same key 30 days before expiry or when
    the names change.
  - **ACME** (RFC 8555, through `instant-acme`): `--acme-domain` (repeatable),
    `--acme-email` (optional), Let's Encrypt production by default or `--acme-staging`,
    or any CA by `--acme-directory` (with `--acme-directory-ca` for a private CA's root).
    Challenges: **TLS-ALPN-01** (default; the HTTPS listener answers validators that
    offer only `acme-tls/1`, and closes those connections after the handshake) or
    **HTTP-01** (`--acme-challenge http-01`, answered by the plain-HTTP listener on
    `--http-redirect-port`). **DNS-01** (`--acme-challenge dns-01 --acme-dns-plugin <id>`)
    goes through a `dns-provider` plugin, which `apitorrent_plugins::dns::PluginDnsProvider`
    turns into an `apitorrent_tls::acme::DnsProvider` (publish a TXT record, remove it
    afterwards); it is required for wildcards and needs no inbound port. After a record is
    published, the ACME manager waits until every authoritative name server of the zone
    serves it (found by iterative resolution from the root servers, following referrals
    and a CNAME on the `_acme-challenge` name, asked directly so no resolver cache holds
    a stale answer), up to `--acme-dns-timeout` (300 s), before telling the CA; or asks
    the resolvers named by `--acme-dns-resolver` instead (restricted or split-horizon
    networks). If no DNS server answers at all it waits a minute and lets the CA try. A
    small DNS client of our own (`acme::wire`: UDP, TCP when truncated) does the asking.
    The ACME state machine stays in the core, so the TLS listener owns its certificates;
    only "publish this TXT record" is pluggable. Wildcard names don't become public hosts
    or passkey origins; name the hosts under them with `--public-url`. The account key and the
    certificates live in `<data dir>/acme/<CA directory>/` (owner-only on Unix), with
    each certificate and its key in one file so it's replaced atomically. Renewal starts
    at 2/3 of the lifetime (less up to 1/30 of it as jitter); failures back off from 5
    minutes, doubling, to 6 hours (1 hour within a week of expiry or with no
    certificate). Each order uses a fresh key.
- With built-in TLS:
  - A non-loopback bind needs neither `--trusted-proxy` nor `--allow-insecure-lan`
    (authentication is still required).
  - Responses carry `Strict-Transport-Security: max-age=31536000`, except for loopback
    names and IP literals: HSTS covers every port of a host, so on `localhost` it would
    force the user's other local servers to HTTPS.
  - Session cookies are `__Host-…; Secure` (under a path, `__Secure-…; Secure`).
  - Passkey relying parties follow the TLS origin: each ACME domain, and each
    non-wildcard DNS name in a bring-your-own certificate (read at startup), becomes an
    `https://name[:port]` public URL unless `--public-url` already names that host. Pass
    `--public-url` yourself when a port forward makes the public port differ from the
    listen port. A self-signed certificate adds none, since browsers refuse WebAuthn on a
    page with a certificate error.
  - `--http-redirect-port` adds a plain-HTTP listener on the API's addresses that answers
    ACME HTTP-01 and redirects (308) everything else to HTTPS, only for host names the
    server answers to (never an open redirect). Redirects go to the port of the first
    `https` `--public-url`, or the listen port.
  - `GET /api/v1/tls` (signed in) reports the certificate's source, validity, names, SPKI
    SHA-256 and pairing code, and ACME progress.
- A non-loopback bind needs authentication enabled, and plain HTTP there is refused unless
  `--trusted-proxy` is set or the operator passes `--allow-insecure-lan`. Either way the
  daemon logs a loud warning recommending TLS, and the UI shows a persistent warning on any
  page reached over plain HTTP from a non-loopback host.

### Client trust (desktop thin client, CLI, instance-to-instance)

These clients **never accept a certificate that fails verification**. There is no "ignore
certificate errors" switch. A server is trusted in one of three ways:

1. **Public or OS-trusted CA**, through the platform verifier: Windows CertGetCertificateChain,
   macOS Security.framework, or the Linux system store.
2. **Private CA**: the user imports a CA certificate for that profile.
3. **Pinned key, established by pairing.** The server shows a short pairing code, and the
   client verifies the server's SPKI hash against it out of band before pinning it. This
   means a self-signed certificate is trusted only after you've checked it.
   - The pin is the SHA-256 of the leaf certificate's DER `SubjectPublicKeyInfo`. The
     pairing code is the first 100 bits of it as RFC 4648 base32, in five groups of four
     (`ABCD-EFGH-IJKL-MNOP-QRST`): matching it takes about 2^100 key generations. Compare
     case-insensitively, ignoring `-` and spaces; the alphabet has no `0`, `1` or `8`, so
     those may be read as `O`, `I` and `B`.
   - The daemon prints the code at startup with `--tls-self-signed` (and logs it for any
     certificate), and `GET /api/v1/tls` returns it, for a signed-in page reached over a
     trusted path such as `https://localhost`.
   - Pin self-signed keys only. ACME keys change on every renewal, and bring-your-own
     keys whenever the operator rotates them; trust those through the platform verifier
     or a private CA instead.

Built in `crates/apitorrent-client` (rustls with the aws-lc-rs provider). The pin is the
SHA-256 of the server certificate's DER `SubjectPublicKeyInfo`. The user types the short
pairing code the daemon prints (its first 100 bits in base32, `ABCD-EFGH-IJKL-MNOP-QRST`;
case, spacing and `0`/`1`/`8` for `O`/`I`/`B` don't matter), or the full hash in hex or
base64. The client learns the key the server presents, pairs only if the code names it,
then pins the full hash. A pin is strict: only that key is accepted, not a certificate a
public CA issued for the same name (a server that moves to a CA-signed certificate is
re-added with OS trust). Handshake signatures are always checked against the
certificate's key. For a pinned key the host name and the
certificate's dates aren't checked: the key is the identity. A private CA is checked by
webpki with only that CA as a root. Plain `http://` is allowed only to loopback (an SSH
tunnel), and the token is only ever sent to `/api/` paths.

### Authentication

Built in M4 (`crates/apitorrent-auth`, wired into `apitorrent-server`). Credentials live in
their own SQLite file, `auth.db` in the data directory (WAL, forward-only migrations,
`secure_delete`, owner-only permissions on Unix), so they can be backed up or wiped apart
from the torrent database.

- **Every `/api/v1` route needs a credential** except `info`, `auth/status` and the setup,
  sign-in and sign-out endpoints. That includes unknown paths (401, not 404) and the sync
  WebSocket. Writes (anything but `GET`/`HEAD`) also need a credential that may write.
- **Passkeys (WebAuthn) are primary**, through `webauthn-rs` 0.6 (RustCrypto, no OpenSSL).
  - One relying party per host: `localhost` (any port, `http` or `https`) always, plus the
    host of each `--public-url`, which must be `https`. The request's `Host` picks the RP,
    and a passkey works only on the host it was made on. An IP address can never be an RP
    ID, so `http://127.0.0.1` gets password and token sign-in only, and the UI points to
    `http://localhost` instead.
  - Passkeys are **discoverable** (resident key required) and **user-verified**, so
    sign-in is usernameless and the login endpoints never reveal which accounts exist.
    Signature counters are checked.
  - Users can have several passkeys, named and revocable. The last sign-in method can't be
    removed.
  - Ceremony state stays in server memory: single-use, five-minute expiry, bound to its
    host (and, for re-auth and adding a passkey, to its session), and capped in number.
- **Passwords are optional** (argon2id, 64 MiB, 3 passes; 12 to 1024 characters; at most
  two hashes at once; hashes with old parameters are upgraded on sign-in). The instance
  chooses `--passwords off` (the default), `fallback` (a password alone signs in, for hosts
  without passkey support) or `second-factor` (a user who set one must enter it after the
  passkey; until then the session can only finish signing in or sign out, and it lapses
  after five minutes).
- **Bootstrap**: while no user exists, the daemon prints a one-time setup URL,
  `/setup#token=…`, on stderr. The token is in the fragment, so it never reaches the server
  or an access log; the setup page reads it and removes it from the address bar. It has
  160 bits, lasts an hour, and is replaced (and reprinted) when it expires or after ten
  wrong guesses. `--write-setup-token` also writes it to `<data dir>/setup-token` (mode
  0600 on Unix; on Windows it inherits the data directory's per-user ACL), deleted once
  used. The token, checked in constant time, enrolls the first admin with a passkey (or a
  password in `fallback` mode). Nothing but setup and status works before then.
- **Sessions**: a 256-bit random id in a cookie, stored only as its SHA-256. Idle expiry
  (7 days by default) and absolute expiry (30 days), both configurable. Every sign-in,
  re-authentication and second-factor step issues a new id and ends the old one. Sign-out
  deletes it; users can list their sessions and end any of them.
  - Over HTTPS (built-in TLS, or a trusted proxy reporting `X-Forwarded-Proto: https`)
    the cookie is `__Host-apitorrent-session` with `Secure; HttpOnly; SameSite=Strict; Path=/`.
    Under a path (`--public-url https://example.com/torrents/`) it is
    `__Secure-apitorrent-session` with `Path=/torrents`, since `__Host-` allows no other path
    than `/`: the other things on that host aren't sent it.
  - Over plain HTTP (loopback, or a LAN with `--allow-insecure-lan`) it is
    `apitorrent-session` with the same attributes minus `Secure`: browsers reject
    `__Host-` without `Secure`, and Safari refuses `Secure` cookies on `http://localhost`
    even though it is a secure context. On loopback the prefix would add nothing anyway.
    Each transport reads only its own cookie name, so neither can stand in for the other.
- **Recent authentication**: adding or removing a passkey, setting or removing the
  password, and creating an API token need a sign-in from the last ten minutes. Otherwise
  the server answers `reauth_required` and the UI asks for the passkey (or the password, in
  `fallback` mode) again.
- **CSRF**: SameSite=Strict, plus checks on every state-changing request and WebSocket
  upgrade: `Origin`, when present, must equal the request's own origin, port included (other
  ports on the same host are other sites' pages, and browsers call them `same-site`), and
  `Sec-Fetch-Site` may not be `cross-site` or `same-site`. A cookie-authenticated WebSocket
  must carry `Origin`. Requests with `Authorization: Bearer` skip these checks: a browser
  never adds that header to a cross-site request, since we grant no CORS. A bad bearer
  token is a 401, never a fall-back to the cookie.
- **API tokens**: `apt_` plus 256 random bits, shown once, stored as SHA-256. Named, with
  scope `read` (`GET` and the sync socket) or `full`, an optional expiry, last-used time,
  and revocation. Each is bound to the space it was made in (see "Spaces"), and works
  there only. Tokens can never manage credentials: account endpoints need a browser
  session. A token can be rolled: its secret is replaced, and its id, name, scope, and usage
  stay. The old secret ends at once, with the sessions it opened (`Credential::Token::made`), and
  an expiry starts again. Finer scopes (`torrents:write`, `admin`, …) and IP-range binding can extend
  this later.
- **Rate limits and lockout**: sign-in and setup calls are limited per client address
  (IPv6 by /64) to bursts of 15 and 30 a minute, and ten consecutive failures lock the
  address out for a minute, doubling up to an hour. Five wrong passwords lock that
  account's password sign-in the same way. Passkey sign-in is never locked per account,
  since it can't be guessed and locking it would only let an attacker lock the owner out.
  Unknown users cost a full argon2 verification, so timing doesn't reveal them.
- **Long-lived sockets**: the sync WebSocket re-checks its credential whenever any session
  or token is revoked, and on every 30-second ping, which catches expiry. It closes with
  code 4401 once the credential is no longer valid.
- **No-auth development mode**: `--insecure-no-auth-loopback` treats direct loopback
  requests with a loopback `Host` as a synthetic local admin. It is refused with a
  non-loopback address or with trusted proxies, and requests carrying proxy headers
  (`X-Forwarded-For`, `Forwarded`, `X-Real-IP`) don't get the free pass, since a local
  proxy would make remote clients look local.
- **Device pairing** (`apitorrent-auth/src/devices.rs`), for the desktop thin client,
  shaped like OAuth's device authorization grant (RFC 8628):
  - The app asks without signing in (`POST /auth/devices/requests`, rate-limited per
    address like sign-in, at most 256 pending, each for ten minutes, in memory). It sends
    its name, its platform and, with pinned trust, the SPKI SHA-256 it pinned. It gets a
    poll secret (256 bits, never shown) and a user code (eight base32 characters,
    `ABCD-EFGH`; case, `-` and `0`/`1`/`8` look-alikes don't matter).
  - The app shows the code and opens `<server>/pair#code=…` in the default browser. A
    signed-in browser session looks the code up (wrong codes count against the address
    like wrong passwords), sees the device's name, platform and address with a warning to
    approve only a code its own app shows, picks `full` or `read`, and approves (recent
    authentication, as for creating a token) or refuses. Typing the code on the Account
    page works the same way.
  - The app polls (`POST /auth/devices/poll`) and receives `apd_` + 256 bits once; only
    its SHA-256 is stored (`devices` in `auth.db`). It works like an API token of the
    approver: its scope, the approver's space, no credential management. A device may
    list and remove only itself (the app signs out on the server when its connection is
    removed or re-paired); the Account page lists every device with its last use and
    address, and removes any. Removal closes its sync sockets.
  - **Registered from the console, without a browser**
    (`apitorrent-auth/src/registration.rs`): the request may carry a token, and is then
    approved at once, after the pin check. With no users yet the token is the setup token
    (printed at startup, ten minutes, replaced when it expires) plus a username, and the
    request makes the first admin (no passkey or password). Afterwards it is a one-use
    token from `apitorrentd register-device [--user NAME]`, which the command line writes
    to `auth.db` (`registration_tokens`, SHA-256 only, ten minutes) while the daemon runs.
    Wrong tokens count against the address. Such a device has full scope and no bound
    space (`space_id` NULL): every space its user is in, as a session. Registration
    tokens aren't printed at startup: logs are often readable by more people (the `adm`
    group) than the data directory, and a token there makes an admin's device.
  - **Account permission and browser sign-in** (`devices.account`, auth migration 6):
    a full-scope device may manage its user's account. Console-registered devices get
    it; a browser approval grants it only when ticked. Such a device may manage API tokens
    (`apitorrent tokens`) without a fresh sign-in, and ask for a browser sign-in link
    (`POST /auth/devices/browser-link`): a third enrollment kind, `browser`, for its own
    user, ten minutes, one at a time (a new one revokes the last), a new random secret
    each time. Redeeming it at `/enroll#token=…` requires creating a passkey (passwords
    are refused even in fallback mode); it adds that passkey and a session, and removes
    nothing. The app opens it with `browser_sign_in`, which keeps the secret in Rust and
    in the URL fragment.
  - **Bound to the pinned key**: when the daemon serves TLS itself, a request whose pin
    isn't the key it serves is refused (something answered in between), and a matching
    pin binds the device: its credential works only while the daemon serves that key. A
    re-keyed server needs its devices paired again, as their pins do anyway. With OS or
    private-CA trust, or behind a TLS proxy (where the daemon can't see the key the app
    saw), a device is unbound but otherwise the same.
  - Pasted API tokens keep working in the app.
- **Roles**: the instance's role (`admin`, `user` or `viewer`) is stored per user, and the
  first user is the admin. An `admin` is a **server admin**: every space, its members,
  creating spaces, instance settings, bans and plugins. Everything else is decided by a
  role held **per space** (`admin`, `user`, `viewer`; see "Spaces"); viewers may only
  read. An instance role of `viewer` caps a user at reading everywhere.
- **Invitations**: everyone after the first admin joins with a one-time link,
  `<server>/enroll#token=<secret>`. The server is the first `--public-url` when there is
  one (passkeys work there), else the address the inviter is using. The secret (256 bits) sits
  in the fragment, as the setup token does, so it never reaches a server or access log;
  the enrollment page reads it, removes it from the address bar, and sends it in request
  bodies only. `auth.db` keeps only its SHA-256 (`enrollments`, with the spaces and roles
  it grants in `enrollment_spaces`).
  - An invitation carries an instance role and a role in each of its spaces. It expires
    after 7 days by default (1 to 30), can be revoked, and works once.
  - **A server admin** invites into any spaces with any instance role. **A space's admin**
    invites only into spaces they administer, and only with the `user` instance role.
    Creating one needs a browser session with recent authentication, as creating an API
    token does; tokens can't invite.
  - The person opening it picks a username and registers a passkey (discoverable,
    user-verified, as at setup), or a password when the daemon runs with
    `--passwords fallback` (a password that can't sign in alone is no way to enroll). The
    page reuses the setup page's hints: an insecure-transport warning, and where passkeys
    work when they don't on this host (with the link carried over).
  - Opening a link is rate-limited and locked out per address like setup and sign-in; a
    wrong, used, revoked or expired secret counts as a failure and is audited
    (`enroll_failed`). The link is checked again inside the transaction that creates the
    user, so two tabs can't both use it.
  - **Joining with an existing account** (`POST /auth/enroll/accept`, a signed-in browser
    session, not an API token): the invitation's spaces go to the caller's own account,
    each at the higher of the role it gives and the one they have; no user is made. The
    same rate limit, one-time use, expiry and audit (`joined`) apply. The instance role
    never changes, so an invitation that makes a server admin can't be joined (409), and
    a viewer cap a server admin set stays. An invitation that would give nothing new is
    refused (409) and stays usable. This is how a space's admins add people who already
    have accounts. `enroll/info` says whether a link can be joined (`joinable`).
- **Managing users** (server admins, recent authentication): list users with their spaces,
  credentials and last activity; change instance roles; disable, enable or delete a user.
  Nobody can do this to themselves, and the last enabled server admin can't be demoted,
  disabled or deleted. **Disabling** deletes the user's sessions at once and suspends their
  API tokens (they work again once the user is enabled); sign-in is refused meanwhile.
  **Deleting** removes the user with their passkeys, sessions, tokens and memberships.
  Either wakes open sync sockets, which re-check their credential and close.
- **Recovery links** are built like invitations, for one existing user (a new one replaces
  any still waiting). Whoever opens it registers a new passkey (or password); the user's
  old passkeys and password are removed and all their sessions end. API tokens stay. A
  disabled user's link works only once they are enabled again.
- **Audit log**: setup, sign-ins and failures, lockouts, re-authentication, passkey,
  password, token and session changes, invitations and recovery links (issued, revoked,
  used, failed), and user changes go to `auth_events` with time, user and client address,
  kept for a year.

## Plugins

Built in M8 (`plans/m8-plugins.md`).

### Runtime: TypeScript on embedded V8

Decided 2026-11-06, replacing the earlier WebAssembly plan. WebAssembly adds a toolchain
most plugin authors don't know, and that cost falls on exactly the people we want writing
plugins.

| Option | Verdict |
|---|---|
| WebAssembly components | Sandboxed and multi-language, but authoring friction is high. Rejected. |
| Bun as the plugin runtime | Great tooling, but it has **no permission system**: every plugin would run with the daemon's full privileges. It can't be embedded either, so plugins would be subprocesses. Rejected as the runtime. **Kept as the authoring toolchain.** |
| Full Node or Deno compatibility | A large surface and a large attack surface. Most of it is never needed. Rejected. |
| Deno's extension crates (`deno_web`, `deno_fetch`, `deno_crypto`) | Checked 2026-11-08: `deno_fetch` brings its own TLS stack with an "ignore certificate errors" switch, `deno_web` brings Blob URLs, BroadcastChannel, Locks and CSS. Rejected. |
| **Embedded V8 with our own globals** (`deno_core` 0.413, V8 150) | TypeScript, fast, in-process, with a small curated API in which every privileged call is an op the host checks against the plugin's grants. **Chosen.** |

- Authors write TypeScript against `@apitorrent/plugin-sdk`, test with `bun test` (the SDK's
  harness plays the host and enforces the same capabilities), and bundle with
  `apitorrent-plugin-build` into `<id>-<version>.plugin.json`: the manifest plus one ES
  module. npm packages work as long as they bundle to plain JS without Node built-ins.
- **A plugin's texts can have translations** (`locales/<language>.json`, bundled as the
  manifest's `translations`). The server answers each reader with the manifest in their
  language and leaves the rest out (`PluginManifest::localized`).
- **Each plugin runs in its own V8 isolate on its own thread**, with a JavaScript heap limit
  (64 MiB) and a separate budget for `ArrayBuffer` memory (64 MiB), which the heap limit
  doesn't cover: a counting allocator refuses allocations past it and the plugin gets a
  `RangeError`. **A watchdog** terminates code that runs more than 2 s without yielding, and
  the heap-limit callback ends a plugin that runs out of memory; both record why in the
  plugin's log and error.
- **Globals**: `fetch` (host-checked, see below), `URL`/`URLSearchParams` (the `url` crate),
  `TextEncoder`/`TextDecoder` (every WHATWG encoding, via `encoding_rs`), timers,
  `structuredClone`, `AbortController`/`AbortSignal`, `Event`/`EventTarget`,
  `DOMException`, `Headers`/`Request`/`Response` (whole bodies, no streams), `crypto`
  (`getRandomValues`, `randomUUID`, `subtle.digest` and HMAC), `atob`/`btoa`, and
  `console` (to a per-plugin log ring of 1000 lines). `Deno`, deno_core's internals,
  `WebAssembly` (its memories escape the budget), `SharedArrayBuffer` and `Atomics` are
  removed. An uncaught error in a timer, a handler or a promise is logged, not fatal.
- **The `apitorrent` API** is the object passed to the plugin's `start(api)`: `torrents`
  (list, get, add, pause, resume, set label, edit tags, seed limits, rate limits, queue moves,
  remove), `app.info` (version, download directory, instance seed limits and queue),
  `events.on` (torrent added, removed, state changed, finished), `kv` (JSON values, 16 MiB
  per plugin), `schedule.every` (jobs that don't overlap and resume their cadence after a
  restart), `settings` (with defaults and change notifications), `http.route`, `auth`
  (sign-in with API tokens, below), `email.send` and `blocklist` (below), `translate`, and
  `roles.provide`. What a plugin says to people is a `Text` from the SDK: an English template,
  its values, and someone else's words. It crosses to the host as such, which adds the
  translations from the plugin's manifest, so an error can be kept and read in any language later. The host reaches the app through the `AppApi` trait, which the core
  implements; those calls run on the daemon's runtime, never on a plugin's thread.

### Capabilities

A plugin's manifest declares everything it may do, and an admin approves it before the
plugin runs. Undeclared calls throw `NotCapable`.

- **`network`**: host patterns for `fetch`: `example.com` (HTTPS on 443), `*.example.com`
  (subdomains), `example.com:8443` or `:*`, and `http://…` to allow plain HTTP. Names are
  compared after IDNA. The host follows redirects itself and checks every hop; it never
  goes from HTTPS to HTTP and drops `Authorization` when a redirect leaves the origin. A
  granted *name* must resolve to public addresses (DNS-rebinding defence); loopback and
  private addresses are reachable only through a grant that names the IP address (or
  `localhost`). TLS is the tracker crate's strict configuration. Bodies are capped (8 MiB
  out, 32 MiB in).
- **`networkFromSettings`**: settings fields whose values are also grants, so a feed reader
  can reach the feeds an admin types in. A URL grants its origin; anything else is read as
  a pattern. Grants update when the settings change.
- **`localNetworkFromSettings`**: the same, for servers that may be on the local network,
  such as Prowlarr's. Exactly the scheme, host, and port that were entered may then resolve
  to a private or loopback address, and every redirect is checked the same way. Only server
  admins can change the settings of a plugin that has it, in a space too: whoever can enter
  an address there can make the server connect to it.
- **`smtpFromSettings`**: settings fields that name a mail server `api.email.send` may use:
  on ports 465 and 587, or only on the port the setting gives. A manifest can't name a
  server itself. The plugin gives the message and the sign-in; the host connects, by
  `fetch`'s rules for addresses, TLS, the proxy, and the network interfaces, and writes the message
  (with `lettre`), so a plugin never speaks SMTP. The connection is encrypted from the
  start or by STARTTLS, and a server that does neither gets nothing. What arrives in
  plain text after the answer to STARTTLS is never read as SMTP. Errors have a code that
  says whether trying again can help, and never hold the password.
- **`api`**: `torrents:read`, `torrents:add`, `torrents:control`, `torrents:files`,
  `torrents:trackers`, `torrents:remove`, `events:read`, `speeds:control`, `speeds:limits`,
  `peers:ban`, `tokens:verify`, `blocklist:write`, and for downloads that aren't torrents
  `downloads:read`, `downloads:add`, `downloads:control`, `downloads:remove`. A plugin adds those
  as the bytes of an NZB file, never as a link: the server would fetch it from wherever it can
  reach, past the plugin's own network grants.
  `torrents:control` changes nothing on disk; moving torrents' files and renaming them
  takes `torrents:files`, and goes through the core's own moves. A plugin's save path is
  relative to the download directory; absolute paths and `..` are refused.
  `torrents:trackers` replaces a torrent's trackers and adds peers, since both learn the
  server's address. `speeds:control` switches the alternative speed limits, `speeds:limits` sets the
  limits in force, and `peers:ban` bans an address. Those three change the whole server: a
  plugin that does it for a caller must allow only server admins.
- **`tokens:verify`** (only with the `api-compat` role): `api.auth.login(token)` checks an
  apitorrent API token a client presented (as a password, say) and returns an opaque
  session id and the caller; `api.auth.session(id)` returns the caller while the session
  lives. The host keeps the sessions, in memory: an hour unused ends one, a restart ends
  all, and every use re-checks the token, so revoking or expiring it ends the session at
  once. The plugin never holds a token, and nothing weaker than a token signs anyone in.
  The caller carries `mayWrite` (false for viewers and read tokens), which a plugin must
  honour on routes it authenticates itself.
- **`blocklist:write`** (not for `spaceAware` plugins, since it applies to every space):
  `api.blocklist.set(list)` replaces the plugin's own blocklist, and `clear()` removes it.
  See "Misbehaving peers" for how long a list stays.
- **`routes`**, **`kv`**, **`schedule`**, **`roles`** (`source`, `api-compat`,
  `dns-provider`, `tracker-adapter`, `search`). A route may declare `"auth": "plugin"` (only with
  `api-compat`): see "Management API and plugin routes".

Plugins get **no** filesystem, process, environment or socket access, and open no
listeners. An admin can mount one plugin's routes at the root of an extra listener with
`--plugin-listen <id>=<address>` (below); the daemon owns that socket.

**Roles** the host calls into:

- `source`: `candidates()` (release candidates for rules).
- `dns-provider`: `setTxt({ domain, name, value })` and `removeTxt(…)`, for ACME DNS-01
  (see "Transport").
- `tracker-adapter`: declares `trackers` (host names, or `*.` and a domain) and provides
  `isUnregistered({ torrent, name, tracker, message })` and optionally
  `findPack({ torrent, name, infoHashV1, infoHashV2, tracker, files })` returning
  `{ magnet }`, `{ torrent: bytes }` or `null` (see "Pack switchover"), and optionally
  `findUpdate(…)` (the same query) returning `{ infoHash, name }` or `null` with
  `fetchUpdate({ tracker, infoHash, name })` returning what `findPack` does (see "Newer
  versions").
- `search`: `sources()` names what the plugin searches (`{ id, name }`), and
  `search({ query, source })` asks one of them and returns hits (see "Torrent search").
- `api-compat`: no calls; it permits routes the plugin authenticates and `tokens:verify`.

**Approval and upgrades.** A new plugin waits for approval; the admin approves a specific
version, and the grants become exactly what it declares. A new version within the grants
replaces the running one at once; one that asks for more waits as *pending*, with the new
capabilities listed in words, while the old version keeps running.

**Settings** are described by a JSON Schema subset (types, titles, defaults, enums,
ranges, lengths, `uri` and `multiline` formats, nested objects and arrays) that the host
validates and the UI renders; unsupported keywords are refused at install. `writeOnly`
strings are secrets, at the top level and in the objects of a top-level list
(`endpoints[].apiKey`): the API never returns them. One in a list is shown as
`{ "secret": "<handle>" }`, which says nothing about it; sending that back keeps the secret,
wherever its item is in the list by then. Whatever a plugin logs or throws has its own secrets
taken out, as they are and as they look in a URL. A secret with
`format: "token"` is a key the plugin checks itself (`remote-add`'s): the form offers
**Generate** (32 random bytes, base64url) and shows the value until it's saved, then
never again.

### Torrent search

`POST /api/v1/search` asks every source that the space's `search` plugins name, each in its own
task (`core::search`), so a slow or broken one holds up nothing. `GET /api/v1/search/{id}` has
the results so far, with how each source is doing and what went wrong; with `since` it waits up
to 20 seconds for something new. A source has 90 seconds. The Add dialog shows it all.

- **Links stay on the server.** They often hold an API key, and so does a tracker's own
  download link. A result has an id, and `AddSource::Search` adds or inspects it. The server
  downloads the `.torrent` file within the plugin's network grants, or from public addresses
  only when the link leads elsewhere, as it does with an add from a URL. A redirect to a magnet
  link is followed. If one source's link doesn't work, the next one's is tried.
- **The same torrent is shown once**: when the info hash is the same, or the page on the
  indexer's website, or the name and size on one indexer. The same name and size on two
  indexers isn't enough, since those are often two torrents. Without any link, a hash makes a
  magnet link.
- A search belongs to its space, stays in memory for an hour after its last use, and takes the
  right to add torrents.
- **Usenet posts** are results too, of the kind `usenet`: a hit with the link of an NZB file. They
  are never merged with torrents. The server fetches the NZB file as it does a `.torrent` file, and
  `POST /downloads/inspect` with the result's id gives it to the dialog, which adds it as it does
  one that was dropped there.
- **`plugins/torznab`** asks [Torznab](https://torznab.github.io/spec-1.3-draft/) endpoints,
  which Prowlarr and Jackett offer for each indexer, and Newznab ones, which Usenet indexers have.
  The type of an item's file tells which it is. It comes without any: the person enters
  each one's URL, API key, and categories.

### Cross-seeding

`core::cross_seed` looks for a finished torrent on the space's other indexers, and seeds what
matches from links to its files. It is made of parts that exist: `search` plugins find candidates,
and the content library finds and links files. `Settings.crossSeed` has the rules.

- **Search**: the title with its season and episode, or with its year, since indexers want every
  word to match and names differ between them. Only results within 2% of the size, with every word
  asked for and no other resolution, have their `.torrent` downloaded: at most 10, two seconds
  apart. What was compared once isn't downloaded again for 90 days.
- **Compare**: each file of the candidate is looked for among the files that are here, by its
  `pieces root` or by sampled pieces. Files too small to have a piece of their own are checked by the
  pieces they share. A candidate with no file that is here is ignored.
- **Add**: a match that is here whole is added stopped, checked in full, and started only if every
  piece is right. One that differs is listed, and someone can add it; `incomplete: "add"` does it
  without asking. One that couldn't be added is listed too, and can be tried again: the log has
  the error.
- **Files**: hard links, or clones where the drive has them. A copy is made only for someone who asks,
  if the library may copy. The links go in `<save folder>/cross-seeds/<indexer>`, or under the
  folder set, and always in a place where nothing exists yet: beside the original, under the same
  name, the match would take the original's files as its own. The engine is copy-on-write on linked
  files, so nothing it downloads can change them. File rules (skipped files, top folder, moving, and
  unpacking) don't apply to a match.
- **Pace**: one torrent at a time, `pauseSecs` apart. By itself (`automatic`, off by default) also at
  most `perDay` torrents an indexer in 24 hours, none again within `repeatDays`, and an indexer that
  fails is left alone for an hour, then longer. A search someone asks for isn't repeated within an
  hour. When each indexer was asked is in the database, by the indexer's name, so a restart doesn't
  start over.
- **The torrent added** has the tag `cross-seed` and no label, since other programs look for their
  downloads by label. It keeps its own trackers and private flag, and isn't searched for itself.
- **I2P**: indexers are on the ordinary network, so a torrent that is only on I2P is never searched
  for, and what was found before it moved there can't be added.

### Management API and plugin routes

- `GET/POST /api/v1/plugins` (list, install a bundle), `GET/DELETE /api/v1/plugins/{id}`,
  and actions under `/api/v1/plugins/{id}/-/`: `approve`, `enable`, `disable`, `logs`,
  `settings`. The `-` segment keeps them apart from plugin routes.
- **Admin only.** Installing, approving and uninstalling also need a browser session with
  recent authentication (like creating an API token), and go to the security audit log;
  enabling and disabling work with a full-scope token, so a script can switch a plugin off.
- **Plugin routes** are everything else under `/api/v1/plugins/{id}/`, with ordinary API
  authentication (viewers may `GET`). The plugin learns who called but never sees
  `Cookie` or `Authorization`, can't set cookies, and its responses carry
  `Content-Security-Policy: sandbox; default-src 'none'`, so it can't run script as this
  origin.
- **Routes the plugin authenticates** (`"auth": "plugin"`, `api-compat` plugins only, and
  said in words at approval) take requests without apitorrent sign-in, for other clients'
  logins (qBittorrent's `auth/login` and `SID` cookie). The server asks the host how the
  matched route authenticates before deciding; the host checks again before calling the
  plugin. A request that did sign in (bearer token, session, loopback with auth off) still
  names its caller, and a bad bearer token is still a 401. Such a route sees the request's
  cookies other than apitorrent's session cookies, and may set host-only cookies (no
  `Domain`) not named like apitorrent's. The Origin and Host checks apply as everywhere.
- **`--plugin-listen <id>=<address>`** serves one plugin's routes at the root of an extra
  listener (`/api/v2/…` there is `/api/v1/plugins/<id>/api/v2/…`), for clients that can't
  take a URL base. It is the API's router with the path rewritten, so the host check,
  authentication, sandboxing and listen rules are the same, and it shares built-in TLS.
  Management paths (`/-/…`) and dot segments get a 404. `--plugin-listen <id>@<slug>=<address>`
  serves that space's instance: every request there is in the space, as under
  `/s/<slug>/` (a token of another space gets 403). The space must exist at start.
- The UI's Plugins page (`/plugins`) installs, approves, enables, shows logs and permissions,
  and renders each plugin's settings form. A plugin that serves `POST /test` gets a **Send a
  test** button there; it tries the saved settings and answers
  `{ "results": [{ "name", "ok", "problem"? }] }`, one for each service it tried.
- On disk: `<data dir>/plugins/plugins.db` (versions, grants, settings, KV, schedule) and
  `bundles/<sha256>.js` (content-addressed, checked on load). `--no-plugins` turns the host
  off; the endpoints then answer `plugins_disabled`.

### External integrations

Anything that speaks the HTTP API with a scoped token is an external integration, in any
language and any runtime, Bun included. Plugins are for code that should live inside the
daemon, be managed by it and stay sandboxed. External integrations are for everything else.

### First-party plugins

They prove the plugin API, and they ship in the box:

- **`rss`** (built): RSS 2.0, RSS 1.0, Atom and JSON feeds; include and exclude expressions
  per feed; label, folder and paused per feed; deduplicated by guid; a new feed's existing
  items are only marked seen unless *backfill* is on; conditional requests; failed adds
  retried. Provides the `source` role: offers the items that pass a feed's filters to
  rules, and adds them directly unless the feed's `addDirectly` is off.
- **`ubuntu-releases`** (built): new Ubuntu release torrents (LTS or all, chosen flavours
  and architecture) from `meta-release` and the release directories. Provides `source`:
  offers each release to rules (see "Automation"); adds directly only if asked.
- **`qbittorrent-api`** (built): qBittorrent's Web API v2, so Sonarr, Radarr, Prowlarr,
  autobrr, cross-seed and friends work unchanged. It answers as qBittorrent 4.6.7 (Web API
  2.9.3) under `/api/v1/plugins/qbittorrent-api/api/v2/` (the *arr apps take
  `/api/v1/plugins/qbittorrent-api` as their URL base) or at the root of a
  `--plugin-listen` port. Off until approved and enabled.
  - **Sign-in**: `auth/login` takes any username and an API token as the password
    (`tokens:verify`); the `SID` cookie is the host's session id. Unauthenticated calls
    get 403, which tells clients to sign in again. Writes need `mayWrite`.
  - **Mapping**: categories are labels (a category's folder, kept by the plugin, is a path
    inside the download directory); tags are tags, and the plugin keeps only a list of those
    clients used, since in qBittorrent a tag outlives its last torrent; `hash` is the v1
    info-hash (or the truncated v2 one); states map to qBittorrent's (`stalledUP`,
    `pausedDL`, `forcedDL`, `metaDL`, …); share limits map to seed limits (`-2` follows the
    instance, `-1` none); `topPrio` and friends move the queue (409 without queueing, as
    qBittorrent); `setLocation` and the renames go through the core, and paths outside the
    download directory are refused; the speed limits mode is the alternative speed limits,
    and `transfer/setDownloadLimit` and `setUploadLimit` set the limits in force; only a
    server admin's token can change those or ban peers; `temp_path` is the folder for
    unfinished files; an SSL torrent's private key can be set, but reads as empty, and setting an
    empty one keeps it. qBittorrent's file priorities 1, 6, and 7 are 4 (normal), 6, and 7 here.
  - **`server_state`** has the server's own numbers: totals, ratio, connections, DHT nodes,
    and free space. For what apitorrent doesn't measure (wasted bytes, and the disk cache's
    queue, hits, and overload), it has what qBittorrent sends when there is nothing to
    report, because some clients can't read the answer without those fields.
  - **Errors**: 400 for a missing parameter, 404 for an unknown endpoint or torrent, 409 with
    the reason when apitorrent refuses. `reannounce` counts a torrent that hasn't started as
    done, since it announces when it starts.
  - **Approximations**: completion time and last activity are approximate, a torrent's session
    totals are its all-time totals, a peer's relevance is 0 unless it has the whole torrent, and
    `sync/maindata` and `sync/torrentPeers` are always full updates.
  - Tested by replaying pinned conversations of Sonarr (shared by Radarr and Prowlarr),
    autobrr, cross-seed, qBitController (Android and iOS), qBitControl (iPhone), and qRemote
    (iPhone), multipart layouts included, and end to end in Rust. The three phone apps'
    conversations are written from their source, and check the fields they show. qBitController's
    desktop build was also run against a daemon; none of the apps was run on a phone.
- **`sabnzbd-api`** (built): SABnzbd's API, so the *arr apps hand over their Usenet downloads the
  way they do to SABnzbd. It answers as SABnzbd 4.5.5 at `/api/v1/plugins/sabnzbd-api/api`. Off
  until approved and enabled.
  - **Sign-in**: the API key (or the password) in each request is an API token. The plugin keeps
    the session it gets for it, in memory. The key is in the URL, so the server's log leaves out
    what comes after the `?` of plugins' routes. SABnzbd's API changes things with GET, which the
    CSRF guard lets through, so a GET changes something only with a key in it: being signed in to
    apitorrent isn't enough.
  - **Mapping**: categories are labels. Clients refuse a category they aren't offered, so the
    settings list some. A post is in the queue until all of it is here, and in the history from
    then on, as `Verifying`, `Extracting`, `Completed`, or `Failed`. The *arr apps take a failed
    one for a bad release and look for another, so what isn't the release's fault doesn't fail: one
    that needs a password, or whose news server refuses the sign-in, is a paused one in the queue,
    and a full disk gives the message SABnzbd has for it, which they show as a warning.
  - **Removing** an unfinished one removes what is there too, to the trash or for good as the
    server's settings say. Of a finished one the files stay, also
    with `del_files`, as in SABnzbd.
  - Pausing and resuming everything goes over the Usenet downloads there are: new ones start.
  - Tested by replaying what Sonarr and Prowlarr send, written from their source, and end to end in
    Rust, with a news server of the test's own.
- **`remote-add`** (built): `GET /add?key=…&url=…` fetches a `.torrent` and adds it, for
  links injected into a tracker's pages by the user's own script there, which can only
  open a URL: no `Authorization` header cross-site (no CORS preflight is ever granted) and
  no cross-site POST (the CSRF guard). So the key is in the query string, and narrow: the
  plugin's own write-only setting (not an API token, which is `read` or `full`), compared
  in constant time, good only for adding, and only `.torrent` files from the hosts in its
  `hosts` setting (`networkFromSettings`; redirects re-checked per hop). No magnets.
  Space-aware: a key per space. Replies with a page (sandboxed, so no `window.close()`),
  or with `reply=image` a GIF on success and an error status otherwise, for an `<img>`'s
  events. Needs the `api-compat` role for its `"auth": "plugin"` route.
- **`notifications`** (built): a message through ntfy, email, Telegram, Slack, Pushover,
  Gotify, Discord, or a webhook when a torrent is added, finishes, or has an error.
  Space-aware. The messages are in the language of its settings, since nobody asks for them.
  Every address that carries a key (the webhook's, Slack's, and Discord's URLs,
  ntfy's topic), every token, and the mail server's
  password is a write-only setting; logs and test results name the service and its host,
  never a URL, and never repeat an HTTP answer's body (a mail server's reason is shown, with
  the password taken out). Redirects aren't followed. Names are only ever text:
  escaped and with mentions off for Discord, as plain text for Slack and Telegram. Events within three seconds share a message, except on a webhook, which gets
  each. Busy or unreachable services are tried four times over about three minutes
  (`Retry-After` is followed). What waits is in memory only.
- **Sources** (planned): Raspberry Pi images, open-data publishers.
- **`cloudflare-dns`** (built): ACME DNS-01 through Cloudflare's API with a token scoped
  to the zone; finds the zone by walking up the name unless a zone id is set; quoted TXT
  content; removes only the record with the given value.

**Shipping them.** `bun run build:first-party` builds every `plugins/*` into
`dist/first-party-plugins/`; `apitorrentd` built with the `first-party-plugins` feature
(release builds) embeds them. On every start the daemon offers them to the host, which
installs each as an upload would: a new plugin waits for approval (nothing runs until an
admin approves its capabilities, and it starts disabled), a newer version within the
grants upgrades, one asking for more waits as pending. A version is offered once; an older
version than the installed one never is; a plugin an admin uninstalled is never offered
again (the store remembers offers). Decided 2026-11-09.

## Content library (cross-torrent file sharing)

This is one of apitorrent's new features, and it is designed in from the start.

### Model

- A **storage root** is a directory the instance manages, such as `D:\torrents` or
  `/srv/torrents`. It has an id, a volume identity, and capabilities: hardlink, reflink and
  symlink support, and whether it is case-sensitive.
- A **content item** is one verified file, identified by size plus its strongest known hash:
  the BEP 52 merkle root (`pieces root`), a full-file SHA-256, or a v1 piece-hash fingerprint.
  It has one physical location.
- A **placement** is a torrent's view of a file: `(torrent, file index) → content item`,
  materialised at the torrent's save path.

Because the engine's storage works through placements, sharing is native. Two torrents
that share a file both read from the same content item. Links are only needed when a user
wants to see the file at a path of their own.

### Materialising placements on disk

In order of preference, when torrent B's visible layout needs file X that the library
already has:

1. **Hardlink** on the same volume (NTFS, ext4, APFS, …). Built: no extra space, and
   each torrent keeps a normal file at its own path.
2. **Reflink / copy-on-write clone** (Btrfs, XFS, APFS, ReFS). Built, through the
   `reflink-copy` crate. It is also how the engine unshares a linked file before
   changing it, so that costs no space or time where the filesystem can clone.
3. **Copy**, when the volumes differ and the library setting allows it (on by default:
   reading a local disk beats downloading).

Symlinks aren't used: on Windows they need a privilege, and a deleted target breaks them.

**Linked files are copy-on-write in the engine.** Before writing into a linked file, the
engine compares the bytes. Equal bytes are skipped. If anything would change, it first
replaces its link with a private copy, so the other torrent's file is never modified
through a link. That matters for v1 matches, where only the interior pieces were checked
and the bookend bytes (an ID3 tag, say) can differ. The flag is stored per file and
survives restarts.

The design began with a shared "content item" that both torrents' storage would read
through, so links wouldn't be needed for seeding. Hard links give the same sharing with
far less machinery, and each torrent's directory is a real, complete set of files.

### Matching (the "pack" case)

When a torrent is added, before it starts (and later, while it runs: see "Live sharing
between running torrents" below):

1. **v2 or hybrid torrents**: an exact match on `(length, pieces root)`. No I/O is needed to
   trust it.
2. **v1 torrents**: look for candidates by `(length, normalised name)`, then by length alone.
   Verify every piece that lies **wholly inside** the candidate file against the new
   torrent's piece hashes. If all of those pieces pass, the file matches. Pieces at a file
   boundary that straddle a file we don't have are the only ones downloaded. Before any
   of that, a candidate with the same piece length and alignment is compared by its own
   v1 piece hashes: if none of the pieces that would be read has the new torrent's hash,
   reading would find nothing, so it is skipped (`library::Prefilter`). The first four bytes
   of those hashes always stay in memory, whatever became of the rest (see "Piece hashes").
   Without this, a library of same-length files made the n-th add ask n torrents for
   their state.
3. A boundary piece that overlaps a shared file is assembled in a **staging area**. Once it
   verifies, only the bytes that belong to files this torrent owns are written out. The
   shared file is never written to.

The old torrent keeps seeding from the same content item. Removing a torrent removes its
placements, and a content item is deleted only when no placement and no retention rule
still references it.

### Going further than file-level matching

- **Bookends.** Built. A v1 piece that straddles file X (which came from the library) and
  a neighbour Y that has to be downloaded is held back from peers until X's part is read
  from disk: every 16 KiB block lying wholly inside X is filled from the library copy,
  only the rest is requested from peers, and the whole piece is hashed in the piece
  buffer as usual. If it fails, nobody is blamed and the piece is downloaded again
  entirely from peers. At most four such pieces per torrent wait for peers at once, and
  only when the memory budget has room. (Not built: marking the candidate as a different
  version when the clean copy disagrees in X's range. The engine's copy-on-write already
  keeps the other torrent's X intact.)
- **Piece-level reuse.** Built. Every piece that verifies is genuinely the torrent's data,
  even when the file as a whole doesn't match (a repack that changed one region, say).
  Matching reads up to 8 pieces spread across a same-length candidate. All passing is a
  full match, which is hard-linked. Some passing is a partial match, which is cloned or
  copied. Either way the new torrent's check keeps every piece that verifies, so only the
  rest is downloaded. A change the sampling misses is still safe: the file is linked, and
  the engine unshares it before writing the differing piece.
- **Supersession waits for proof.** A source counts as superseded only once the new
  torrent's own check has verified every piece wholly inside each matched file. Sampling
  alone can miss a changed region, and retiring a torrent on a guess would be wrong.
- **v2 needs no bookends.** v2 files start on piece boundaries, so `pieces root` matches
  exactly. Piece layers then pinpoint which pieces differ when the roots don't match.
- **Fingerprints for future torrents.** Built. In idle time the library computes the v2
  `pieces root` and full SHA-256 of each complete file that came from a v1 torrent (one
  read, rate-limited, default 16 MiB/s, paused while a torrent is checking). They are
  stored by path with the file's size and modification time, and a stale one is never
  used. A later v2 or
  hybrid torrent of the same file then matches with no I/O at all. v1 candidates are
  still found by length (and name) and then checked by hashing at the new torrent's
  alignment, which costs one read of the candidate file.

### Retroactive dedupe

Matching at add time can't help with copies that already exist: two torrents of the same
file from different trackers, downloaded before either knew of the other. A background
pass (`apitorrent-core`'s `dedupe` and `library_index` modules) merges them.

- **Setting**: `library.dedupe` is `off`, `report` or `on` (the default). A pass runs a
  few minutes after start, then hourly, and soon after any torrent seen downloading
  finishes, so a new torrent's duplicates go at once; passes are skipped while a torrent
  is checking. "Report" finds and counts, changing nothing. "On" merges. A server admin's
  **Deduplicate now** (`POST /library/dedupe`) merges in both modes; with `off` it is
  refused.
- **Imported torrents are the admin's call.** Files of torrents imported from another
  client (the `imported` table, see "Importing from other clients") are never replaced by a
  background pass: that client may still be running them. They are reported as held
  (`heldBytes`, `heldFiles`), and only **Deduplicate now** replaces them. Where a group
  has one, an imported copy is the one kept, so new copies can still be merged into it
  automatically. If the list of imported torrents can't be read, the pass only reports.
- **Finding copies**: the complete files of every torrent's primary entry, 64 KiB and up,
  of torrents not being checked. Only sizes held by two or more separate files (by file
  identity: volume and file index, so existing hard links count once) are hashed; their
  full SHA-256 comes from the fingerprint store, or is computed in the same rate-limited
  idle read (`library.fingerprint_rate`) and stored there. Copies are grouped by size,
  hash and volume.
- **What is merged**: in each group an imported copy is kept if there is one, then the copy
  with the most links already, then the first path. Another copy is replaced only when every one of its links is a file the
  library knows: a copy also linked from elsewhere (another space's placement, a user's
  own link) would stay on disk anyway, so it is reported as not mergeable and left alone.
  Library-folder files are never part of dedupe.
- **The swap**, per copy: both files are read again in full and compared byte for byte,
  the copy's SHA-256 is checked against the planned one, and both must still have the
  size and modification time they were hashed at. Then, with the copy's torrent holding
  the file (`TorrentHandle::replace_file`: every engine read and write of it waits), the
  size and time are checked once more, the keeper is hard-linked (or, where hard links
  fail, cloned) to `<name>.apitorrent-dedupe` beside the copy, the torrent is checked not
  to have started a check, the keeper's files are marked linked, and the link is renamed
  over the copy. A rename replaces the name atomically, so the path always names a valid
  file; any failure removes the temporary link and leaves the original. A temporary link
  a crash leaves behind is removed by the next swap. Both sides are marked linked, so the
  engine's copy-on-write keeps either torrent from changing the other's file.
- **Spaces**: dedupe is server-wide data plumbing, like matching. Its numbers
  (`GET /library`: sets found, bytes and files mergeable, not mergeable, still to read,
  and bytes and files freed over the instance's life) are aggregates for server admins;
  no file names leave the server through them.

### Library folders (files outside torrents)

A server admin adds **library folders** (`POST /library/folders`, Settings → Library): an
existing media folder, say, or where removed torrents' files were left. Their files become
candidates when a torrent is added, after the torrents' own files.

- **Index**: `apitorrent.db` migration 12, `library_folders` and `library_files` (path,
  size, modification time, and the v2 root and SHA-256 once fingerprinted). A walk is
  rate-limited (a short pause every 200 entries), doesn't follow symbolic links, skips
  apitorrent's own temporary files, and records new, changed and removed files; a changed
  file loses its fingerprint. Walks run when a folder is added, every
  `library.folder_rescan_hours` (default 6; 0 means only by hand), and on
  `POST /library/folders/{id}/scan`. Fingerprints are computed lazily in idle time at the
  fingerprint rate, paused while a torrent is checking.
- **Matching** (`folders::find_matches`): for each file no torrent matched, by `pieces
  root` with no I/O when the folder file's fingerprint is current (same size and time
  now), otherwise by length, same name first, then up to 8 sampled pieces at the new
  torrent's alignment, as for torrents' files. A stale fingerprint is never trusted. Folder
  files are looked up in the database by size at add time, not held in memory.
- **Read-only sources**: a full match is hard-linked into the torrent's save path (the
  engine treats the link as copy-on-write), a partial one cloned or copied. apitorrent
  never writes, renames or deletes a folder file; removing a folder forgets its index
  only, and removing a torrent with its files deletes only the torrent's own link.
- **Kept files**: removing a torrent with "keep files" records its complete files that lie
  under a library folder at once, with the v2 root (from a v2 torrent) and the fingerprint
  carried over, so the next torrent of the same file can match it with no I/O and no walk.

### Live sharing between running torrents

Matching at add time only sees complete files. The core's `share` module keeps going
while torrents run, driven by the engine's stream of verified pieces
(`Session::piece_events`):

- **Re-matching.** When a file a torrent still needs is complete in another torrent (it
  finished downloading there, or the torrent was added with the file already on disk),
  and the needing torrent has no piece touching that file yet, the file is **adopted**:
  hard-linked for a full match (same root, a current fingerprint, or every sampled piece
  passing), cloned or copied for a partial one. The engine swaps the file in under its
  storage locks and re-hashes just the pieces touching it
  (`TorrentHandle::adopt_file`). A file with any piece had or in progress is never
  replaced, so verified data is never clobbered and no in-flight write is lost.
- **Piece sharing.** Two torrents whose files are believed to hold the same bytes form a
  *pair*: the same length and `pieces root` (from the torrents or a fingerprint) is
  trusted; for v1, the same length is a candidate (same-named first, at most eight per
  file), confirmed by the first piece that verifies and dropped if that piece fails. A
  confirmed pair that fails four pieces is dropped too (a repack). Whenever a source
  verifies a piece, each piece of the needing torrent whose bytes are now all verified in
  sources is read from the sources' files and offered to it
  (`TorrentHandle::offer_piece`). The needing torrent hashes it against its own piece
  hash and writes it through its normal storage path, so linked files stay
  copy-on-write. Piece sizes and alignments may differ: pieces map through byte ranges of
  the files, and a needing piece that spans several files needs a pair for each. Two
  torrents downloading the same file at once therefore download it once between them.
- **Bounds.** One piece is read at a time, off the async runtime, at no more than
  `library.shareRate` bytes per second (default 64 MiB/s; 0 turns live sharing off).
  Looking for new pairs costs a round trip to each candidate torrent's actor, so it runs
  at most every 2 s while pieces arrive and every 15 s otherwise. Every step looks
  torrents up by id again, so removing either torrent mid-way only drops its work.

**Provenance.** Each file records where the library supplied its bytes from: the source
torrent (id and name), the method (hard link, clone, copy, piece sharing) and the bytes
verified without downloading, including bookend blocks. It is stored per torrent id and
file (`file_reuse`, migration 13), goes when the torrent's last entry is removed, and is shown in the
Files tab ("Reused from Show S01 (hard link), all of it"), as the torrent's total in its
details, and as the instance's total in the status bar.

### Unwanted files and the part store

A torrent's save directory only ever holds files the user wants. Deselecting a file
removes it from that directory.

- Bytes of unwanted files that come in as part of boundary pieces go to a **part store**,
  never to the save directory. It holds one sparse slot per piece, managed by apitorrent in
  its data directory. It keeps those boundary pieces verifiable and seedable.
- **Deselecting a file that already has data** moves it out of the save directory:
  - The boundary bytes that neighbouring wanted files still need go to the part store.
  - The rest goes to a managed **held** area (a rename, so it lives on the same volume as
    the save path) or is deleted, depending on the per-torrent retention setting, which
    defaults to *hold*.
  - Re-selecting a held file moves it back with no download. Held data is listed in the
    UI, counts against a quota, and is purged when its torrent is removed (or by hand).
- Files the user wants are written in place while downloading. An optional
  "incomplete" suffix or directory keeps partial wanted files out of view too.

### Pack switchover (superseded torrents)

Some trackers publish single-episode torrents, then a season pack, then delete the
singles. apitorrent automates the switch:

1. Adding the pack matches its files against the library, so nothing is downloaded twice.
   Each single whose files are all covered by the pack is recorded as **superseded by**
   it.
2. The single keeps seeding until it is **retired**. Retirement happens when the tracker
   reports it unregistered, or a rule or the user retires it. Its content stays, because
   the pack references it.
3. Spotting "unregistered" is tracker-specific. Core ships a default set of
   announce-failure patterns. A **tracker adapter** plugin replaces them for the trackers
   it names (`isUnregistered`); one that doesn't answer retires nothing.
4. **Pack lookups.** A torrent whose (adapted) tracker says it is gone, and which nothing
   supersedes yet, is offered to the adapter's `findPack`, at most every six hours. The
   pack it names (a magnet or `.torrent` bytes, fetched by the plugin under its own
   network grants) is added next to it, with its label and tags; library matching reuses the
   files, the pack supersedes the single once its check proves them, and the next pass
   retires the single. All of this follows the `retireSuperseded` setting. The core sees
   adapters through `apitorrent_plugin_api::TrackerAdapters` (`apitorrent-core`'s
   `adapters` module); the plugin host implements it.

### Newer versions

Other trackers publish a new torrent for each version of a release and drop the old one.
The new version needn't share a file with the old one, so library matching can't link them;
a tracker adapter does:

1. A torrent its adapter calls unregistered, and which has no pack, is offered to the
   adapter's `findUpdate`, at most every six hours. The answer is the newer version's
   info-hash and name.
2. If the space already has that version, the two are linked. If not, `fetchUpdate` supplies
   it, and it is added next to the old one with its label and tags. A torrent whose info-hash isn't
   the one named is refused.
3. Once the newer version is complete and checked, `library.updatedVersions` decides:
   `keepSeeding` (the default) leaves the old torrent linked, `removeKeepFiles` removes it
   and keeps its files, and `removeDeleteFiles` removes them too (see "Removing files, and the
   trash"), unless another torrent uses one of them.

## Resource limits

Limits form a hierarchy: session, then **space**, then **group**, then torrent, then peer.
A space's limits cover all of its torrents (see "Spaces"); a group is a named set of
torrents, selected by label, tracker or rule, in any space. The tightest level that applies
wins. Queue slots work the same way: each space's are planned first, then the instance's
across every space.

- **Bandwidth:** download and upload rates through hierarchical token buckets, with
  protocol overhead counted separately and optionally exempt.
- **Memory:** a byte budget for in-flight piece buffers and the write queue, at session
  level and optionally per group or torrent. When it is exhausted the picker stops
  starting new pieces and finishes the ones in progress first.
- **Connections:** open connections per session, group and torrent, plus half-open
  (connecting) attempts at once and new connection attempts per second.
- **Queueing:** the number of active downloads and seeds, like Deluge's queue. A torrent
  started by force (`PUT /torrents/{id}/force-start`) always runs, and is counted first, so
  the others make room for it. It stays forced across restarts until it is paused. Seed
  limits still stop it.

## Misbehaving peers

One failed piece is not proof: several peers usually contributed to it, and honest peers
occasionally send bad data. Peers are scored, and banned only on evidence.

1. If every block of a failed piece came from one peer, that peer is at fault.
2. Otherwise the digest of each block is recorded along with who sent it. The piece is
   downloaded again, preferring a single peer, and suspects are put **on parole**: they
   are assigned only whole pieces, so a later failure is attributable. When the piece
   passes, block digests that differ from the good copy prove which peer sent bad data
   (libtorrent calls this "smart ban").
3. For v2 torrents, merkle hash requests give block-level proof immediately.
4. **Proven bad data means a ban.** The peer's IP is banned for the session's ban period,
   which escalates on repeat offences and is global, since poisoning tends to span
   swarms. An unproven involvement costs trust points, and repeated involvement leads to a
   ban.
5. Protocol violations, such as oversized or unrequested blocks or a bad handshake,
   disconnect the peer and count against its trust. Slow peers are only snubbed, never
   banned.
6. IP blocklists in the common formats (P2P, DAT, CIDR; plain, gzipped or zipped) come from a
   file or a URL in the settings, refreshed on an interval or on request
   (`POST /blocklist/refresh`; `GET /blocklist` is the status). The last list that loaded is
   kept in the data directory: it is in force before the first torrent starts, and stays when
   a refresh fails or brings nothing readable. `--blocklist` is a second list beside it.
   Downloads go through the proxy when trackers do. Only server admins see the URL's query.
   Each plugin with `blocklist:write` can supply one more list. It is kept the same way, also
   when the plugin fails, and goes when the plugin clears it, is disabled or is uninstalled.

## File naming policy

Each storage root has a naming policy:

- **portable** (the default): Windows rules everywhere, so a directory can be shared over
  SMB, moved to exFAT, or opened from any OS with the same names.
- **native**: only the rules of the host filesystem, plus the rules that are always
  enforced: no `..`, no separators and no control characters.

The policy is forced to portable when the root is on a filesystem that needs it (NTFS,
exFAT or FAT mounted on Linux, or SMB). The torrent path to disk path mapping is always
stored, so renames are reversible. Seeding and library matching use torrent paths and
hashes, never disk names.

### Renaming

- `PUT /torrents/{id}/name` changes the name a torrent is shown under, and nothing else. Its
  magnet link and everything peers and trackers see keep the torrent's own name.
- `POST /torrents/{id}/rename` renames a file or a folder on disk while the torrent seeds.
  `TorrentFile.path` is the new path, and `originalPath` the torrent's own.
  `TorrentSummary.root` is the file or folder on disk when it isn't the shown name.
- New names must work on every system whatever the root's naming policy, and must be free: in
  the torrent, among other torrents' files, and on disk. Names a torrent already has may stay.
- Only the torrent's own files are renamed, one by one, through the journal that moves use. If
  one fails, the others get their old names back. A file someone else put in a renamed folder
  stays where it is.
- Move when complete comes from the torrent, else its group (by label), else its space, else
  the server. Only the torrent's own setting moves files that are complete already. The others
  apply to what completes from then on: each entry keeps the files that stay where they are
  (`files::FileOptions::stay`), and a wanted, complete file that isn't among them is due, also
  after a failed move or a restart. Files get in there when the torrent completes and nothing
  moves them, once they are where the setting sends them, when someone moves the finished
  torrent, and when it was imported complete or its files were there when it was added.
  `moveFinished` in `PATCH /torrents` clears the list, so finished files move after all.
- Move-when-complete rules match the torrent's own names, so a rename never sends a file to
  another place.
- In several spaces, each entry has its own names for its own files.

### Unfinished files

- `Settings::unfinished` names a folder for files that aren't complete yet, an ending (`.part`)
  for their names, or both. It is decided when a torrent is added (`core::unfinished`), so
  torrents already here stay as they are, and so do imported ones.
- Each torrent has its own folder in there, `<name> [<start of its id>]`. A file that is at its
  final place when the torrent is added, or comes from the content library, stays there.
- A completed file gets its own name at once. The files leave the folder together, once every
  wanted one is complete, through the journal that moves use. Where move-when-complete sends a
  file, it goes straight there.
- A torrent counts as finished (`completedAt`, the `torrentFinished` event, and programs) once
  its files are at their final place. A file that can't get there shows why, and isn't waited
  for.
- `TorrentSummary.unfinishedDir` and `TorrentFile.unfinishedPath` say where the files are for
  now. `TorrentFile.path` never has the ending.
- In several spaces, only the entry whose files the swarm uses has unfinished ones. The others
  get their files when they are complete, as before.

### Reserving disk space

- `Settings::reserve_space` has the system set aside each file's whole length before the torrent
  asks for its first piece (`engine/src/reserve.rs`). It is decided when a torrent is added, like
  the unfinished folder, so the files of torrents already here never change.
- Linux: `fallocate`; macOS: `F_PREALLOCATE`; Windows: the length of a file that isn't sparse.
  Nothing is filled with zeros, and `SetFileValidData` is never used, because it shows what was on
  the disk before. The file is then asked how much it has. Where that isn't enough, the torrent
  goes on with sparse files (`TorrentSummary.reservation` says `unsupported`).
- It happens on a thread of its own. The torrent stays connected meanwhile, and asks for nothing.
- Windows fills with zeros up to a write that lands beyond all earlier ones, and lets nobody read
  the file until that is done. The engine closes such a gap in steps of 64 MiB, with reads in
  between.
- With a free-space floor, reserving must leave the floor free; otherwise the torrent waits, and
  goes on by itself when there is room. Without a floor, a full disk stops it with an error that
  says how much is missing. Either way, the files made for it are removed again.

### Free-space floor

- `Settings::min_free_space` is how much to keep free on every disk torrents download to; 0 is
  off. `core::disk_floor` asks the disks every 2 seconds, each on a thread of its own, so a
  network drive that hangs holds up nothing.
- Below it, the torrents downloading there ask for no more data
  (`TorrentHandle::hold_downloads`). They stay connected and keep uploading. What was asked for
  before still arrives (about 3 seconds' worth), so the floor can be passed by that much. They
  go on at the floor plus a twentieth of it (64 MiB to 1 GiB).
- A torrent started by force waits too, and keeps its queue slot. In the queue, the others that
  wait come after those that can go on.
- `TorrentSummary.lowSpaceOn` is the folder a waiting torrent downloads to.
- The content library gives a waiting torrent nothing either. A copy or a move to another disk
  that would go below the floor isn't started; moves of completed files are tried again every
  5 minutes.

### Removing files, and the trash

- Removing a torrent keeps its files, moves them to the trash, or deletes them for good
  (`core::trash::RemovedFiles`; `DELETE /torrents/{id}` with `trash=true`, or `deleteFiles=true`
  and `trash=false`). Whoever only says `deleteFiles` gets what `Settings::trash.by_default`
  says: plugins, the qBittorrent-compatible API, seed limits, and updated versions.
- Either way, a file that another torrent uses stays, in any space and under any info-hash. So
  do all the files of a torrent that another client still has.
- The trash is a folder named `.apitorrent-trash` at the top of the storage folder, or of the
  part of it that is on the file's drive. Moving there is a rename, tried first with an empty
  file. There is no falling back to a copy or to deleting: if it can't be done, the torrent stays
  and seeds on, and the answer (409, `trash_failed`) says why.
- What was where is written down before the first file moves (`trash` in the database), and the
  torrent goes in the same transaction that says all files are there. After a stop in between,
  the next start puts them back before any torrent runs.
- Server admins see what is in the trash, how much deleting it frees, put items back, and delete
  them (`/api/v1/trash`). Items go by themselves after `keep_days`, unless one of their drives is
  away. Only the files an item lists are ever deleted, and never through a link.
- The desktop app on Windows and macOS uses the system's own trash instead. On Windows, files
  that don't fit in the Recycle Bin are refused, because Windows would delete those for good.
- Nothing is saved, moved, or looked for in a trash.

**Files that nothing uses** (`core::leftovers`, `/api/v1/leftovers`, server admins only): a look
through the storage folders lists the files that nothing uses, and what someone picks from that
list goes to the trash. Looking never changes anything.

- A file counts as used by its path, by its identity on disk (a hard link of a torrent's file is
  used under any name), or by name, size, and time together. When in doubt, it isn't listed.
- Left out: unfinished files and their folder, library folders, watch folders, links and aliases
  that rules made, every trash, files other torrent clients have, and files that changed in the
  last hour. If the files of a client that torrents were imported from can't be read, the look
  fails rather than list them.
- Before anything moves, each file is looked at again: it must be the same file as on the list,
  and still unused. Links are never followed.

### Unpacking archives

When a torrent finishes, its RAR archives (with volumes), ZIP archives, and 7z archives can be
unpacked (`core::unpack`). The setting is the server's (`Settings::unpack`), a label group's, or a
torrent's own, as with moving completed files. `POST /torrents/{id}/unpack` unpacks what is
complete and isn't unpacked yet, whatever the setting says. Turning the setting on doesn't unpack
torrents that finished before. It is a core feature, because plugins can't read files.

- **Where to.** Each archive gets a new folder with its name: next to the archive, or at the
  archive's own path in the torrent below the folder that was chosen. The archives stay as they
  are, so the torrent seeds on.
- **How.** One torrent at a time, as a job of its space. An archive is unpacked to a temporary
  folder next to its place, which is renamed when everything in it is right. After a stop halfway,
  the next start deletes the temporary folder and begins again.
- **Never over anything.** If the folder is there already, it is left alone. If it has every file
  of the archive with the right size, the archive counts as unpacked before; otherwise it fails.
- **Archives come from strangers.** `apitorrent-unpack` reads the whole list of names before it
  writes anything, and refuses the archive for one that is absolute, leads out of the folder,
  this system doesn't take as it is, or is there twice, and for links and devices. It limits the
  number of files, the depth of folders, the memory, and how much larger the files are than the
  archive. What comes out can't be more than the archive said, and checksums are checked. Nothing
  becomes executable, and nothing in an archive is run or unpacked in turn.
- **Free space.** It stops before a disk would have less free than the floor.
- **Passwords.** The ones in the settings (write-only, as the proxy's is), and one that is given
  for a torrent, which is only held in memory. No others are tried.
- **Libraries.** `rars` for RAR 4 and 5, `sevenz-rust2`, and `zip`: all in Rust and open source, so
  no other program is needed. ZIP archives in the old split form (`.z01`) aren't supported.
- **Removing.** What was unpacked is written down (`unpacks` in the database). Removing the torrent
  with its files takes those files along, to the trash or for good, if they still have the size
  they came with and no other torrent has them. Files that were there before stay, and so does all
  of it when the torrent's files are kept. While the torrent is here, none of it counts as files
  without a torrent. Moving the torrent leaves the unpacked files where they are.

### Backups

`core::backup`, `/api/v1/backups`, server admins only. A backup is a zip with a `manifest.json`
and a copy of the database, made while the server runs.

- The copy is one consistent snapshot (`VACUUM INTO`, after saving resume state). It keeps the
  tables named in `db::backup::TABLES` and the settings, and every other table is emptied: a new
  table stays out until someone adds it there.
- In it: torrents with their `.torrent` data, resume state, labels, tags, limits, and trackers;
  spaces; settings. Tracker passkeys, SSL torrents' private keys, and the proxy's password are part
  of those, so its file is by the server's user only, and a read-only token can't download it.
- Not in it: users, sign-ins, API tokens, the server's TLS keys, automation rules, and plugins. Those are in
  other files, and restoring must not bring back an account or a token that was taken away.
- `Settings::backup` makes automatic ones every so many days. Those over the number to keep are
  deleted, oldest first; ones a person made never are. Only files with a name apitorrent gives
  backups are listed, sent, or deleted.

Restoring has two steps. Reading a backup, from the server's folder or uploaded, unpacks it into
a folder of its own and answers with what restoring would do (`RestorePreview`). Only
`POST /backups/restore` changes anything, in the background.

- It adds the torrents and spaces that aren't here. What is here stays as it is, and nothing is
  removed. Settings are replaced only if asked. The network interfaces torrents use stay this
  server's, as do ways to the proxy and the I2P router over an interface, and those of a space that
  is here stay its own. A space that is created brings its
  own: while they aren't there, it sends nothing. If the backup keeps torrents to some
  interfaces and here they could use any, `RestorePreview::networks` has them, and the page
  adds the torrents paused unless told otherwise.
- No file is written, moved, or deleted. Each torrent's files are looked at first. If files it
  had are missing, or have changed since, it is added paused, so that it doesn't download over
  them. Files that finished or were partly downloaded since are found and checked. A file with
  more than one hard link counts as shared, and is copied before it is written to.
- Folders can be given another place. A path has to be a full one inside the space's storage
  roots, as for any torrent.
- A backup may come from anywhere. Its ids are checked against its `.torrent` data, file names
  that lead out of the torrent's folder are refused, and triggers and views aren't accepted. A
  backup from a newer version is refused.
- A torrent that was imported and may still run in the other client is only started once that
  client was asked, as after a restart.

## Remote file access (thin client)

- Each storage root on the daemon has an optional set of **share locators**: a UNC path
  (`\\nas\torrents`), `smb://` or `nfs://` URLs, or `https://` URLs of a web server listing
  its files (links in the web UI; see below).
- Each client profile holds **path mappings**: remote prefix → local path, with
  suggestions from the share locators.
- **Verification**: the daemon writes a marker file (`.apitorrent-root`) containing the
  root's id. A client marks a mapping verified only once it can read that marker through the
  local path, so "open folder" never lands in the wrong place.
- The desktop actions are open folder, reveal file and open file, using the mapped path and
  the OS shell (`explorer /select,`, `open -R`, `xdg-open`, or DBus FileManager1).

Built in M7. The daemon's download directory is its storage root for now: it gets a random
id per path (a moved root is a new root) and a marker `{"kind": "apitorrent-storage-root",
"id": …}`, and `GET /api/v1/roots` lists the roots. A mapping may name a root, a directory
above it, or one inside it; every root it relates to must have its marker at the matching
local place. The app re-checks the mapping on every action, not just when it was saved,
since shares get unmounted and remounted. Server-supplied paths with `.` or `..` parts, or
with names that mean something else locally (`a:b` on Windows), are refused, and "open
file" refuses programs and scripts (use "show in folder").

Share locators (`apitorrent_types::share`) are set by a server admin in Settings → Files →
Storage roots (`PUT /api/v1/roots/{id}/locators`), checked and normalised (credentials, queries,
`.`/`..` and unknown schemes refused; at most 8 per root), kept in the instance database
by root id, and listed by `GET /roots`. The desktop app (`shares.rs`) turns each into
local candidates: on Windows the UNC path (an `smb://` URL rewritten as one; NFS exports
through the Client for NFS's UNC form); on macOS and Linux the mount of that share found
in the mount table (`/proc/self/mounts`, or `mount`), plus GNOME's GVFS folder. The root's
own path comes first when it is a path on this kind of OS. The first candidate whose marker
verifies is suggested; otherwise the first one is, unverified, with a note to mount it.
Only the instance's download directory is a storage root so far (see `ISSUES.md`).

**Web locators** (`http://`, `https://`) name a web server listing the root's files (an
nginx `autoindex`, say), which then sends finished files in place of apitorrent (see "Files over
HTTP"). They are normalised with a
trailing `/`, may name the top of a host, and give the desktop app no local candidates. The
web UI (`web/src/components/webLinks.ts`) links a finished file, and the save folder, through
the first web locator of the innermost root holding the save path: the path below the root
plus the file's path, each part percent-encoded, with the same refusals as the desktop's
mappings (`.`, `..`, empty parts; Windows paths compared case-insensitively). Links aren't
verified in the browser, which couldn't read another origin without CORS headers. Instead
`POST /roots/{id}/locators/check` (server admins) has the daemon fetch
`<locator>.apitorrent-root` with the strict HTTP client and compare the id; Settings runs it
on save and on request. It is advice only, so a failure never hides the links: the daemon may
not reach its own public address, or get past the web server's sign-in.

## Files over HTTP

A torrent's files, to whoever may see the torrent in its space: viewers and read-only tokens too,
since it is a read. A file is named by its torrent and its number in it, never by a path.

- **Reading** (`apitorrent-engine/src/torrent/readers.rs`). A `FileReader` asks the torrent's
  actor for a range, and gets the bytes once every piece of it has been checked and written, or a
  reason why they can't come: checking, paused, no free space, skipped, no peers, or nothing new
  for 30 seconds. Meanwhile the pieces from its place on (32 MiB, at least 4) come before all
  others, in turn for several readers, and a piece that is waited for longer than 3 seconds is
  asked of a second peer. Peers are then asked for one second of data ahead rather than three, so
  that a jump isn't stuck behind what was asked for before it. Dropping the reader ends all that.
- **Finding the file** (`apitorrent-core/src/content.rs`). The engine's storage knows where a file
  is, so renames, moves, and the unfinished folder need nothing here. A symbolic link is followed
  only to the torrent's own save folder or a storage folder. When several spaces share a torrent,
  each has only the files that it wants.
- **One file** (`GET /torrents/{id}/files/{n}/content`) has ranges, an `ETag`, and `HEAD`. The
  first answer waits up to 45 seconds for a part that isn't here, and is an error with a code
  after that, not a file that never comes.
- **Several** (`GET /torrents/{id}/archive`, `zip_stream.rs`) are a zip made as it is sent. Its
  length is known before, so a browser can tell one that was cut short. The files in it are in
  Deflate's "stored" blocks rather than the zip's own "stored" method: their sizes and checksums
  then follow the data, which readers accept only for compressed entries. ZIP64 when needed.
  One that broke off goes on with `Range` and `If-Range`: the `ETag` has the time its files are
  dated with and a hash of what is in it, so the same zip can be made again, and only the
  checksums of what was read are remembered.
- **Links** (`/links`, `apitorrent-auth/src/links.rs`) are for programs that can't sign in. The
  database has the SHA-256 of a 256-bit secret, with its maker, space, torrent, and file. A link
  opens that file and nothing else, until it expires (a day, or up to 30), is revoked, or its
  maker is disabled or leaves the space; an open download ends then too. It can also be to a file
  in an archive, by its path there, or to a folder. A folder's page is plain HTML without scripts,
  sandboxed, with relative links, and lists only what is finished; a path that isn't listed is
  `404`, whatever the torrent has. The secret is in the
  path, as a player can send nothing else, and is taken out of the server's own log. The
  playlist for a link is made in the page.
- **Strangers wrote these files.** Every answer is an attachment, with `nosniff`, a
  `Content-Security-Policy` of `sandbox; default-src 'none'`, and a type from a fixed list of
  audio and video, by the file's ending; anything else is `application/octet-stream`. So a page
  or an SVG in a torrent never runs beside the web UI, while `<video>` still plays.
- **Limits.** 64 answers at once, and 16 for one user or link. Each holds 256 KiB at a time and
  reads outside the threads that serve peers. It isn't torrent traffic: totals, ratios, and speed
  limits leave it out.
- **The desktop app** can't let the page reach the server. It saves files itself, under the chosen
  name from the start, so that they can be watched while they come. A temporary name is a setting, and
  is always used when the file would replace another: that one stays until the new one is whole. The
  start and the end of a file come first, as players need both to open it. The queue of
  them (`save_queue.rs`) is the app's, not a
  page's, since every space is another page: they go on across spaces, servers, lost connections,
  and restarts of the app (`saves.json`, with the ranges that are safely on the disk). Files come over
  several connections (below), ZIPs over one. It also answers the page's player
  on a protocol of its own (`media.rs`) in parts of at most 1 MiB. Between the parts it keeps the
  server's answer open, so what comes next stays ahead of the rest.

### Several connections for one file

One connection over a long line that loses packets is slow, however fast the line is: TCP takes each
loss for congestion. `apitorrent-transfer` gets one file over several, for the desktop app's queue and
for the copies of what plays on TVs. It knows neither HTTP nor files: a `Source` opens a part, and a
`Target` takes the bytes and says what it wants next.

- **How many** (`Lanes`). It starts with four, and measures. Now and then it tries half as many more,
  and keeps them only if each of them brings at least a quarter of what the others do. It also tries a
  quarter fewer, and keeps that if it is as fast. The longer nothing changes, the rarer it tries: from
  20 seconds up to five minutes. There are never more than 12, as a server gives one user 16
  answers. A server that says it is busy (429 or 503) lowers the number at once. Lost
  connections don't: they say nothing about how many the line can carry.
- **Which part** (`Board`). A part is about four seconds' worth for its connection, from 1 to 64 MiB,
  so a slow one holds little. When nothing is left to give out, the part that would take longest is
  split. One that gets nothing for five seconds is given up, and its rest goes to another.
- **What comes first** is up to the target. When someone waits for bytes that nobody is about to get, a
  connection drops what it does and gets those.

### Archives, read in place

The files in a torrent's archives are used like files of the torrent, and never written to disk.

- **Parts.** `apitorrent-unpack` reads an archive from `Part`s (`Read + Seek`), not from paths. The
  core's parts read through `Core::open_file`, so all of the above holds: only checked pieces,
  fetched first, and the space's rights on every read.
- **The catalog** (`core::inside`) is what is known of one archive: its files, and which ranges of
  the parts each one needs. It is read in the background when someone looks, volume by volume for
  RAR and header by header for tar, so a list grows while the archive downloads. For that, only
  the headers are fetched, with nothing read ahead.
- **Direct or decoded.** A stored file is ranges of the parts, and any range of it can be read. A
  compressed one is unpacked by a thread from its start, or from the start of its solid block, into
  a small buffer: a jump forward unpacks what is between, and a jump back starts over. A decoder
  that is let go of waits half a minute for whoever goes on where it was. All decoders together
  have a limit on their memory; one too many waits, and then gets `archive_busy`.
- **Names.** In the API, a file is the number of the archive's first part and its number in the
  catalog, which only grows. In a stored link, it is the path in the archive. An entry that isn't a
  plain file, or whose path is absolute, leads out, or is there twice, is left out and counted.
- **Passwords.** Those in the settings are tried, and the one entered for the torrent, which is
  stored with it: a link has to work after a restart. It is never sent to a client.
- **Only some of the files** (`PUT …/archive/wanted`). The archive stays a wanted file. The engine
  gets the pieces that are wanted of it (`FilePieces`): those with the chosen files, and
  those with anything that belongs to no file, such as headers. The torrent is complete when these
  are here. The archive itself then never counts as finished: it isn't moved, unpacked, or served
  whole. Only for files that are stored.
- **As others see it** (`core::tree`). Folder pages and the read-only folder show an archive that is
  complete and can be read as a folder in place of its parts.

### Media for TVs, and between servers

Off until a server admin turns it on (`Settings.media`). Three parts:

- **What is shared** (`core::media`). `Settings.media.shared` names spaces, whole or by label. From
  it, `media::index` makes a tree of the torrents' films, music, pictures, and subtitles, by the
  files' endings. It is made when someone asks, kept while nothing changes, and forgotten after ten
  minutes without a question. Ids are an HMAC of the space and torrent under a key of this server
  (`meta.media_identity`), so they say nothing about the torrent. An unfinished file is listed while
  its torrent runs, and reading it goes through the same `content` code as playing in the browser.
  - *The library.* `Movies` and `Shows` are made per space from the names (`index::names` takes them
    apart, `index::library` sorts). Each film in them is a second entry for the same file, with an id
    of its own. Names are guessed at, so whatever is no episode counts as a film, and the shares' own
    folders still have everything. A search from the top finds such a film once, under a title that
    names its show. A file of the same title, version, size, and ending is listed once. Several
    copies of a film or an episode are a folder (`index::copies`): films with the same title and
    year, or that TMDB has under one number, and episodes with the same number and similar titles,
    as releases number some shows differently. Where two count one apart, the titles decide. A show's
    only season has no folder of its own: its episodes are in the show's. `Movies by Year` and `Recently Added` are views: folders that
    point at entries of `Movies` and `Shows`, so these keep their id, their cover, and their copy at
    home.
  - *Folders* (`media::folders`, `Settings.media.folders`) add what is on the disk and in no torrent.
    A folder is looked through in the background, at most once a minute, and only while someone asks;
    the first question waits four seconds for it. Files at the path of any torrent's file, in any
    space, are left out: only the torrent knows whether it is finished and shared. `releases` groups
    the rest as torrents would have them, by the folders' names, so the library sorts them the same
    way. Links aren't followed, and a file is opened only if its path still has none in it. The id of
    such a file is made from its path, size, and time, so changed content has another id.
  - *Search* compares titles as `criteria::plain` has them: without case, accents, and punctuation.
  - *Covers* (`media::covers`, `Settings.media.covers`, off by default). The index says which film,
    show, season, and episode each entry is of. A loop asks TMDB for the titles among them, with a
    token of the owner's, and keeps the answers in `covers/titles.json` in the data folder. A name
    with neither a year nor the words of a release in it isn't sent. Answers are good for 90 days,
    titles that weren't found are asked for again after three, and nothing is kept for more than 150:
    TMDB allows six months.
    `tmdb::best` decides which answer is meant. The name and the year have to match, with some room
    for titles that many people rated: a longer name, a year apart, or a title in another language.
    An entry has the picture of its episode, then one next to the file, then the season's, then the
    show's. A picture next to a file needs no setting, except that one directly in a shared folder
    is nobody's cover. Pictures are fetched when they are first asked for, in two sizes, and kept in
    `covers/pictures` (512 MiB at most, the ones used longest ago go first). The server at home gets
    them from the server that has the files, never from TMDB, and keeps them the same way.
- **The TVs' listener** (`apitorrent-tv`). `apitorrent-dlna` holds the protocol without I/O: SSDP,
  the descriptions, SOAP, DIDL-Lite, and the search criteria. The listener is its own, on the IPv4
  address of each interface that was chosen (`interface`, then `moreInterfaces`; there is no "any"),
  and has no route of the API or web UI. Each network has its own sockets, SSDP, and event
  subscribers, so a problem on one leaves the others alone.
  - A request must come from the interface's own network and name the listener's address in `Host`,
    which stops DNS rebinding.
  - SSDP answers only searches from that network, leaves through that interface, and has a TTL of 1.
  - Event callbacks go only to the address that subscribed, so nobody can aim them at others
    (CVE-2020-12695).
  - A file is at `/media/<id>/<name>`. The id alone picks the file, and the name is the file's own
    (`MediaEntry.name`, or the title from a server too old to say it). Any name with the file's ending is
    that file, so an address outlives a rename. A film's subtitles are there too, under their own names and
    under the film's (`Film.srt`), for players that guess; every other name is a 404. `TvSettings.subtitles`
    turns subtitles off, on the list and by address.
  - At most 16 files go out at once over all networks, 8 of them to one device.
  - It follows the settings and the interfaces: when an address goes away, it stops, and it starts
    again on a new one. `GET /media/status` says how it is doing.
- **Other servers** (`apitorrent_media::servers`). A token with the purpose `media` can read
  `/media/shared…` of the space it was made in, and nothing else, and nothing else can read those
  routes. The server at home keeps such tokens (`meta.media_servers`; never shown, logged, or in a
  backup), asks through `apitorrent-client`, and passes files through with their ranges.
  `/media/shared` has only the server's own media in it, never that of a third one. So there is one
  hop, and two servers that show each other don't loop. The top folder is drawn without asking
  anyone, except when there is one other server and nothing of its own to show: then that server's
  folders take its place, or a folder with its name while it can't be reached. A listing waits six seconds at most, and a server that didn't answer is left alone for 30.
  A search from the top asks all of them at once, and leaves out those that don't answer.
  *Several addresses.* A server has a flat list of them (`MediaAddress`), such as its own and a relay near
  home, and none is special. Each may have a priority: one with a lower number is used while it works,
  and those without one come last. Everything goes the usual way first, and another when that fails or
  says nothing for three seconds. For films, `apitorrent_transfer::Ways` knows two ways for each address,
  over HTTPS and over UDP, unless its `transport` names one. Among ways of the same priority, now and
  then all connections go another way for a few seconds, as many of them as that way did best with,
  and what they bring together is compared. Another way has to be a quarter faster to be used; the first
  is used again once it is about as fast. A "no" (404, 401) is believed from a way that worked before,
  or when all ways say it. Otherwise the others are asked, and if one has the file, the way that said
  "no" is left alone for a while.
  *Through a proxy* (`MediaAddress.proxy`, `apitorrent_client::Via`). An address may be reached through
  SOCKS5 or HTTP `CONNECT`, or through what the system is set to use (`system`), and never without being
  told to. The same address with and without one counts as two. TLS runs inside, with the same checks.
  Requests go through reqwest's proxies, and the connection that asks for a pairing code's key through
  the same connectors of hyper-util. There is no UDP: few proxies carry it, and `ssh -D` doesn't. Plain
  `http://` to `localhost` is the proxy's `localhost`, so it is allowed only through a proxy on this
  machine. `system` is looked up when the addresses are read, not for each connection, and what is on
  this machine never goes through it. The API shows `*****` for a proxy's password, and takes that back
  only for the same proxy, so that nobody can have it sent to another one.
  *Over UDP* (`Settings.media.udp`, off by default, `apitorrent-quic`). `GET /media/shared/udp` gives
  the port and the hash of the key, over HTTPS, so its certificate vouches for the key, which is new
  at each start and is the only one accepted. A request names a file, a range, and the token. The
  server puts it through its own HTTP router (`server::udp`), so the token, the limits, and what is
  shared are checked in one place, and nothing but the content of shared files can be asked for. The
  content comes in pieces of 256 KiB, each on a stream of its own, so a lost packet holds up only its
  piece. The congestion control (`Pace`) goes by what arrives and by the wait it causes, and makes up
  for steady loss up to a quarter. A client's address is checked before the server does any work for
  it. Since packets are encrypted end to end, a relay only has to forward one UDP port.
- **Copies of what plays** (`apitorrent_media::cache`, `Settings.media.cache`, off by default). Films and music
  from other servers are played from a file here while it is downloaded.
  - *What is fetched next.* Each film has one task with several connections (see "Several connections
    for one file"). One that fails says nothing about the server; only when none works is it left
    alone for a while. The task gets what a player
    waits for, then what the player with the least ahead comes to, then the gaps. Films nobody plays
    come one at a time, and stop while someone waits for another.
  - *Looking isn't playing.* Players read the start and the end of each film in a folder. Only when
    16 MiB (or a quarter of a small file) went out over five seconds is all of it wanted. Until
    then a few MiB ahead are fetched, and thrown away after ten minutes.
  - *Room.* A film counts as its whole size from when it is wanted. What was played longest ago goes,
    unless a player has it open, until everything fits under the limit and the disk keeps
    `minFreeSpace`. If that can't be, nothing goes, and the film is passed on as without copies. A
    player that already reads a copy which is given up gets the rest from the other server, on the
    same connection.
  - *Files.* In `media-cache-<this server's id>`, in the data folder or one that is chosen: a sparse
    `.part` per film, and a `.json` with its entry, its folders, and the ranges that are here. That
    is written after the data was flushed, so it never claims what isn't on the disk. Nothing but
    files with these names is ever deleted.
  - *Offline.* While its server can't be reached, a folder lists what is here whole. A server that
    refuses the token is another matter: its copies aren't played either.
  - *Still shared?* Each film is asked about every six hours. One its server hasn't had for ten
    minutes is deleted. The id of a file is made from its torrent and its place in it, so other
    content has another id, and nothing has to be compared.
- **Without the rest** (`apitorrent-dlnad`). The same listener, other servers, and copies, for one
  server from a config file. Its own media is `Nothing`, so that server's folders are at the top.
  The id of that server comes from its first address, so ids and copies stay valid when the program is set
  up again. It keeps the UUID that TVs know it by, and the key that the pairing code named, in `state.json`
  in its data folder. It starts while the server can't be reached, and ends with an error when that
  refuses the token. `interfaces: [auto]` is the interface with a router and a private address, so
  that one file works on any machine. The web UI writes that file (`web/src/settings/tvBox.ts`), and
  `packaging/linux/install-dlnad.sh` installs both; `tests/from-the-web-ui.yml` keeps the two sides
  the same. Until 0.6.7 the file was TOML, and one that ends in `.toml` is still read as that.
  At the start each address is asked once, and the log says which ones work. The server's id is kept in
  `state.json` too, and stays as long as one address does.

- **MKV as MP4** (`apitorrent-remux`, `apitorrent_tv::Mp4`, only in `apitorrent-dlnad` so far). A film from
  another server gets a second `<res>`, `/mp4/<id>/<name>.mp4`, with the same video and sound in another
  container.
  - *Laid out first, made later.* A `Plan` takes the start of the MKV and its index (`Cues`), and says where
    everything is in the MP4. So its length is known, any range can be asked for, and nothing is written to the
    disk. The plans of the last 32 films are kept.
  - *It is fragmented.* An ordinary MP4 starts with the size of every frame, and in an MKV those are spread
    over the whole film. Here each entry of the index becomes one fragment (`moof`, `mdat`) in a slot that is
    as large as its part of the MKV and the most its tables can take; `free` fills the rest. Each starts
    with a key frame, since ffmpeg starts at any fragment. In it, sound and video alternate every half second.
    One with more than 48 MiB is split, to save memory.
  - *Times.* MKV says only when a frame is shown. It is decoded at the same times, in order, and all of the film
    is four frames later, so no frame is shown before it is decoded.
  - *Who is offered it.* `Offers` has what most players get, and what some get instead, told apart by address
    or `User-Agent`. Whoever browses decides that. The MP4 itself is there for all as soon as one is offered
    it, since a phone app can browse for a TV.
  - *Players.* ffmpeg, mpv, VLC, and GStreamer play it. GStreamer can't skip in a fragmented MP4 over HTTP,
    whoever made it.
  - *What can't be one* (no index, other video, only sound that MP4 players don't know) is found out when
    somebody asks for it, since listing a folder reads no film. From then on it isn't offered.

### The read-only folder

`apitorrent-mount` shows `core::tree` of every torrent as a file system, with
`<space>/<torrent>/…` in it. `Settings::read_only_folder` turns it on, off by default, and server
admins change it while the server runs.

- **`Keeper`** follows the setting: it mounts, unmounts, and moves the folder, tries again every half
  minute after a failure, and mounts it again when someone else unmounted it. It tells the core how it
  goes, for `GET /read-only-folder`. A folder that can't be shown never keeps the server from
  starting. The crate reads through the core, so the daemon and the desktop app start the keeper.
- **Where.** An empty folder that isn't in, or around, a download folder, a storage root, or the data
  directory: whatever looks through those would find every file twice.
- **Turning it off** detaches it at once, also while a program has a file open in it.

- **Linux**, with `fuser`, which speaks to the kernel itself. Without root, `fusermount3` mounts.
- **Read-only**, `nosuid`, `nodev`, and `noexec`, and only for the daemon's user unless
  `everyone` is set. It has the files of every space.
- **Finished files only**, as with folder pages. A torrent that is being checked answers `EBUSY`
  rather than looking empty: a media server would drop its files from the library.
- **In order.** The kernel is told not to send several reads of a file at once, and each open file
  has a task that answers one after the other. Out of order, a compressed file would be unpacked
  from its start again and again.
- **Names.** Of several torrents with the same name in a space, the first added has it, and the
  others get the start of their id behind it.
- What a killed daemon left mounted is unmounted when the folder is shown again.

## Automation

Built in M9, in `apitorrent-core/src/automation/`, with its own
database, `automation.db`. `Core::start` starts it; the server reaches it through `Core`.

### Sources and release candidates

A **source** turns some upstream into **release candidates**: `{ id, title, version,
published, links (torrent / magnet / webseed), metadata }`. Two kinds of source exist:

- **Plugins with the `source` role** call `api.candidates.submit([...])` (at most 1000 at a
  time). No API scope is needed: a candidate becomes a torrent only through a rule an admin
  or user wrote. The core checks each candidate (lengths, a parsable magnet, `http(s)`
  links, metadata up to 16 KiB) and lists the refused ones with reasons. The older pull
  method, `roles.provide("source", { candidates })`, still works.
- **Subscribed channels** (below): each entry is a candidate from `channel:<subscription
  id>`, with its `.torrent` file.

Candidates are stored per source (`plugin:<id>` or `channel:<id>`), so a rule created later
still sees releases offered earlier. Submitting one again updates it. A source keeps at most
5000; one unseen for 180 days is forgotten unless a rule still keeps it.

**`.torrent` links are fetched as the source plugin.** When a rule takes a candidate that
has only a `.torrent` URL, the core asks the plugin host (the `SourceFetcher` trait in the
plugin contract, wired by the daemon) to `GET` it with that plugin's own grants, DNS
rebinding checks and strict TLS, as the plugin's own `fetch` would; the plugin's log notes
it. The core never fetches a plugin-supplied URL with its own network access, which would
let a plugin reach hosts it was never granted. Nothing is fetched until a rule wants it. A
web seed link is added to a magnet link as `ws=`; a `.torrent` file carries its own.

`rss` offers every item that passes a feed's filters, and still adds directly per feed
(`addDirectly`, on by default). `ubuntu-releases` offers each release (point version from
the file name, release date, flavour, architecture, codename, LTS) and adds directly only
with `addDirectly` on.

### Clean-up rules (core)

A rule with a `cleanup` looks at the space's torrents instead of candidates
(`automation/cleanup.rs`, types in `apitorrent-types/src/cleanup.rs`). It shares the routes, the
page, the pass and the dry run with the others.

- All conditions must hold. What can't be told holds a torrent back, with a reason the dry run
  shows (`CleanupHold`): files being checked or moved, an error, another client that still has
  it, an unknown age, a tracker that hasn't answered, or free space that can't be read.
- A rule needs a condition that picks torrents; "without these tags" alone is refused.
- New and changed rules are stored switched off, whatever the request says.
- *Unregistered* means every tracker of a running torrent says so (tracker adapters decide for
  the trackers they cover), without a pause, for as long as the rule asks. That time is kept in
  memory, so a restart starts it again.
- *Free space* counts the trash on that drive as free, since removing more doesn't empty it. It
  goes in the rule's order, stops once there is enough, and leaves torrents whose files are hard
  linked elsewhere. With the system's own trash, whose size isn't known, it does nothing.
- Each torrent, and the rule itself, is looked at again right before the rule acts. Files only
  ever go to the trash (`RemovedFiles::Trash`); if they can't, the torrent stays and the rule
  tries again after ten minutes.
- It acts once per torrent, until the torrent stops matching or the rule changes. `automation.db`
  keeps the last 500 actions of each rule, with the reasons.

### Rules (core)

A rule (`/api/v1/rules`, the Rules page at `/rules`) holds:

- **Match criteria**: sources (empty means any), a title condition and a title to
  exclude, and metadata conditions (all must hold; numbers and booleans compare as their
  JSON text, and a list matches if any element does). Each condition is *contains*, *is*,
  a *glob* or a *regular expression* (Rust `regex`, with a compiled-size cap), ignoring
  case.
- **Version ordering** over the version, the title or the publication date: **SemVer**,
  leniently (any number of dotted parts, leading zeros allowed, so Ubuntu's `24.04.1` works,
  which the `semver` crate refuses; `24.04` equals `24.4.0`; pre-releases sort before their
  release), **dates** (RFC 3339, `YYYY-MM-DD`, `YYYY.MM.DD`, `YYYYMMDD`, with time zones), or a
  **natural sort** (digit runs compared as numbers). Candidates whose version doesn't parse
  under the scheme are left out rather than guessed at; ties go to the newer publication
  date.
- **Keep the latest N** (0 keeps every match).
- **Target**: a label, tags, a save path (absolute, or relative to the download
  directory), and whether to add paused.
- **File selection by glob**: include and exclude lists. As in `.gitignore`, a glob
  without a `/` matches the file name in any folder (`*.iso`); one with a `/` matches the
  whole path inside the torrent (`**` crosses folders, `*` doesn't). A `.torrent` gets its
  priorities when added; a magnet link gets them once its metadata arrives.
- **Superseded items**, those a newer release pushes out of the latest N: keep seeding,
  stop (pause now), or **seed limits** (a ratio and/or a time, then pause, remove, or remove
  with the data), which become the torrent's own limits through the existing seed-limit
  machinery (`seeding.rs`); nothing is duplicated. An item whose torrent has one of the
  rule's `keepTagged` tags is left alone and stays active; each pass looks again, so it is
  superseded once the tag comes off (`plan::keep_tagged`; the dry run gives the reason).
- **An alias** (below).

**Passes.** The rules run every minute, and at once when a source submits, a rule changes
or a subscription brings a new revision; between passes a 10-second tick applies pending
file selections and updates aliases. A pass plans each enabled rule (`plan.rs`, pure) and
carries the plan out:

- *take*: add the torrent. If it's already there (added by hand or by another rule), the
  rule adopts it. A failed take is retried after 10 minutes.
- *supersede*: apply the superseded action once.
- A taken torrent that disappears (removed by someone, or by its seed limits) is marked
  *gone* and never taken again.
- Editing a rule doesn't touch what it already took; items that stop matching keep their
  state, unranked.

**Dry run** (`POST /rules/dry-run`, and in the editor): the same plan for a rule, saved or
not, against the current candidates: each match with its rank and verdict (*take*, *keep*,
*supersede*, *older*, *gone*, or *unusable* with the reason). Nothing changes.

**Seed limits** (built, in core): a ratio, a total seeding time, and/or a time seeding without
uploading anything (whichever is reached first), then pause, remove, or remove with the files.
The torrent's own limits win over its group's, which win over the
instance's. Seeding time counts only while actually seeding, and survives restarts. Limits
act once: a torrent the user resumes afterwards seeds on until its own limits change.
Imported from Deluge's "stop seed at ratio" settings and libtorrent's `seeding_time`.

### Stable aliases

A rule can keep a "latest" path, such as `library/ubuntu/latest-desktop-amd64.iso`, that
always names its newest completed release: the largest wanted, complete file matching the
alias's glob, in the best-ranked kept torrent that has finished. It only moves forward: a
newer release replaces it once that release completes.

- **A hard link** when the alias is on the same volume: no extra space, and it keeps
  working after the torrent it came from is removed, data and all. On another volume, or a
  filesystem without hard links, a **copy** (a copy-on-write clone where the filesystem can,
  through `reflink-copy`).
- **Not a symlink.** Windows needs a privilege (or developer mode) to make symlinks, and a
  symlink dangles once its target torrent is removed, which is exactly what superseded
  releases do. The content library avoids symlinks for the same reasons.
- **Atomic replacement.** The new link is made under a temporary name in the alias's
  folder and renamed over the alias, so a reader sees the old file or the new one, never
  a missing or partial one (Rust's `rename` replaces atomically on every platform; on
  Windows it uses POSIX rename semantics where the filesystem supports them).
- **Safe on Windows.** No symlink privilege is needed. A program that has the old alias
  open without delete sharing blocks the rename (`ERROR_ACCESS_DENIED` or
  `ERROR_SHARING_VIOLATION`); the old alias then stays intact, the rule shows "in use",
  and the next tick tries again. On Unix an open reader keeps reading the old file.
- **It only replaces its own file.** Alias paths are relative to the download directory
  (no `..`, no drive), two rules can't share one, and an existing file the alias didn't
  make is never overwritten. Deleting a rule leaves its alias file in place.

### Distribution ("make it available to my servers")

An instance can **publish a channel** (`/api/v1/channels`, admin-only): a signed,
revisioned list of torrents chosen by a rule (what it keeps, with the candidates'
versions and metadata), by a label, or by a tag, with each torrent's `.torrent` file (or magnet links
only). Other instances **subscribe** over the authenticated API and run their own rules
over it, so a server farm follows one curator instance and the swarm does the data
transfer.

**The feed** (`GET /api/v1/channels/{id}/feed`, any credential, so a read-only token is
enough) is `{ format, payload, signature, publicKey }`: `payload` is the base64 of the
document's exact JSON (`{ format, channel, name, description, revision, issuedAt, entries
}`), and `signature` an Ed25519 signature over `"apitorrent-channel-v1\0"` followed by
those bytes. Signing exact bytes needs no canonical JSON; the domain tag keeps the key
from signing anything usable elsewhere. The revision moves only when the entries change
(a hash of them is stored), and never goes backwards.

**The key** is the instance's Ed25519 key, a PKCS#8 file at
`<data dir>/automation/channel-key.p8` (owner-only on Unix), made on first start. It comes
from `aws-lc-rs`, which the TLS stack already uses as its provider: no second implementation of
Ed25519 to build or audit, constant-time, maintained. (`ed25519-dalek` was the
alternative; its stricter verification rules matter for multi-party protocols, not for a
key pinned by the subscriber.)

**Subscribing** (`/api/v1/subscriptions`, admin-only, since a subscription stores another
server's token and makes this daemon connect out) uses `apitorrent-client`, so the trust
rules are the thin client's: the OS verifier, a private CA, or a key pinned from the
publisher's pairing code (the subscriber probes the server, checks the code names the key
it presents, and pins the full SHA-256). There is no way to skip certificate checks. Each
poll (every 5 minutes to 7 days, or "Check now"):

1. fetches the feed with the subscription's API token (stored in `automation.db`, never
   returned by the API);
2. verifies the signature against the **publisher key pinned at subscription** (given
   by the admin, or else the key of the first feed, which arrived over the verified TLS
   link and then stays pinned); another key is refused even with a valid signature;
3. requires the document to name the subscribed channel (no replaying another channel's
   feed) and refuses a **revision lower than the last accepted one**; the same revision
   is a no-op;
4. stores each entry as a candidate, checking that an included `.torrent` is the torrent
   the entry names, and wakes the rules.

The publisher learns nothing about subscribers beyond their token's use. Deleting a
subscription forgets its candidates; torrents rules took stay.

## Importing from other clients

One reader per client turns its files into the same neutral `ClientState` (torrents,
progress, options, settings, and notes on what has no equivalent), and everything after
that is shared: the planner, the report, the wizard, and the take-over. Imported torrents get
a fast validation (sizes and mtimes) instead of a full recheck.

| Client | Where | What it reads | How it is asked to stop a torrent |
| --- | --- | --- | --- |
| Deluge 1.3, 2 | `apitorrent-deluge` | `torrents.state` (a Python pickle, read with `serde-pickle`; no Python needed), fastresume, labels, `core.conf` | its daemon's RPC |
| qBittorrent | `apitorrent-import/src/qbittorrent` | `BT_backup`, or `torrents.db` (SQLite), `categories.json`, `qBittorrent.conf` | its Web API |
| Transmission | `…/transmission` | `torrents`, `resume`, `settings.json` | its RPC, the older dialect or JSON-RPC 2.0 |
| rTorrent | `…/rtorrent` | the session folder, `rtorrent.rc` (as much of its language as plain values need) | XML-RPC over SCGI or HTTP |
| BiglyBT, Vuze | `…/biglybt` | `downloads.config`, `active/*.dat`, `tag.config`, `biglybt.config` (`azureus.config`), all bencoded | the Web Remote plugin, which speaks Transmission's older RPC; without it, it has to be closed |
| µTorrent, BitTorrent | `…/utorrent` | `resume.dat`, `settings.dat` | it isn't: it has to be closed |

`apitorrent_core::clients` dispatches on `ClientKind`. A client that can be asked
implements two traits in `apitorrent_import::remote`: `Installation` (find it, is it
running, what do its files say) and `Remote` (list, stop, who is still announcing), and
`clients/remote.rs` has the one take-over for all of them. `clients/closed.rs` is the one
for clients that have to be closed. `apitorrent_import::system` finds installations and
running processes (`/proc`, or the operating system's process list on Windows and macOS).
Adding a client means a reader, those two traits, a `ClientKind`, and its entry in
`web/src/components/clients.ts`. `plans/client-imports.md` has the file formats.

- **Into a space.** An import goes into one space: the request's for the web UI's
  import wizard (`POST /s/<slug>/api/v1/import/{client}`, that space's admins; the
  wizard creates a new space first through `POST /api/v1/spaces` when asked), or
  `--space <slug>` for `apitorrentd import <client> --config <dir>`, which creates the
  space if it's missing (with the client's download folder as its default). Two
  installations become two spaces. Save paths outside the space's storage roots are skipped
  and listed.
- **Filters.** `ImportFilter` (labels to take or leave out, tracker hosts with
  their subdomains, save-path prefixes, complete or not, paused there or not, name
  words, info-hashes) chooses the torrents before planning; `client_import::select` is
  the one implementation, used by the CLI flags, the API and the wizard (which sends the
  ticked info-hashes). `POST …/import/{client}/preview` lists the installation's torrents
  as the target space would see them (already there, outside its storage roots,
  unreadable), with the labels and tracker hosts to filter by and a slug suggested from
  the config directory's name.
- **In one click** (`web/src/components/FoundClients.tsx`, with what it decides in
  `oneClick.ts`). A card per installation from `GET …/import/found`, in the empty torrent
  list, the new-space form, and Settings → Import. Each asks for the preview its space would
  give, and says from it what a click does. The click creates the space if it needs one and
  starts one import job with `takeOver: true` and the default options: the server adds
  everything paused, then takes over just those torrents as `take-over` does, so it goes on
  without the page. The report's `takeOver` has what moved and what didn't; the rest
  wait like any other import, and "Take over all" tries them again. The space is the one that
  already has some of the installation's torrents, else the page's if it is empty and no other
  client has torrents, else one of its own (named after the client when two clients'
  installations share a name).
- **Files that aren't there.** The preview looks on the disk for the files of every torrent
  (`client_import::files_problems`): those the client has pieces of must exist, be long
  enough, and be readable, else `filesProblem` says why. Started here, such a torrent would
  download them again, so one click leaves it out, and the wizard leaves it unticked.
- **One owner at a time** (`apitorrent_core::clients`). The `imported` table records each
  imported torrent's client and its config directory, that client's id for it (`source_id`, when a v2
  or hybrid torrent's id differs), and `taken_over_at`, NULL while that client may still run
  it. Nothing with `taken_over_at` NULL runs here: the import pauses there the
  torrents it would start (`client_import::take_over_running`) or, if the client is running
  but won't stop them, imports everything paused with a warning; `Core::resume` of a
  waiting torrent pauses it there first and refuses (`other_owner`, 409) if it can't;
  `POST …/import/take-over` does a whole space, one call per source
  (`GET …/import/waiting` lists them). It starts here what ran there: `clients::look` asks
  before anything is stopped (the client's files answer when it isn't running), and
  `imported.there` keeps which ones apitorrent asked to stop, so a second try after a
  failure doesn't take those for torrents the user stopped. The others are taken over too,
  and stay stopped (`leftStopped` in the report). Once they are stopped there, each torrent
  is brought up to date before it starts (see "Catching up" below). A client counts as not running only when no process
  of its uses the directory and nothing holds its lock file; when there is no telling, it
  counts as running. A login comes with the request, goes to that one take-over, and is
  never stored or logged. One that was refused isn't tried again by itself: qBittorrent
  bans an address after a few. Over HTTPS the certificate is the one in the client's
  settings (pinned), or one this machine trusts. For Deluge, pausing goes through
  `apitorrent_deluge::rpc` (port, pinned `ssl/daemon.cert`, `localclient` password from
  the config dir, read each time) and waits up to 30 s for Deluge to report the
  torrents stopped (`Paused`, or `Error`). A refused connection, or a config directory
  without its certificate or auth file, means no daemon is there and the torrent is taken
  over at once, but only if no `deluged` process runs with that config directory
  (`discover::running_daemon`, from `/proc`); one that does is an error. A running
  daemon's `--port` and `--ui-interface` override `core.conf` when connecting. The
  offline CLI import does the same before writing its rows.
- **Asked again on every start.** After the take-over, `Core::resume` (and a move's
  restart) first runs `clients::recheck`: one status query, and torrents
  the client runs again are paused there as above; failure refuses the start (`other_owner`).
  `restore` holds such torrents stopped and `recheck_restored` asks each source once,
  retrying every 10 s for 2 minutes (a daemon starting with the machine); one that never
  answers puts them back to waiting (`taken_over_at` NULL, paused, shown as "In Deluge", say).
  `imported.released_at` ends the asking: set when the client answers without the torrent,
  its config directory is gone, or the import was a leftover.
- **Catching up** (`apitorrent_core::catch_up`). The other client may have downloaded more,
  finished, moved or renamed a torrent since its import. So after the client confirms the
  stop, its files are read again and planned as the import planned them (`imported.choices`
  keeps the path mapping and options), and what changed is stored here: pieces, totals,
  seeding time, completion, files chosen since, and the folder and names its files are found
  under. That covers a magnet link whose metadata the client got meanwhile. The client's saved
  state can be minutes old (Transmission writes it every 6 minutes, rTorrent every 20), so it
  is only trusted for pieces it says are there. The rest are hashed from disk
  (`AddTorrent::check_missing`) if the client ran the torrent until the take-over, or its
  files were written after that state was, with an hour's margin. A complete torrent is never
  checked, so taking over thousands of seeding ones reads none of their data. If none of a
  torrent's files can be found where either side has them, or they are outside the space's
  storage roots, "Take over all" leaves that one waiting and says why. A torrent the client
  ran again after its take-over gets the same check for missing pieces.
- **In the background.** An import of thousands of torrents takes seconds, so the web UI
  never waits on a request for it: `POST …/import/{client}/jobs` and
  `POST …/import/take-over/jobs` start a job (`apitorrent_core::jobs`) and answer
  `202` with it at once; `GET …/jobs/{id}` (and `GET …/jobs`, the space's) report its
  phase, steps done of the total and the torrent it's on, then its outcome (the same
  report the waiting endpoints return, or a failure). One import and one take-over per
  space run at a time (`busy`, 409). Jobs live in the daemon's memory: a restart forgets
  them, not the work they finished. The wizard shows the progress and can be closed while
  it runs; a tray in the corner of every page (`web/src/components/Jobs.tsx`) keeps
  running and finished jobs in view. The same jobs hash new torrents (see "Creating
  torrents"). The import writes its rows 64 torrents to a
  transaction and probes each save path's volume once, rather than several commits and a
  probe per torrent.
- **Going on importing** (`apitorrent_core::following`). `POST …/import/following` follows a client
  on this machine into the space: its files are read every minute, and what is new is imported,
  paused, with the path mapping and options given (never the client's own settings).
  `followed_torrents` remembers what is dealt with, under the client's id and ours: imported, found
  here, or left out by the user (`leaveOut`). So a torrent removed here doesn't come back, and
  `Which::Except` skips reading those. A new torrent comes in at the second look that finds it, since
  clients save it in several files, and a leftover waits until the client lists it: Deluge writes
  the `.torrent` file at once and its list only every few minutes. With `takeOver`, those that came
  in (`followed_take_overs`, never what else waits in the space) are taken over at once. No login is
  stored, so where one is needed they wait. Failures are tried again every 5 minutes, and
  `GET …/import/following` has them with their reasons. It isn't in backups.
- **Private trackers.** Imported torrents announce as apitorrent everywhere. The wizard's
  "What comes over" and the CLI report's "Private" line list the private torrents'
  tracker hosts, to check that each lists apitorrent before starting them here.
- **From another machine** (`apitorrent_core::moving`). Torrents are copied and moved one at a
  time, over SSH. `apitorrent_import::machine::Machine` is the seam: list, stat, read a range,
  follow a link, and dial an address there. Nothing in it can write. `crates/apitorrent-ssh` is
  its one backend (SFTP, and forwarding inside the connection, so nothing listens here). The
  readers go through `files::Files` and the clients' remote controls through `Line`, so the same
  code serves both machines (`clients::Host`). What runs there is read from its `/proc`; where
  that view isn't certain, a client counts as running.
  - `POST …/import/machines` signs in and answers with the clients found, or with the machine's
    key to confirm; nothing is sent before it is. `POST …/import/machines/key` makes an SSH key
    for that machine and space, kept in `<data>/machine-keys` until no move needs it.
    `POST …/import/{client}/move` starts a move, and `…/import/moves` lists them. All of it is for
    the space's admins. A connection belongs to one space, and passwords stay in memory.
  - Each torrent goes through `Waiting`, `Placing`, and `Here`, or `Failed` with a reason
    (`move_torrents`). What the client has is fetched by the piece, checked in memory, and
    written to `.apitorrent-moving/<id>` in the folder it goes to. Then the client is asked to
    stop it, its state is read again, and what it got meanwhile is copied. The files get their
    names, never over others, and the torrent is added, started only if it ran there. Every step
    can be cut short: a second try goes by the table and by what is on the disk.
  - A lost connection is made again, with longer and longer waits. A refused login isn't tried
    again: shared servers ban addresses for it.
  - Its row in `imported` names the machine and has `released_at` set: the files are separate,
    so the old client isn't asked again.
- **With the daemon stopped.** The command writes the rows into `apitorrent.db`; they
  start on the daemon's next start. One planner (`apitorrent_core::client_import`) serves
  both ways in.
- **`--dry-run`** opens the database read-only (or not at all) and prints a plain-text
  report made to be pasted into a chat: counts, every save path and the storage root it
  falls in, labels, tags, the client's global and per-torrent limits and where they would go, and
  what can't be carried over and why (skipped torrents, and options with no
  equivalent here: move-completed, upload slots, sequential download, super-seeding,
  first/last piece priority, per-label limits). Logs go to stderr, so the report copies
  cleanly.
- **Options** (`ImportOptions` on the request; the CLI's `--no-…` flags). Each
  per-torrent option is on by default and can be left out in `client_import::plan`:
  labels (with `labelRenames`, rename or drop one), tags, queue order (else by date added),
  added and completed dates, totals and seeding time, skipped files (else downloaded), the client's tracker
  lists (else the `.torrent`'s), per-torrent limits (with upload slots) and stop-at-ratio,
  move when complete, sequential download, first and last pieces first, and super-seeding
  (the last two in `files::FileOptions`). Files, progress
  and renamed files always come (the files are found through them). The preview carries
  what the wizard needs to show each option for the ticked torrents (per torrent: private,
  limits, stop-at-ratio, skipped and renamed files, totals, edited trackers, options with
  no equivalent; per installation: the client's settings and label options).
- **Settings** (`options.settings`, one switch each; `--settings` takes all, `--setting
  NAME` one): into `default`, the picked ones become the instance's; into another space,
  its rates, connections and slots become the space's, and its global stop-at-ratio
  becomes each imported torrent's own seed limits (seed limits have no space level).
  Slow torrents and encryption are instance-wide, so only an import into `default` takes
  them. Deluge sets encryption for incoming and outgoing connections apart; apitorrent has
  one policy, so the stricter wins (forced either way is `required`), with a note. The
  client's folder for completed torrents (Deluge, µTorrent, BiglyBT) always becomes the
  space's own move-when-complete setting, `default`'s too, so no other space follows it. It
  goes through `pathMap`, and stays behind with a warning if the space can't use it. The
  preview marks each setting changed from the client's defaults (`changed`).
  Deluge's proxy (`proxy` in `core.conf`, libtorrent's types 1–5) comes over only into
  `default`, since it is the instance's; I2P, a proxy without a host and anonymous mode are
  listed with what can't come over, and the preview shows the proxy without its password.
- **Torrents without metadata.** A magnet link that is still waiting for its metadata is
  only in the client's own list, so every reader goes by that list as well as by the
  `.torrent` files. One with neither a `.torrent` file nor a magnet link is listed as
  skipped.
- **Leftover `.torrent` files.** Every `<id>.torrent` in `state/` is read, but one that
  neither `torrents.state` nor `torrents.fastresume` lists is a leftover: Deluge never
  runs it. The preview flags it (`leftover`); it imports paused, dated by the file's
  modified time (the fallback for any torrent without libtorrent's `added_time`), with
  nothing to take over, and `imported.leftover` keeps the provenance, shown as
  `TorrentSummary::leftover_in` ("Deluge leftover" in the list and detail pane).
- **Three dates.** `added_at` is when the other client added the torrent (unless added dates
  are left out), and `TorrentSummary::imported_at`, from `imported.imported_at`, is when it came
  over (`None` for a torrent added here). The list has a column for each ("Imported" is
  off by default), and the detail pane shows both. Magnet links still waiting for their
  metadata keep both too. `completed_at` is when the torrent first had every file it wants:
  the other client's date for an import, or when `Core::note_completed` saw it here
  (a torrent added over data that is already there completes when its check ends). Choosing
  more files later, or a recheck that finds damage, keeps the first date. Torrents from
  before migration 21 have an unknown date (0 in the database, none shown) rather than a
  made-up one; the first start after it fills in what Deluge's resume data still has
  (`Core::fill_completed`).
- **Twice is safe.** Torrents the space already has are listed and left alone.

### One client identity

apitorrent always presents as itself: the session's `-AT…-` peer id and announce `key`
for every torrent, its own `User-Agent` and announce format, and its own handshakes.
Earlier versions could present as another client to chosen trackers; that was removed.
Settings stored by those versions keep their rules under `identity`: on the first start
after upgrading, `apitorrent_core::identity_removed` pauses the torrents those rules
covered, logs an error naming the trackers to check, and drops the rules, so no torrent
silently starts announcing as apitorrent to a tracker that may not allow it.

**Magnet links are one session to their trackers**, as in libtorrent: the metadata fetch
announces on the torrent's schedule (`left` 16 KiB until the size is known). Its tracker
state (`metadata::TrackerSession`) goes to the torrent, which carries it on: the same
`trackerid`, and no second `started`. A fetch that is abandoned, or a magnet link removed
before its metadata arrives, sends `stopped`.

## Spaces

A space is a named partition of one daemon, with its own storage, limits, labels,
automation and members (`plans/spaces.md` has the decisions behind it). On upgrade a
`default` space (id 1) takes everything that exists; an install with one space looks and
works as before, and the UI hides the switcher.

### The space

- `apitorrent.db`'s `spaces` table: id, slug (used in URLs), name, description, and
  settings as JSON (`SpaceSettings`): **storage roots** (directories its torrents may save
  into; none means anywhere), a **default folder** (else the instance's download directory
  for `default`, its first root, or `<download dir>/<slug>`), **folders by label**, and
  **limits**: download and upload rate and connections (an engine level between the session
  and groups, `Session::set_space`) and queue slots.
- A torrent is keyed by `(space, id)` (`apitorrent_core::Key`); its id is still its
  info-hash, so URLs and qBittorrent hashes don't change. Labels and tags are a torrent's,
  so each space has its own.
- **A label decides, tags describe.** A torrent has at most one label, which picks its group
  and the folder a new one goes to. It can have up to 100 tags (`apitorrent_types::tags`),
  which pick nothing: those need one answer. Tags are compared exactly, hold no commas
  (qBittorrent's API and the program variables separate them with commas), exist while a
  torrent has them, and are kept sorted as a JSON list in `torrents.tags`. `PATCH /torrents`
  adds and removes some; `PUT /torrents/{id}/tags` replaces them all. Edits run one at a
  time (`Core::edit_tags`), so two clients adding a tag at once both get theirs in.
- **Saved filters** (`saved_filters`, `GET`/`POST /filters`, `PUT`/`DELETE /filters/{id}`)
  belong to one user in one space. They hold what the web UI's list can be filtered by
  (`TorrentFilters`), not the sort order. They change nothing for anyone else, so a viewer
  keeps some too; a `read` token can't. Without sign-in the user is `local`. They go with
  their user or their space.
- **Deleting a space** is refused while it has torrents, rules, channels or subscriptions;
  `default` stays.
- **Its disks**: `GET /api/v1/storage` lists the filesystems holding the space's storage
  folders and its torrents' save paths (`apitorrent_core::storage`), each with its size,
  free and available bytes, and the space's torrents' size, bytes on disk and bytes still
  to download there; the web UI's status bar shows one segment per filesystem. Each folder
  is looked up on its own (`fs4::statvfs`) rather than by listing the machine's mounts, so
  mapped drives and shares count and an unused hung NFS mount is never touched. Folders
  group by device id on Unix (the mount point is the topmost folder on the same device;
  Linux adds device and type from `/proc/self/mountinfo`), by drive or share on Windows.
- **Its memory**: `GET /api/v1/memory` gives the process's physical memory, split so the
  parts add up to it (`apitorrent-memory`, `apitorrent_core::memory`):
  - The system's figure, private and file-backed: `/proc/self/status` (`RssAnon`, not a
    page walk) on Linux, `GetProcessMemoryInfo` (`PrivateWorkingSetSize`) on Windows, the
    total only elsewhere. File-backed is the program's code and mapped files.
  - A counting global allocator in `apitorrentd` and the desktop app gives the bytes in
    Rust's live allocations. V8 (each plugin isolate's heap statistics, sampled on its own
    thread) and SQLite (`sqlite3_memory_used`) allocate outside it and say what they hold.
    Private memory left over is what the allocator keeps for reuse, and threads' stacks.
    glibc returns little of that by itself, so on Linux both look once a minute and
    calls `malloc_trim` when it has grown by 32 MiB since the last trim
    (`apitorrent_memory::keep_trimmed`). They also limit glibc to four memory pools, since
    each one keeps scraps that a trim can't return.
  - Rust's allocations are split by owner from `heap_bytes()` estimates (capacities) of the
    structures that grow: each space gets its torrents' pieces being downloaded, metadata,
    live state (picker, hashes, file tables, trackers, known peers, the core's records and
    summaries) and connections (state and read/write buffers), and its own instances of
    space-aware plugins. Torrents measure themselves once a tick. The DHT, uTP's
    connection buffers and the blocklists are server parts; what no part claims is the
    rest of the heap.
  Spaces the caller can't see are one part, without names. A torrent in several spaces
  counts in each, and once in the total.
- **Piece hashes** (`apitorrent_metainfo::shelf`): the v1 hashes are most of a torrent's
  metadata, 20 bytes a piece, and a torrent that only seeds hardly ever needs them. So once
  a torrent is saved, they leave memory (`Info::shelve`) and are read back from its
  `.torrent` in the database, and checked against the info-hash, when something needs them:
  - They stay while the torrent downloads or is checked, and for a minute after a peer asks
    for the metadata, since it asks for one 16 KiB piece after another.
  - They are read on a blocking thread, never by a torrent's task. The names and sizes stay
    in memory, so nothing else ever waits.
  - Hashes that can't be read are an error on the torrent, never a bad piece: no peer is
    blamed and no piece is dropped.
  - v2 piece layers stay in memory.
- **Network identity is shared** (decided 2026-11-09): one peer port, one DHT node, one
  peer id.

### Members and which space a request is in

- `auth.db`'s `space_members`: a role per (user, space). Server admins and the local owner
  act as admins everywhere. API tokens carry the space they were made in
  (`api_tokens.space_id`); each user's last space is remembered.
- A request's space comes from, in order: the **token's space** (a URL naming another is
  403); the **path prefix** `/s/<slug>/`, which the server strips before routing (web UI,
  API, sync socket and plugin routes alike; `OriginalUri` keeps it for links); a **host
  name** mapped with `--space-host <host>=<slug>`; then the caller's **default**, their
  last space or their first, or `default` for a server admin. A caller who isn't a member
  gets **404**, as for a space that doesn't exist, so slugs don't leak.
- Writes need the `user` role in the space; channels, subscriptions and imports need its
  `admin`. Instance settings, bans, plugin management and spaces themselves are server
  admins'.
- A space's **admins** see its members and invitations, invite people into it (see
  "Authentication"), and change or remove its existing members. They add someone who
  already has an account by inviting them: signed in, the person joins with that account.
  Adding a user directly stays with server admins, who can see every account.
- **A space keeps an admin**: its last admin can't leave it or step down (409). Server
  admins don't count as its admins (they administer every space anyway), nor do disabled
  users; a server admin can still change or remove anyone. Routes that name what
  they act on (`/spaces/…`, `/invitations…`, `/users…`) check the caller's rights there,
  not in the request's own space, so this works from a page in any space.
- `GET /space` (the request's space, the caller's role and the spaces they may switch to),
  `GET/POST /spaces` and `GET/PUT/DELETE /spaces/{slug}` (server admins),
  `PATCH /spaces/{slug}` (name, description, and the badge's icon and color; server admins
  and the space's admins),
  `/spaces/{slug}/members[/{user}]` and `GET /spaces/{slug}/invitations` (server admins and
  the space's admins), `POST /invitations`, `GET /invitations` (server admins),
  `DELETE /invitations/{id}`, and `GET /users`, `PATCH|DELETE /users/{id}` and
  `POST /users/{id}/recovery` (server admins). The public `POST /auth/enroll/info`,
  `…/start`, `…/finish` and `…/password` open a link. `GET /torrents?space=all` and `/sync?space=all` show
  every space to a server admin; summaries carry their `space`.

### One torrent in two spaces

The engine keeps **one torrent per info-hash**; each space holding it is an **entry**
(`apitorrent_engine::EntryParams`) with its own trackers, limits (rates and connections,
drawing from its space's and group's buckets), pause state and transfer counts.

- **Peer attribution.** Every connection belongs to one entry, whose limits it draws from
  and whose counts and tracker reports it adds to. A peer a tracker returned belongs to
  the entry that announced there; DHT, PEX, LSD, web seed and incoming peers belong to the
  oldest running entry.
- **Trackers.** Each entry announces to its own list, with its own `uploaded` and
  `downloaded`; `left` is the swarm's, so an entry added once the data is complete
  announces `left=0` from the start. A URL two running entries list is announced by the
  older only; pausing or removing it hands that tracker to the next. Private torrents
  keep DHT and PEX off, as before.
- **Editing an entry's trackers** (`PUT /torrents/{id}/trackers {tiers}`, the space's
  users; the details' Trackers tab): tiers are trimmed, empty ones dropped, each URL
  `http`, `https` or `udp` and listed once. The list is stored per entry
  (`torrents.trackers`, JSON; NULL means the `.torrent`'s own) and survives restarts and
  swarm moves. The engine retargets the running entry (`TorrentHandle::set_trackers`):
  a new tier that keeps a tracker of an old one takes over its state (started, tracker
  id, schedule, an announce under way), so a tracker that stays never sees `stopped` and
  `started` again; a started tier whose trackers are all gone is told `stopped`. A
  magnet still fetching its metadata can't be edited yet.
- **Announce now** (`POST /torrents/{id}/announce`, `POST /torrents/announce {ids}`; the
  torrent menu and the Trackers tab). Each tier's tracker is announced to at once when its
  `min interval` since the last announce has passed (without one: 5 minutes, or its
  regular interval if that's shorter, but at least a minute; 10 seconds after a failed
  announce). Otherwise the next announce moves up to the moment it has, and the answer
  names the tracker and that time (`waiting`), which the UI shows. Paused, queued and
  checking torrents answer with why they can't. A magnet link fetching its metadata
  announces too, and asks the DHT again.
- **Tracker passkeys** (`GET /tracker-passkeys`, `POST /tracker-passkeys/replace
  {id, newPasskey}`, the space's admins; Settings → Tracker passkeys).
  `apitorrent_tracker::passkey::find` locates the token in an announce URL without
  re-serialising it: a query value under `passkey`, `authkey`, `torrent_pass`, `pid` and
  the like (8+ token characters), else a path segment of 16+ letters and digits with
  both kinds. Passkeys are grouped across the space's entries (one passkey may serve
  several hosts) and named by a hash prefix (`apitorrent_core::passkeys::id`); the API
  never returns one, only its first and last four characters. A replace checks the new
  one has the shape the old one's place needs, then rewrites only those characters on
  each entry through the same path as an edit, dropping a URL that becomes a repeat.
  Magnets still fetching metadata are listed as skipped. Logs never carry a passkey:
  the engine's announce logs go through `passkey::redact`, and tracker network errors
  drop reqwest's URL (`without_url`).
- **Internal transfers are never reported.** Data one entry's peers brought in reaches
  the others through the files (below), not the wire, so no other entry's tracker ever
  hears of it as downloaded or uploaded.
- **Files.** The engine torrent's storage is the *primary* entry's save path (the oldest;
  only the primary saves pieces, so a restart comes back on the same files). Every other
  entry gets each wanted file in its own save path once the file is complete, by the
  content library's hard link, then reflink, then copy (`Core::place_secondaries`). File
  selections are per entry; the swarm downloads the union, so a file only another space
  wants still lands in the primary's folder.
- **Removing an entry** removes only its own files (never a path another entry uses).
  Removing the primary moves the swarm to the next entry's files (`Core::move_swarm`):
  the engine torrent restarts there and checks them. The swarm runs while any entry does.
- Private trackers usually put a `source` in the info dict, so the same release from two
  trackers has two info-hashes: two torrents sharing files through the content library,
  as before.

### Automation and plugins per space

- Rules, channels and subscriptions belong to a space (`automation.db` migration 2) and
  act on its torrents and folders. A candidate belongs to the space whose source offered
  it, or to every space when the source is global; a channel id stays unique across the
  instance, since it names a feed.
- A plugin whose manifest says `"spaceAware": true` runs **one instance per space**, each
  with its own settings (`plugins.db`'s `space_settings`; `default`'s stay in `plugins`),
  key-value data and schedule (kept under `<id>@<space>`), its torrents API working on its
  space, and its candidates its space's. Its `tokens:verify` takes only tokens of that
  space, and `mayWrite` follows the owner's role there. Plugin routes go to the instance
  of the request's space; that space's admins may change its settings. Other plugins are
  global (*shared*): one instance on `default`, managed by server admins. A space's admins
  get the Plugins page for their space: they see every plugin, labelled *per space* or
  *shared*, and read and change the settings and logs of the per-space ones' instances in
  their space; installing, approving, enabling and removing stay with server admins. `rss`, `qbittorrent-api`, and `sabnzbd-api`
  are space-aware, so a Sonarr with a token from space `tv` and the URL base
  `/s/tv/api/v1/plugins/qbittorrent-api` works in `tv`.

## Performance targets

- Sustain 10,000 loaded torrents, of which 2,000 are active, on a small home server.
- The UI list stays smooth at 10,000 rows. The UI virtualises the list, and the sync
  protocol sends only the fields the UI subscribes to.
- Startup with 10,000 torrents takes under 5 s to a usable UI. Torrents resume lazily.
- Line-rate download on 10 GbE with NVMe storage. Piece hashing runs on a dedicated pool,
  using SHA-NI or ARMv8 crypto extensions where available. Writes are vectored, and the
  disk I/O pool is separate from the network.

## Updates

The desktop app and the daemon update themselves. They install only what apitorrent's own
update key signed, so no paid code-signing certificate is involved. Plan and decisions:
`plans/update-signing.md`.

- **The key** is one minisign (Ed25519) pair, in the format the Tauri CLI writes. The
  private half exists only in the GitHub Actions secrets `TAURI_SIGNING_PRIVATE_KEY` and
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (made once by `scripts/update-signing-key.ts`). The
  public half, `release/update-signing.pub`, is compiled into both programs by
  `apitorrent-update`'s build script. **A build without that file never installs an
  update**; it still says when one exists. There is no switch to accept an unsigned or
  older build.
- **Releases** (`.github/workflows/release.yml`): every file gets a `.sig`; the desktop
  build makes signed updater bundles; the last job writes `latest.json` (the desktop
  app's) and `apitorrentd-manifest.json`, which lists each target's bare executable with its
  URL, size and SHA-256, and signs both. The release is a draft; programs look only at
  GitHub's latest *published* release (`/releases/latest` never returns drafts or
  prereleases), so nothing ships until a person publishes it.
- **The daemon** checks once a day (`UpdateSettings.checkDaily`, on by default, kept in
  `<data dir>/update.json`) and tells admins in the web UI. An executable in `/usr/bin` or a
  Homebrew `Cellar` belongs to a package manager, and `--no-update-check`
  (`APITORRENT_NO_UPDATE_CHECK`) says so for any other. Then the daemon starts no
  updater at all: no check, the update endpoints answer `updates_unavailable` (so the UI
  shows nothing), and `apitorrentd update` reports but won't install. An admin installs with
  `POST /api/v1/system/update/install` (audited), the UI's button, or `apitorrentd
  update`; `autoInstall` (off by default) installs without asking. The install, in
  order: the manifest's signature against the compiled-in key (before parsing it), its
  `product`, a version newer than the running one, an entry for this build's target, and
  a download whose size and SHA-256 match. Everything comes from the signed manifest, not
  the release's metadata. The download lands next to the executable and is renamed over
  it (Unix: atomic; Windows: the running exe is renamed to `<exe>.old` first and removed
  on the next start). Then the daemon waits for a quiet moment, shuts down cleanly and restarts:
  under systemd (`INVOCATION_ID` set) it exits with code 75 for `Restart=on-failure` to start the
  new binary; otherwise it re-executes itself with the same arguments. If it is stopped for
  another reason while it waits, it stays stopped, and the next start is the new version.
- **The quiet moment** (`InUse` in `apitorrent-media`, `in_use.rs`; plan: `plans/restart-when-quiet.md`):
  whatever sends a file to a person holds a `Use` while it does: every download slot (torrents' files, zips,
  shared media, and what TVs play), and downloads of backups and `.torrent` files. BitTorrent peers and the
  read-only folder don't count. It is quiet 10 minutes after the last one ended, or after the start. An open connection that
  sends nothing, such as a paused film, holds the restart too. After 24 hours, any moment will do when nothing
  was sent in the last 10 minutes by a connection that is still open. `UpdateStatus.waiting` says that a restart waits, and
  `POST /api/v1/system/update/restart` (audited) doesn't wait. Neither does a manifest with `urgent: true`, which the
  release workflow writes when the tag has `release/notes/<tag>.urgent`.
- **Scripts** that replace the program ask with `apitorrentd ready-to-restart` (exit code 0: ready, 3: not yet, 1: can't
  tell). It calls `GET /health/restart`, which answers only to the key in `<data dir>/local-key`. The daemon writes a new one at
  each start, readable by its own user. A check for loopback wouldn't do, because a reverse proxy's requests come from there too.
- **Any shutdown** gives open requests 5 seconds to finish, then closes them, so a film that plays can't hold it up.
- **What a restart interrupts goes on by itself** (plan: `plans/survive-restarts.md`). The page's player asks for up to a minute
  whether the server is back (`reconnect.ts`), and plays on from where it was. A film that is passed on from another server
  (`Passing`) waits as long for that server and asks for the rest, on the same connection to the TV. The TVs' listener says no goodbye before
  a restart (`Leaving::BackSoon`), because some TVs would then stop: that is a restart for an update, or a stop within two minutes
  of a yes to `ready-to-restart`.
- **Listening sockets can outlive the process** (`handover` in `apitorrent-http`): with `FileDescriptorStoreMax=` and
  `NotifyAccess=main` in the unit, systemd keeps each one while the service restarts, and hands them to the next process. Who connects in between waits
  and isn't refused. The daemon tells systemd to let go of an address that it no longer listens on.
- **The desktop app** uses `tauri-plugin-updater` with the same key, checks daily, and
  installs when the user clicks. Local mode runs the core inside the app's process, so
  the app update is its daemon update; the in-process server has no update endpoints.
  The plugin refuses older versions, but the Tauri CLI that signs (2.10.1) doesn't record
  the version in the signature yet, so `requireSignedVersion` is off: a forged
  `latest.json` could pair a higher version number with an older signed installer. That
  needs control of the release's assets.

## Cross-platform notes

- **Paths**: torrent file names are sanitised. That covers Windows reserved names (`CON`,
  `NUL`, …), trailing dots and spaces, illegal characters, `..` and absolute components, and
  long paths: the core uses `\\?\` internally on Windows.
- **Services**: on Linux, `packaging/linux/install.sh` (also a release asset) installs a
  systemd unit, with the executable in `/opt/apitorrent` owned by the service user so
  self-update can replace it. Any systemd unit needs `Restart=on-failure` (or `always`)
  for self-updates: the daemon exits with code 75 to be restarted into the new binary.
  Homebrew's service covers macOS (`Formula/apitorrentd.rb`). There is no Windows service yet.
- **Packages** ([`packaging/linux`](../packaging/linux/README.md)): the release workflow builds the Linux programs against
  glibc 2.28 (cargo-zigbuild) and makes the daemon's `.deb` and `.rpm` (nfpm). Publishing a release runs
  `.github/workflows/packages.yml`, which rebuilds the apt and dnf repositories on GitHub Pages from the last three
  releases and points the Homebrew formula and cask, both in this repository, at the new one. The packages are signed
  with an OpenPGP key of their own, not the update key.
- **Desktop**: Tauri 2, with WebView2 on Windows, WKWebView on macOS and WebKitGTK on Linux.
