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

## Downloads peak about 8 to 12 MiB higher since 2026-12-21

Found 2026-12-22 by the client benchmarks: S1 over TCP peaked at 32.8 MiB of anonymous memory at
`ff404207`, against 21.2 MiB at `aafc9163` (the day before). Still so on 2026-12-25: the median
peak of six downloads was 32 MiB. A server with no torrents starts at 17 to 24 MiB too, and since
`f7e8ca6c` gives about 8 MiB back, but only after two to three minutes. Trimming once, as soon as
the server listens, changed neither number: after a minute it still held about 21 MiB.
Reproduce: S1 over TCP in `bench/`, or start `apitorrentd` with no torrents and read `anon` from
its cgroup's `memory.stat` in the first two minutes; `git log aafc9163..ff404207 -- crates` has
the candidates. Why it matters: small servers.

0.6.5 (2026-12-29) is the same with four cores, 33.4 MiB. With one core it went up again, from 21.6
to 27.2 MiB (with encryption required, from 20.3 to 27.3 MiB). 0.6.10 (2027-01-01) is the same: 32.6
and 27.3 MiB.

## Downloads sometimes peak at 120 to 140 MiB in a container with a 512 MiB limit

Found 2027-01-01 by the client benchmarks (S1 with default settings and a 512 MiB memory limit, one
4 GiB file). With 0.6.10, anonymous memory peaked at 135, 138, and 140 MiB in three of five rounds,
and at 34 and 41 MiB in the other two. 0.6.5 did it in one round of five (134 MiB), and `ff404207` in
one or two (122 and 75 MiB). Without the limit, the same download peaks at 32 to 40 MiB. The download
is just as fast and nothing is killed. Reproduce: the `S1-mem512` cell in `bench/`. Why it matters:
small servers and containers.

## A torrent of 1,000 files takes a second longer to get going

Found 2026-12-22 by the client benchmarks (S3: 2 GiB in 1,000 files, four seeders). The time until
1% of the data has arrived was 0.61 s at `36e080af` (2026-12-16) and is 1.60 s in every round at
`ff404207` and at `aafc9163`; the whole download went from 20.1 to 21.3 s. Reproduce: the S3 cell
in `bench/`. Why it matters: rqbit and Deluge finish this test first. 0.6.5 still takes 1.60 s to get
going, and 21.1 s in all. 0.6.10 (2027-01-01) gets going in 0.61 s again in four of five
rounds, and in 1.60 s in the other, but still takes 21.1 s in all.

## Daemon: a Windows debug build overflows its stack at start

Found 2026-12-21 1:55 PM PST (21:55Z). `apitorrentd.exe` built on the build host with
`cargo xwin build -p apitorrentd --target x86_64-pc-windows-msvc` (debug), master at `ff404207`,
stops right after `listening addr=127.0.0.1:18742` with `thread 'main' (…) has overflowed its
stack`; `/health` never answers. To reproduce: start it with a new `--data-dir`, `--api
127.0.0.1:18742 --no-dht --no-lsd --no-utp --no-plugins --no-update-check
--insecure-no-auth-loopback`. A debug build from 2026-12-19 (MSVC, built on Windows) starts with
the same options. Why it matters: Windows debug builds can't be run for tests or interop checks.

## Daemon: it doesn't start on a network with no default route

Found 2026-12-23 2:10 AM PST (10:10Z), in a Docker network made with `--internal`. `apitorrentd`
logs `could not start error=I/O error: No such device (os error 19)` right after `DHT started`,
and exits, although the container has an address. To reproduce: `docker network create --internal x`,
and run the daemon in it; with `--no-lsd` it starts. Why it matters: a machine on a network without a
gateway, one with nothing but an I2P router or a LAN proxy to reach, or one that boots before its
network is up, has no daemon.

## Desktop app: a command that is still running when the page changes runs twice

Found 2026-12-21. Tauri takes a call that the page leaves behind (another space, a reload) for a
blocked protocol, and sends it again another way (`scripts/ipc-protocol.js` in the `tauri` crate,
the `customProtocolIpcFailed` part). Saving a torrent's files no longer minds (`is_new` in
`apps/desktop/src-tauri/src/save_queue.rs`), but any other command may run twice: `api_request`
with a slow POST, or `save_backup`, `save_log`, and `save_torrent`, which would ask where to
save a second time. To reproduce: start a slow one, and switch spaces before it ends. To start: a
number for each call from `web/src/desktop/bridge.ts` that the app takes only once.

## Web: native `title=` tooltips left over

