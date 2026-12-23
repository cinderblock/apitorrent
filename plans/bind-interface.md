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
6. [x] Leak test in network namespaces (`crates/apitorrentd/tests/interface_leak.rs`): Linux CI, and a container on the build host
7. [x] Docs, `features.md`, tick step 2
8. [x] Push, CI, local builds, clean up
9. [x] Gemini review of the new UI text and the README bullet
10. [x] Follow-up: the leak test failed once in CI on Linux. Cause and fix below. Repeated runs
    on the build host: 32 of 40 passed without the fix, 60 of 60 with it
11. [x] Follow-up: nothing is refused around the VPN when the server stops, or changes its
    interface. Cause and fix below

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
- The leak test counts only what apitorrent sends. The system's own refusals from the ordinary
  address (a TCP reset, ICMP "unreachable") aren't a leak, and `refusal()` in
  `interface_leak/wire.rs` leaves them out.
- A branch can be tested before it lands: push it, then
  `gh workflow run ci.yml --ref <branch>`. That is how the checks ran while the build host's disk
  was too full for `rbuild` (exit 73).
- CI's first run of the leak test failed with "never seen: PeerUtp/IPv4": after the switch, the
  old uTP socket still held the port, so the log said "uTP is off here: could not bind ...
  Address already in use", and uTP stayed off. `UtpSocket::close` now waits until its socket
  is gone.
- The leak test does fail without the pin: with `SO_BINDTODEVICE` taken out, on a throwaway
  branch, the VPN saw almost none of the traffic.
- The leak test then failed in 7 of 18 runs: ACKs without data from the VPN's address, on the
  ordinary network, answering a peer's FIN again and again. Linux answers for a socket the
  program has closed (FIN_WAIT2, TIME_WAIT), and over IPv6 it takes the bound interface only as
  a preference. `Connection` keeps the socket until the peer closes.
- The follow-up (step 10): the test now prints the whole conversation of a connection that
  leaks, and each one was a socket closed before the other side was done: announces dropped
  as the daemon stopped (the tracker resends its FIN, and about 13 s later, once the test
  has taken the VPN away, Linux resets it without the pin: CI's failure), a peer connection
  dropped between connecting and its first use, and a DNS answer after its socket was closed
  (ICMP "unreachable" to the DNS server).
- Step 11: `spaces_keep_to_their_own_interfaces` failed in 3 of 721 runs, on master too
  ([run](https://github.com/cinderblock/apitorrent/actions/runs/51376597587)): the server had stopped, a DNS or tracker answer came just
  after, and Linux refused it over the ordinary network, quoting it. Looking for the same elsewhere
  found worse: when the server or a space changed its interface, uTP and WebRTC peers went on
  sending to the closed port for many seconds, each packet refused around the VPN. The new test,
  `nothing_closes_while_answers_are_on_their_way`, failed 3 of 3 times without the fix.
  Removing a torrent was fine already: its sockets stayed 5 seconds.
- Step 11, the choice: sockets stay open for a moment, because once a socket is gone, only an
  administrator's `ip rule` or firewall decides where Linux answers from. That isn't enough for
  peers, so they are told (a uTP reset, a DTLS `close_notify`), and a late uTP packet is reset
  through the pinned socket.
- Step 11: the first version still failed 2 of 257 times ([run](https://github.com/cinderblock/apitorrent/actions/runs/51386820456)).
  WebRTC peers that were still connecting weren't told: a new network dropped those connections
  silently, and str0m's `close()` is refused while SCTP opens, without a `close_notify`. Now the
  connection is finished first, for 0.4 seconds at most. Since then none of 841 runs of the new test
  and none of 672 of the old one failed ([run](https://github.com/cinderblock/apitorrent/actions/runs/51394603910)).
- reqwest can't be given a socket: `connector_layer` wraps its connector, but the connection
  type can't be made outside reqwest. So bound requests use hyper-util's client with a
  connector of ours, and reqwest's request, response, and body types. This also ends the
  one-family limit on Windows, above.
- On Linux an accepted socket is already pinned, and pinning it again is refused (`EPERM`).

## Things not to do

- Don't change network settings on the development machine or on a server.
- Don't change the build host's unprivileged user namespace setting.
