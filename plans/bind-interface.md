# Bind to a network interface

Step 2 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/bind-interface`.

## Goal

One setting names a network interface. Peers (TCP and uTP, in and out), the DHT, local
discovery, trackers (HTTP and UDP), web seeds, port mapping, and name lookups use it and
nothing else, on Linux, Windows, and macOS. When it is missing, down, or without an address,
that traffic stops, the UI says why, and it resumes by itself.

## Decisions

- **One crate, `apitorrent-netif`**, owns every bound socket. `Net` is a cheap handle: either
  unbound (the OS picks), or bound to an interface that is up or down right now. Everything
  that opens a socket for torrents takes one; nothing else calls `bind` or `connect`.
- **Two locks on each socket**: pinned to the device (`SO_BINDTODEVICE`, `IP_BOUND_IF`,
  `IP_UNICAST_IF`) and bound to the interface's own address. The address alone isn't enough on
  Linux and macOS; the device alone lets Linux use another interface's address as the source.
- **One address per family**, kept while the interface still has it, so a rotating IPv6
  privacy address doesn't drop every peer. Link-local and APIPA addresses don't count. A
  family without an address is refused, not sent another way.
- **The interface is watched** by polling every 2 seconds. The poll drives the UI and the
  rebinding; it isn't what stops a leak, because the OS refuses the pinned sockets itself.
- **A change closes everything** made before it: peers, requests in flight, listeners, DHT.
- **Live**: no restart to set, change, or clear it.
- **DNS**: with an interface set, names are looked up through it, never by the system
  resolver. Servers: the setting's list, else the interface's own, else the system's
  non-loopback ones, always asked through the interface. None: lookups fail and the UI says so.
- **TLS when bound**: Windows and macOS verify certificates with OS calls that may fetch
  revocation data over any interface. Bound requests verify with webpki against the OS trust
  store instead, as Linux always does.
- **Also bound**: the blocklist download, the port check, plugins' requests (rules, feeds,
  `.torrent` downloads), and the connection to a proxy.
- **Not bound**: the web UI and API, update checks, HTTPS certificates for the web UI,
  importers, the check of a storage root's web link, and a plugin's requests to a local
  address it was granted (an indexer on this machine).
- **Port mapping when bound**: NAT-PMP only, to that interface's gateway. `igd-next` opens its
  own HTTP connections, which can't be bound.

## Steps

1. [x] `apitorrent-netif`: state, watching, sockets, DNS, with tests
2. [x] Proxy, tracker, uTP, DHT, port mapping, and plugins take a `Net`
3. [x] Engine: bring the network side up and down while running
4. [x] Core, types, API: the setting, its status, the list of interfaces
5. [x] Web: the card in Settings → Network, the status bar
6. [ ] **Now:** leak test in network namespaces (`crates/apitorrentd/tests/interface_leak.rs`): Linux CI, and a container on the build host
7. [ ] Docs, `features.md`, tick step 2
8. [ ] Push, CI, local builds, clean up

## Findings

- 2026-12-19: on the build host, `docker run --network none --cap-add NET_ADMIN --cap-add SYS_ADMIN`
  allows `unshare -n`, so the namespaces live in a container and the host isn't touched.
- reqwest's `local_address` takes one family, and `interface()` doesn't exist on Windows.
  hyper-util drops the destination's addresses of the other family when a single local address
  is set, IP literals included, so nothing goes out unbound. The cost: on Windows, with an
  interface that has both, an HTTP tracker or web seed with only IPv6 isn't reached.
- Stored settings that don't parse used to become the defaults, which would unbind. The
  interface is now saved from them, and without it the daemon refuses to start.
- A `PUT /settings` from a client that doesn't know `bind` would have cleared it, so a missing
  one keeps what is stored.
- On Linux an accepted socket is already pinned, and pinning it again is refused (`EPERM`).

## Things not to do

- Don't change network settings on the development machine or on a server.
- Don't change the build host's unprivileged user namespace setting.
