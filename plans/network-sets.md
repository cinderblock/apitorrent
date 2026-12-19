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

## Design (a proposal, until the open questions are answered)

**A set** is a list of interfaces, each **main** or **backup**, with its own DNS servers.

- Every main interface that is up is used.
- With no main one up, the first backup in the list that is up is used, alone.
- When a main one returns, the backup is dropped.
- With none up, traffic stops and the UI says why, for each interface.
- An empty set means any interface, as now. The one interface stored today becomes a set of one.

**Who has a set.** The server has one. A space follows the server's, or has its own. Only
server admins change either, because a space's own admin could otherwise take its torrents
off the VPN. Server-wide requests (blocklist, port check) use the server's set.

**Engine.** What is one per session today becomes one per interface in use, an *uplink*: the
`Net`, the listeners, uTP, DHT, LSD, port forwarding, the tracker and web seed clients, and
the evidence of whether peers can reach it. Spaces that share an interface share its uplink.

- A torrent holds the uplinks its space's set gives it now. Dials, announces, and web seeds
  go only through those.
- **An incoming connection on an uplink its torrent doesn't use is refused**, as if the
  torrent weren't there. The DHT, LSD, and PEX on an uplink name only torrents that use it.
- New connections go to the uplink with the fewest for that torrent, among those with an
  address in the peer's family. A peer met on two uplinks is kept once, as now by peer id.
- Moving a torrent to another space, or changing a set, drops the connections that no
  longer belong, and only those. One interface failing doesn't touch the others.
- Each uplink has its own peer port, kept once chosen. VPN providers forward a different
  port on each, and "any interface" beside a bound one can't share a port on Linux.
- Rate and connection limits stay as they are: across all uplinks.

**Trackers.** A public torrent announces on every uplink it uses, because a tracker records
one address per announce. A private one: see question 1.

**Web UI and API.** `--api` takes several addresses or interface names, and the rule that a
non-loopback one needs TLS, a trusted proxy, or `--allow-insecure-lan` holds for each. An
interface that comes up later is listened on then.

**UI.** In the places that exist: the card in Settings → Network becomes a list (main, backup
in order), a space's settings get "the server's" or its own list, and the status bar names
what is down or running on a backup. `SessionStats::network` becomes a list.

## Steps

Each lands complete, with its tests.

1. [ ] Engine: uplinks, with one per session as today (no change in behavior)
2. [ ] Server set: several mains, backups, migration of the stored setting, API, UI
3. [ ] Space sets, refusing incoming connections for other spaces' torrents
4. [ ] Web UI and API on several addresses and interfaces
5. [ ] Leak test: two VPNs and an ordinary network; two spaces on different sets; a main one
       going down and returning; nothing of one space on the other's interface
6. [ ] Docs, `features.md`, CI, local builds

## Findings

- `Session` has one `Net`, `Online`, `Dialer`, `TrackerClient`, and listen port in `Shared`;
  torrents read them from there in about 20 places. That is step 1.
- "Lanes" already means something in the announcer (`Announcer::fit_lanes`), hence "uplink".
- `ServerConfig::listen` is one `SocketAddr`. `--plugin-listen` already opens extra listeners
  under the same rules (`check_listen`), so the server can serve on several.
- Step 6 of `feature-gaps.md` is changing `torrent.rs` now. Start step 1 after it lands.

## Open questions

1. **Private torrents on several interfaces.** Recommended: one address at a time (the first
   main interface that is up), since private trackers often limit or flag an account seen from
   several addresses; a switch lets a set use all. Public torrents always use all.
2. **Where the web UI's interfaces are set.** Recommended: in Settings too, not only by flag.
   A change is undone by itself unless it is confirmed from the new address within a minute,
   so nobody locks themselves out.
3. **Per space, for the web UI too?** Recommended: not at first; a space's set covers its
   torrents. Spaces can already have their own host name (`--space-host`).

## Things not to do

- Don't change network settings on the development machine or on a server.