Found 2026-11-20. The browser's own tooltips are slow, look out of place and never show on
touch screens. The toolbar, the theme picker, the update notice, and the server and space
switchers use the app's own since 2026-12-21. Still there, in `web/src`: `DetailPane`,
`MultiDetailPane`, `TorrentTable`, `TorrentWindow`, `Sidebar`, `ActiveFiltersBar`,
`AddTorrent`, `FilesTreeTab`, `ServerFolders`, `ConfirmRemove`, `ContextMenu` (all in
`components/`), `auth/LoginPage.tsx`, and `spaces/SpaceSwitcher.tsx` (descriptions). Many
of those show a cut-off name or path in full. To find them:
`grep -rn " title=" web/src --include=*.tsx`, leaving out component props. Use
`components/Tooltip.tsx` for a button's name, `components/Tip.tsx` for an explanation, or
visible text.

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

Seen 2026-12-07 about 9 PM PST (05:00Z) on the development machine, at `44ca7f5` and after
it alike. Eight runs of `cargo test -p apitorrent-engine --test loopback` at `44ca7f5`:
two failed, once `default_links_are_encrypted_utp` and once
`retries_in_plaintext_when_the_peer_refuses_encryption`. In other runs that day,
`ipv6_peers_connect_over_utp_and_tcp` and `required_encryption_refuses_plaintext_peers`
failed the same way, and twice in a row `--test wire`'s `a_holepunch_connect_dials_over_utp`
(no uTP connection within 10 s) and `an_unreachable_peer_is_asked_of_its_introducer`.
Run alone they pass, and CI passed. Each one waits on an outgoing uTP connection. On 2026-12-26 the
two `--test wire` tests also failed together in CI on Windows, at `64b96290`, which doesn't touch uTP:
[first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52047544528/attempts/1). On 2026-12-27
`default_links_are_encrypted_utp` failed there at `0c836a3c`, connected over TCP instead of uTP, and passed when
run again: [first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52180943509/attempts/1). Why it
matters: a flaky uTP connect looks like a regression, and may be a real one under load.

## uTP can stay off after the network changes, seen in a Windows test

