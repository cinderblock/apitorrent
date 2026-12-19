# Issues

Problems found while working on something else. Each entry is enough to start a fix.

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

## Import: progress made in the other client before the take-over isn't picked up

*In progress: T3 thread "import-takeover-fixes" (branch `import-takeover-fixes`), 2026-12-19.*

Found 2026-12-18 by reading the code, not reproduced. Import an unfinished torrent from a
client that is still running, so it comes in paused and waits. Let the other client download
more of it, then take it over. The pieces recorded here are still those from the import.
Deluge imports do this too. Why it matters: what the other client downloaded in between may
be downloaded again.

## Import: "Move over" also starts torrents that were stopped in the other client

*In progress: T3 thread "import-takeover-fixes" (branch `import-takeover-fixes`), 2026-12-19.*

Found 2026-12-18. Importing with everything paused, then "Move N over" (or Settings →
Import → "Take over all"), starts every waiting torrent here, including ones that were
stopped in the other client. Importing with "Start the running ones here" keeps those
paused. To reproduce: import a client with a stopped, complete torrent, all paused, then
move them over: it seeds. Why it matters: a torrent someone stopped on purpose starts
announcing again. The take-over (`Core::take_over`) has worked this way since Deluge's.

## Deluge import: a magnet link without a `.torrent` file isn't listed

*In progress: T3 thread "import-takeover-fixes" (branch `import-takeover-fixes`), 2026-12-19.*

Found 2026-12-18 while testing import dates. A torrent that `torrents.state` lists with a
magnet link, but that has no `<id>.torrent` in `state/`, is missing from the preview and
the import, with no warning or skipped entry. With an empty `<id>.torrent` beside it, it
imports. To reproduce: copy `crates/apitorrent-deluge/tests/fixtures/magnet.state` to
`state/torrents.state` in an empty config directory and import it: the report is empty.
Why it matters: someone moving over could lose a waiting magnet without being told.
