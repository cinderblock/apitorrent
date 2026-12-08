# Issues

Problems found while working on something else. Each entry is enough to start a fix.

## A fast recheck never shows as checking in the API

Found 2026-12-07 by the client benchmarks. With a 512 MiB single-file torrent seeding
from a fast disk, `POST /api/v1/torrents/{id}/recheck` answers 204, and `GET
/api/v1/torrents` polled every few milliseconds keeps showing `seeding` at progress 1.0
throughout; the torrent's state never reads `checking`. The engine does recheck (damage
on disk is found). Reproduce: add a torrent whose data is in place, wait for seeding, POST
a recheck and poll the list. Why it matters: UIs, scripts and plugins can't tell that a
recheck ran or when it finished, and state changes in general can appear up to a second
late.

## uTP uploads to a libtorrent peer stall until the peer reconnects

Found 2026-12-07 by the client benchmarks (smoke seed cell on the build host: apitorrent seeding
4 × 256 MiB to qBittorrent 5.3.1 / libtorrent 2.1.3 and Transmission 4.1, encryption off,
P1 link). Transmission gets all 1 GiB in ~35 s; qBittorrent takes 130–270 s. qBittorrent
opens four uTP connections at once; within 5–15 s each stops carrying data and never
closes. About 65 s later qBittorrent opens new ones, which stall the same way.

On one stalled connection (router capture, 2026-12-07 9:30 PM PST): apitorrent sent
seq 49316–49350; qBittorrent's STATE packets (with selective-ack extension) acked
cumulatively up to 49350. apitorrent then resent seq 49316 at 0.5, 1, 2, 4, 8 and 16 s
and sent nothing newer. Its own `ack_nr` stayed at 28665 throughout, although
qBittorrent sent and resent a 13-byte data packet with seq 28666. No FIN or RESET either
way. qBittorrent seeding the same files to the same two leechers takes ~33 s.

Reproduce on the build host: `~/apitorrent-bench-debug-cell.sh 'smoke-seed/.*/apitorrent$' <label>`
(capture and decoded trace from the first run are in
`~/apitorrent-bench-debug/seed-apitorrent-cap/`). Why it matters: every uTP upload to
libtorrent peers (qBittorrent, Deluge) can sit idle for a minute at a time; the
benchmark's seeding and uTP cells will show it.

## Adding torrents one at a time takes about 38 ms each

Found 2026-12-07 by the client benchmarks (smoke `loaded-1k` cell on the build host, ext4 on
NVMe). Adding 1,000 small torrents (64 KiB each, data in place) one after another over the
API took 37.9 s: `POST /api/v1/torrents` followed by `PUT /api/v1/torrents/{id}/limits`,
about 38 ms per pair. The same loop adds the same 1,000 torrents to qBittorrent in 0.27 s,
and `GET /api/v1/torrents` with all 1,000 loaded answers in about 1 ms, so the time is in
the add path, not the client or auth. Timing the adds alone (limits set afterwards; smoke
pass 3, 2026-12-07 10:15 PM PST, busy host) gave 44.4 s for 1,000 adds with 6.4
CPU-seconds used, so each add spends most of its time waiting rather than computing.
Reproduce: `bench/bench.sh run smoke --only
'loaded-1k.*apitorrent'` and read `timings.add` in the run record. Why it matters: bulk
adds (imports, RSS, scripts adding hundreds) take minutes at 10k torrents.

## The peer port listens on IPv4 only by default

Found 2026-11-22. `apitorrentd --peer-listen` defaults to `0.0.0.0:0`
(`crates/apitorrentd/src/main.rs`), so TCP and uTP take connections over IPv4 only, while
the DHT binds both families. Reproduce: start the daemon with defaults and list its
listening sockets (`ss -ltnu` / `netstat -ano`): no IPv6 entry on the peer port. Why it
matters: IPv6 peers can't connect in, which hurts most where IPv4 sits behind a
carrier-grade NAT and IPv6 is the only way in; the status bar's reachability shows no IPv6
TCP or uTP line.

## qBittorrent plugin: recheck does nothing, no set location

Found 2026-11-20. `plugins/qbittorrent-api/src/index.ts` answers `torrents/recheck` with
`ok()` and has no `torrents/setLocation`; the README says recheck "succeeds without doing
anything". The daemon now has both (`POST /torrents/{id}/recheck`, and `PATCH /torrents`
with `savePath`), but the plugin API (`apitorrent-plugin-api`, `torrents:control`) has no
way to call them. Why it matters: Sonarr/Radarr and other qBittorrent clients can't
recheck or relocate. To start: expose recheck and move in the plugin API, then wire the
two endpoints and update the README's list of differences.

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