Seen 2027-01-01 3:23 PM PST (23:23Z) in CI on Windows, at `0ce13caf`, which only changes benchmark
files and docs: `a_bound_session_stops_and_resumes_over_utp` failed at `tests/loopback.rs:1253`.
[First attempt](https://github.com/cinderblock/apitorrent/actions/runs/53212961716/attempts/1).
The test moves a session between one network and all of them, 20 times, on the same port. After one
move the session listened on TCP at `0.0.0.0:55835`, but had no uTP address (`left: []`,
`right: [0.0.0.0:55835]`). Other tests ran at the same time in the same process.

To reproduce: run `cargo test -p apitorrent-engine --test loopback` on Windows again and again; the
log line to look for is "uTP is off here: could not bind". Why it matters: `try_bind_peer_port` in
`session.rs` carries on without uTP when the UDP port can't be opened, so a user who switches
networks could be left on TCP only, with just a warning in the log.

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

## Windows: apitorrentd needs the Visual C++ runtime

Found 2026-12-19 on a clean Windows Server VM: `apitorrentd.exe` from a release and from
`cargo build` both end at once with exit code 0xC0000135 and no message, because
`vcruntime140.dll` and `vcruntime140_1.dll` aren't there. With the Visual C++
Redistributable installed, both run. Why it matters: on a new Windows machine the daemon
doesn't start and doesn't say why. The desktop installers weren't tried. See open question 2
in `plans/m8-plugins.md` (`+crt-static`).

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

## Import: a client's folder mounted from another machine counts as not running

Found 2026-12-20 by reading the code (`reach`, `crates/apitorrent-core/src/clients/remote.rs`),
not reproduced. Import from a config folder that is mounted (sshfs, NFS) or copied from another
machine, without giving the client's address. Whether it runs is judged by this machine's
processes, so it looks closed. Why it matters: torrents start here while the client there still
runs them, on the same files if those are mounted too.

## Two API tests can fail on a busy machine

Seen 2026-12-21 on the build host, in a full `cargo test` with other builds running:
`announcing_now_respects_the_trackers_minimum_interval` (`crates/apitorrent-server/tests/announce.rs`:
`announcing` was 1, not 0) and `requests_land_in_their_space` (`…/tests/spaces.rs`: `shared` was
false). Run alone right after, both passed 8 of 8. To reproduce: run the whole suite while other
work keeps the cores busy. Why it matters: a red run that says nothing about the change under test.

## Two reader tests fail when the CPU is very short

Seen 2026-12-26 9:25 PM PST (2026-12-27 05:25Z) on the build host, with six copies of
`cargo test -p apitorrent-engine --test readers` pinned to two cores: 4 of 6 runs failed.
`a_reader_fetches_no_more_than_it_says` failed in four ("prepared.clone().all(|i| have.get(i))") and
`a_dropped_reader_ends_its_priority` in three (nothing new arrived, or pieces near 137 still did).
Both sleep for a fixed time and then look at which pieces are here. On free cores they pass. Why it
matters: a red run that says nothing about the change under test.

## Web: some colored labels are a little too faint in the light theme

Seen 2026-12-23 4:30 AM PST (12:30Z) in a headless browser. Small text should have a contrast of at
least 4.5 to 1. On the Plugins page, the "Running" label (`--ok` on its own tint) has 4.27, and the
open "Settings" button (`--accent` on its tint) has 4.12. The dark theme is fine. To reproduce: open
the Plugins page in the light theme with a plugin running and its settings open. Why it matters:
hard to read for people with weak sight, and the same two color pairs may be used elsewhere.

## A cross-seeding test can find no match on a busy machine

Found 2026-12-26 in a full `cargo test --locked` on a busy Linux build host, at `a9b067a5`. `one_that_only_seemed_whole_is_never_started` failed once, at `state.matches[0]` (`crates/apitorrent-core/tests/cross_seed.rs:486`): the search was over, and the list of matches was empty. To reproduce: run that test in a loop while the machine compiles something. Why it matters: a red run that says nothing about the change under test, or a search that misses a match that is there.

## Desktop app: a test of stopped saves failed once on Windows

Found 2026-12-26 in the desktop job on Windows, [CI run 52076284273, first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52076284273/attempts/1), at `3b90b625`, which doesn't touch the desktop app. `a_stopped_one_leaves_its_turn_to_the_next` (`apps/desktop/src-tauri/src/save_queue/tests.rs:483`) expected save 1 to be queued and save 2 to be saving. For 10 seconds, save 1 was saving and save 2 was `Away`, which is the state for a server that can't be reached. To reproduce: run that test in a loop on Windows. Why it matters: a red run that says nothing about the change under test, or a save that loses its turn when a server goes away just as another save is stopped.

## A lock test missed one busy lock once on Linux

Found 2026-12-27 in the Rust job on Linux, [CI run 52090330644, first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52090330644/attempts/1), at `7a7989a1`, which only changes the version. `system::tests::a_held_lock_is_seen_among_busy_ones` (`crates/apitorrent-import/src/system.rs:976`) looks 3,000 times at a file that is locked the whole time, while four threads lock and unlock other files. One look didn't see the lock (`left: 1, right: 0`). The second attempt passed. To reproduce: run that test in a loop on Linux. Why it matters: a red run that says nothing about the change under test, or an import that now and then takes a running client for a stopped one.

## A film test over UDP can take too much over TCP on Windows

Found 2026-12-30 in the Rust job on Windows, [CI run 52819342741, first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52819342741/attempts/1), at `b871dd07`, which only updates dependencies. `a_film_comes_over_udp_when_that_is_faster` (`crates/apitorrent-server/tests/media_cache.rs:618`) allows 50 MB over TCP before everything comes over UDP, and 57,438,821 bytes came. The same tree had passed on the pull request, and the second attempt passed. To reproduce: run that test in a loop on Windows while other work keeps the cores busy. Why it matters: a red run that says nothing about the change under test, or a switch to UDP that comes too late.

## A Usenet test of lost connections can miss a part

Found 2026-12-31 in the Rust job on Linux, [CI run 52990108556, first attempt](https://github.com/cinderblock/apitorrent/actions/runs/52990108556/attempts/1), at `f9077354`, which only changes benchmark results. `download::tests::survives_lost_connections` (`crates/apitorrent-usenet/src/download.rs:922`) ended with `Incomplete("1 part is missing from all Usenet servers")` instead of `Complete`. To reproduce: run it many times with few cores; how often it fails isn't known. Why it matters: a red run that says nothing about the change under test.

## Moving a torrent elsewhere leaves the files that move-when-complete moved

Found 2026-12-31. A torrent whose files went to their folder for completed files keeps them there when it is moved to another folder, by "Edit settings… → Location" or `PATCH /torrents` with `savePath`: only its save folder changes, and nothing says so. Reproduce: turn on move when complete, let a torrent finish, then move it. Why it matters: people who sort finished torrents by hand in another client move them there a second time, and expect the same here. The test `moving_storage_leaves_completed_moves_in_place` has it as it is; it dates from when such files would have been moved back.
