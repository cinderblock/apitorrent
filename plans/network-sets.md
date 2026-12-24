# Several network interfaces, backups, and a choice per space

Follows [`bind-interface.md`](bind-interface.md), which binds everything to one interface.

## Goal

What the user asked for (2026-12-19):

- Torrents use any number of network interfaces at once, not one.
- The web UI and API (HTTPS) listen on their own set of interfaces.
- A space can have its own choice.
- Some interfaces can be backups, used only while the main ones are down.

It still fails closed: with no interface of the set up, that traffic stops, and nothing is
sent over an interface that isn't in the set.

## Decisions already made

The user, 2026-12-20:

1. **Private torrents use one address at a time**, the first main interface that is up: some
   private trackers flag an account seen from several addresses. A switch in Settings lets
   them use every interface. It takes effect while running, without a restart.
2. **The web UI's interfaces can be changed in Settings**, not only by flag. A change undoes
   itself unless it is confirmed from the new address within a minute.
3. **A space's set covers its torrents only**, not its web UI, for now.

## Design

**A set** is a list of interfaces, each **main** or **backup**, with its own DNS servers and,
optionally, its own peer port (VPN providers forward a different one on each).

- Every main interface that is up is used.
- With no main one up, the first backup in the list that is up is used, alone.
- When a main one returns, the backup is dropped once the main one has been up for 30
  seconds, so one that comes and goes doesn't drop every peer each time.
- With none up, traffic stops and the UI says why, for each interface.
- An empty set means any interface, as now. The one interface stored today becomes a set of one.

**Who has a set.** The server has one. A space follows the server's, or has its own. Only
server admins change either, because a space's own admin could otherwise take its torrents
off the VPN. Server-wide requests (blocklist, port check) use the server's set.

**Engine.** What was one per session is one per interface, an *uplink*: the `Net`, the
listeners, uTP, DHT, LSD, port forwarding, the tracker and web seed clients, the peer id, and
the evidence of whether peers can reach it. Spaces that share an interface share its uplink.

- An uplink no set uses now is *on standby*: its `Net` refuses everything, as when the
  interface is down. So a backup is closed by the same lock that stops leaks.
- What a set uses now is its *route*, worked out in one place (`route.rs`, a pure function)
  and published to every torrent. Each connection, announce, and web seed runs for as long as
  its route has its uplink, so a change of set ends exactly what no longer belongs.
- **An incoming connection on an uplink its torrent doesn't use is refused**, as if the
  torrent weren't there, also in the encryption handshake, which would otherwise answer. The
  DHT and LSD on an uplink name only torrents that use it.
- New connections go to the uplink with the fewest for that torrent, among those with an
  address in the peer's family. A peer met on two uplinks is kept once.
- Each uplink has a peer id of its own, so nobody can tie the addresses together by it, and
  trackers that go by peer id list each address. A torrent held to one address keeps one peer
  id across a change of interface, so its tracker sees it move rather than appear twice.
- Peer port: the interface's own, else the server's. When "any interface" and a bound one want
  the same port, the second to open picks a free one (they can't share a port on Linux).
- Rate and connection limits stay as they are: across all uplinks.

**Trackers.** Each entry announces once per uplink it uses. As for hybrid torrents' second
hash, only the first reports transfer, and trackers that credit accounts hear only that one.
With the private switch on, each uplink reports the bytes that went over it.

**Web UI and API.** `--api` takes several addresses or interface names, and the rule that a
non-loopback one needs TLS, a trusted proxy, or `--allow-insecure-lan` holds for each. An
interface that comes up later is listened on then. The settings can choose interfaces in its
place; `127.0.0.1` always stays. A change that closes the address it was made from is on
trial for a minute, with links to confirm it at a new address (`/keep-network`, open without
sign-in, since the browser has no session there).

**UI.** In the places that exist: the card in Settings → Network becomes a list (main, backup
in order), a space's settings get "the server's" or its own list, and the status bar names
what is down or running on a backup. `SessionStats::network` becomes a list.

## Steps

Each lands complete, with its tests.

1. [x] Engine: uplinks and routes, for the server's set and each space's
2. [x] Server set: migration of the stored setting, API, UI
3. [x] Space sets: core, API, UI
4. [x] Web UI and API on several addresses and interfaces
5. [x] Leak test: two VPNs and an ordinary network; two spaces on different sets; a main one
       going down and returning; nothing of one space on the other's interface
6. [x] Docs, `features.md`, CI, local builds (on master 2026-12-20: `32f61e8e`, `7143be62`)

## Findings

- `Session` has one `Net`, `Online`, `Dialer`, `TrackerClient`, and listen port in `Shared`;
  torrents read them from there in about 20 places. That is step 1.
- "Lanes" already means something in the announcer (`Announcer::fit_lanes`), hence "uplink".
- `ServerConfig::listen` is one `SocketAddr`. `--plugin-listen` already opens extra listeners
  under the same rules (`check_listen`), so the server can serve on several.
- A VPN whose server stopped answering still counts as up: WireGuard has no notion of a
  connection. Backups take over when an interface goes down, not when it goes quiet.

- Two uplinks can overlap for a moment on one port: switching between "any interface" and a
  single one opens the new before the old has closed. On Linux TCP then fails and is tried
  again. On macOS TCP opens and only UDP fails, which used to mean "another program has it, go
  on without uTP". Now it is an error, and tried again, while an uplink of ours holds the port.
  And the new one, finding the port taken, looked whether the other was there to stay before
  the change was complete, and took a random port for good. Now it waits for the change, and a
  port given up that way comes back once it is free (`Shared::reclaim_ports`).
- Windows lets one program hold a port on every address and on a single one at once, so there
  both uplinks keep the usual port. A connection goes to the socket bound to its address.
- The DHT runs once per interface. `/stats` adds up only those the space uses, with a routing
  table for each, so a space on a VPN isn't shown the server's own public address there.
- The build host's disk was full (`rbuild` exit 73) and the local queue long while this was built,
  so the checks ran on GitHub's runners from `gaps/bind-interface*` branches.

## Things not to do

- Don't name the interfaces' addresses in the self-signed certificate: it would show one
  network's address on another.
- Don't change network settings on the development machine or on a server.
