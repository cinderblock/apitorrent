# Issues

Problems found while working on something else. Each entry is enough to start a fix.

## qBittorrent plugin: qBitController can't read the torrent list

Found 2026-12-19, by reading the app's source (github.com/Bartuzen/qBitController,
`ServerState.kt`). Its main list comes from `sync/maindata`, and it needs fields in
`server_state` that `plugins/qbittorrent-api` doesn't send: `global_ratio`,
`total_wasted_session`, `total_peer_connections`, `read_cache_hits`, `total_buffers_size`,
`write_cache_overload`, `read_cache_overload`, `queued_io_jobs`, `average_time_queue`,
`total_queued_size`, and `free_space_on_disk`. To reproduce: add apitorrent as a server in
the app. Why it matters: it is a common Android app for qBittorrent. qBitControl (iPhone)
takes all of them as optional.

## Web: native `title=` tooltips left over

Found 2026-11-20. The browser's own tooltips are slow, look out of place and never show on
touch screens. Still there: `web/src/components/DetailPane.tsx` (the pop-out and close
buttons). Replace them with `components/Tip.tsx` or visible text.

## Desktop app: a release build without `tauri/custom-protocol` is a black window

Found 2026-11-14 1:30 PM PST (21:30Z). `cargo build --release -p apitorrent-desktop`
without `--features tauri/custom-protocol` builds an app whose window loads Vite's
`http://localhost:5173`; release builds' `on_navigation` (`is_app_url`,
`apps/desktop/src-tauri/src/lib.rs`) refuses it, so the window stays black
(`ERR_ABORTED` in WebView2's `Breadcrumbs`). With this machine's shared cargo
`build-dir`, such a build also replaces, through hard links, an exe another `--target-dir`
built with the feature. Why it matters: easy to ship or launch a dead app. To start:
an app feature that is on by default for release (Tauri's `custom-protocol` pattern), or a
build-time error when a release build has no frontend.

## Desktop app: API requests to a remote daemon hung once, then never again

Seen in the first GUI run of the desktop app (2026-11-09, about 11:48 AM–11:51 AM PST
(19:48–19:51Z)), Remote profile against `apitorrentd --tls-self-signed` on
`127.0.0.1:8798`. After one successful add, every `api_request` (GETs too) stayed
pending; the UI showed "Adding…" for minutes. The sync socket kept working (a torrent
added with curl appeared), and the daemon answered curl. `netstat` showed one connection
between the two in `FIN_WAIT_1` on each side, as if one end had stopped reading. A
restart of both cleared it; idle gaps of up to 130 s, POST-then-GET, deep links and
disconnect/connect didn't bring it back.

Why it matters: the app looks frozen. `apitorrent-client`'s `REQUEST_TIMEOUT` is 300 s,
so a stuck request sits for five minutes before any error. To start: run the GUI with
`APITORRENT_WEBVIEW_DEBUG_PORT=9333` (see `apps/desktop/src-tauri/src/lib.rs`) and
`RUST_LOG=reqwest=debug,hyper_util=debug`, and probe `api_request` in a loop; consider a
shorter timeout for UI calls either way.

## Space storage roots aren't storage roots for the desktop app

Found 2026-11-10 while adding share locators (branch `t3/365da07f`). `GET /api/v1/roots`
lists only the instance's download directory (`apitorrent-core/src/roots.rs`, built once in
`Core::start`). A space's own `settings.storage_roots` (`apitorrent-types/src/spaces.rs`)
get no `.apitorrent-root` marker, no root id and no share locators, so the desktop app
can't verify a path mapping for a torrent saved there and "Show in folder" stays
unavailable for it. Why it matters: with spaces that keep their downloads elsewhere, the
thin client can't open their files. A fix makes every space storage root a root (id and
marker when the space settings change, listed per the request's space).

## uTP links fail now and then in the engine tests on Windows

Seen 2026-12-07 about 9 PM PST (05:00Z) on the development machine, at `e2e10c7` and after
it alike. Eight runs of `cargo test -p apitorrent-engine --test loopback` at `e2e10c7`:
two failed, once `default_links_are_encrypted_utp` and once
`retries_in_plaintext_when_the_peer_refuses_encryption`. In other runs that day,
`ipv6_peers_connect_over_utp_and_tcp` and `required_encryption_refuses_plaintext_peers`
failed the same way, and twice in a row `--test wire`'s `a_holepunch_connect_dials_over_utp`
(no uTP connection within 10 s) and `an_unreachable_peer_is_asked_of_its_introducer`.
Run alone they pass, and CI passes. Each one waits on an outgoing uTP connection. Why it
matters: a flaky uTP connect looks like a regression, and may be a real one under load.

## Engine loopback tests time out under heavy load

Seen 2026-11-10 about 5:40 PM PST (01:40Z) while stress-testing the link tests: six
copies of `cargo test -p apitorrent-engine --test loopback` at once, at idle priority, on a
machine already at 100% CPU. In 18 suite runs, 6 failed: `hybrid_transfer` five times
("seeder check timed out", `tests/loopback.rs:92`, a 30 s limit on hashing the seed),
`v2_magnet_chunked_layers` once ("v2 seeder check timed out", line 1081, still
`Checking` with 0 of 640 pieces) and `disk_error_stops_the_torrent` once ("torrent never
reported the disk error", line 302).

Why it matters: the load was extreme, but CI runners are slow too, and wall-clock limits on
CPU-bound work (debug-build hashing) are the likely next flakes. To start: reproduce by
running several suites at once at idle priority, then decide whether those limits should
scale or wait on progress instead of time.

## Import: pieces shared by a wanted and a skipped file may be downloaded again

Found 2026-12-19 by reading the code, not reproduced. Import a torrent with a file skipped
in the other client, where a piece it has spans that file and a wanted one. The skipped file
starts out in the part store here, which has nothing in it yet, so that piece looks like it
would be dropped. Why it matters: up to two pieces per skipped file are fetched again, and a
torrent that was seeding there downloads a little here first.

## Port mapping through a VPN: no gateway to ask, and short leases

Found 2026-12-19 by reading the code, not reproduced. With torrents bound to an interface,
the port is mapped with NAT-PMP at that interface's gateway. A WireGuard route usually has no
gateway, while some VPN providers answer NAT-PMP at a fixed address inside the tunnel (often
10.2.0.1) and hand out a lease of 60 seconds and a port of their choosing. Why it matters: on
those VPNs no port is forwarded, so peers can't connect in. To start: a setting for the NAT-PMP
address, or try the interface's DNS server, and renew by the lease that was granted.

## UPnP port mapping isn't available while bound to an interface

Found 2026-12-19. `igd-next` opens its own HTTP connections, which can't be pinned to an
interface, so a bound session maps ports with NAT-PMP only. Why it matters: someone who binds
to one of two LAN interfaces, behind a router that only speaks UPnP, loses the mapping. To
start: a UPnP client whose connections come from `apitorrent-netif`.

## Running web seeds keep the earlier proxy

Found 2026-12-19 by reading the code, not reproduced. Web seeds that are already running keep
the proxy they started with after the proxy setting changes. Why it matters: requests still go
the old way until the torrent restarts. To start: restart web seeds in the engine when the
proxy changes, as a change of network interface does.

## Bound to an interface: the last ACK of an HTTP request over IPv6 may go out elsewhere

Found 2026-12-19. On Linux, a connection that the program closes first gets its last ACK over
IPv6 from the system, routed by the machine's default route and not the socket's pin. Peer
connections avoid it (`apitorrent_netif::Connection`); `reqwest` owns its sockets, so
trackers, web seeds, the blocklist, and plugin fetches don't. Why it matters: when the default
route isn't the VPN's, an empty packet shows a tracker's address to the ordinary network. To
start: a hyper connector that returns `Connection`, in place of `reqwest`'s own.

## The test for fast same-length adds can fail on a busy machine

Found 2026-12-19. `same_length_torrents_add_as_fast_as_distinct_ones`
(`crates/apitorrent-core/tests/add_many.rs`) failed once in a full `cargo test` on a machine
with a load of about 30: "same length 1.284801302s, distinct lengths 321.060255ms". Run alone
on the same machine it passed 6 of 6, at 0.9 to 2.8 times the distinct-length time; the limit
is 3 times plus 200 ms. To reproduce: run it while other work keeps every core busy. Why it
matters: a red run that says nothing about the change under test.

## The Deluge take-over test can fail in a full run

Found 2026-12-19. `deluge_take_over` (`crates/apitorrent-core/tests/lifecycle.rs:1404`) failed
once in a full `cargo test`: the second `TcpListener::bind(("127.0.0.1", port))` returned an
error. Run alone it passed 6 of 6. To reproduce: run the whole suite on a busy machine. Why it
matters: a red run that says nothing about the change under test.

## Unfinished files: an empty folder can stay after a kill (macOS)

`killed_on_the_way` in `crates/apitorrent-core/tests/unfinished.rs` failed once in CI on
macOS on 2026-12-19, in [run 50547636494](https://github.com/cinderblock/apitorrent/actions/runs/50547636494)
at `22fe02b`. It passed on the same commit on Linux and Windows, and on macOS on the runs
before it.

```
assertion `left == right` failed: 3 ms, other volume: false
  left: [".../unfinished/Show [8baa83f462dc]"]
 right: []
```

**Reproduce:** intermittent. `cargo test -p apitorrent-core --test unfinished killed_on_the_way`
on macOS, repeated; it failed on the round that kills the server after 3 ms.

**Why it matters:** the torrent's files all arrived in their final place, but its own
folder stayed in the folder for unfinished files after a server was killed on the way.
