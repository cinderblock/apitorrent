# Magnet links: one tracker session from fetch to torrent

2026-12-06: client identity was later removed (`plans/identity-plugin.md`). The identity
parts below no longer apply: the fetch and the torrent both announce with the session's
peer id and key, and a fetch that finishes after another entry started the torrent ends
its sessions silently.

## Goal

A tracker sees exactly one session per torrent per tracker, from the metadata fetch's first
announce through the torrent's own: one peer id, one `key`, one `started`, the same
`trackerid`, and `stopped` only when the torrent really goes away (or the fetch is
abandoned, or the magnet removed before metadata arrives). Fixes the ISSUES.md entry
"Magnet metadata fetch leaves a ghost peer on trackers". Pre-launch: trackers are about to
be asked to add apitorrent to their client lists.

## Environment

- Worktree `C:\Users\camer\.t3\worktrees\apitorrent\t3-magnet-one-tracker-s-a034a76f5df03edf`,
  branch `t3/magnet-one-tracker-session`, from origin/master `b054d28`.
- Parallel thread: "Hybrid torrents report the same bytes under both info hashes" edits
  `announce.rs`. Keep changes there minimal (listed below).

## Reference behaviour: libtorrent 2.0.10 (`src/torrent.cpp`)

- A magnet is one `torrent` object from the start; it announces while downloading metadata
  (`start()`: "we need to start announcing since we don't have any metadata").
- Peer id is set once, in the constructor: `m_peer_id(aux::generate_peer_id(settings()))`.
- `left` without metadata: `req.left = value_or(bytes_left(), 16*1024);` (line 3017).
- `set_metadata` touches no tracker state (no re-announce, no reset of `start_sent`), so the
  tracker session simply continues.

## Decisions

- The fetch resolves the identity once from the magnet's `tr=` hosts and runs a real
  `Announcer` (tiers as `torrent_file` builds them: one tracker per tier; lanes from the
  same hashes the torrent uses). Trackers follow their own interval (no more `started`
  every 10–60 s); the DHT keeps its fast retry while alone.
- `left` = 16 KiB until metadata, as libtorrent.
- The fetch hands its tracker state over as an opaque `metadata::TrackerSession` in
  `Fetched::trackers`; `AddTorrent::tracker_session` / `EntryParams::tracker_session` take
  it. Announces still under way at handoff are forwarded to the torrent actor.
- Dropping an unconsumed `TrackerSession` (fetch cancelled, magnet removed or paused,
  `metadata_arrived` bailing out) sends `stopped` under the fetch's identity.
- Identity rule change during a fetch: switch like a torrent does (`stopped` under the old
  identity, answered before the new `started`).
- The torrent adopts the session: identity and generation, announcer (lanes fitted to the
  torrent's hashes, tiers retargeted to the entry's trackers). If the entry starts paused
  (or queued), its trackers get `stopped`.
- Rare race, two spaces fetching the same magnet at once, the second joining the first's
  swarm: same identity (apitorrent's shared peer id) → the session is dropped without
  `stopped` (the tracker already knows that peer through the other entry); different
  identity → `stopped` under the fetch's identity.

## announce.rs changes (for the hybrid thread)

Rebased onto the hybrid fix (`8b2f71e`, lanes now have `reports` and the announcer a
`private` flag):

- `Announcer::fit_lanes(hashes, trackers, private, now, totals) -> Vec<Job>`: keep lanes
  whose hash stays (the first hash's lane reports), add missing ones, `stopped` for lanes
  dropped, set `private`, then `retarget` (which drops a private torrent's trackers from
  the v2 lane, with `stopped`).
- `tier()` finds the lane by `job.info_hash` rather than by index (lanes can be dropped).
- Unit tests `fitting_lanes_keeps_the_sessions_of_hashes_that_stay`,
  `fitting_lanes_to_a_private_torrent_keeps_v2_off_its_trackers`.
- The fetch builds its announcer with `private: false` (unknown before metadata). For a
  hybrid magnet (`btih` + `btmh`) to a private tracker without a passkey in the URL, the
  v2 lane may announce during the fetch and is stopped at handoff; stats are 0 throughout.

## Steps

1. [x] Plan (this file).
2. [x] `announce.rs`: `fit_lanes`, lane lookup by hash, tests.
3. [x] `metadata.rs`: `TrackerSession`, Announcer-driven announces, identity refresh,
       stop on drop.
4. [x] `torrent.rs`: adopt the session (new actor and `AddEntry`), forward late answers,
       shared announce request builder.
5. [x] core `lib.rs`: pass the session through `metadata_arrived` → `spawn_entry`.
6. [x] Tests: fake tracker recording announces across fetch → torrent, and abandon before
       metadata.
7. [x] Repo checks on the build host (again after the rebase): fmt, `cargo clippy --all-targets --locked -D warnings`,
       `cargo test --locked` all pass. ISSUES.md entry removed in the fix commit.
8. [x] On the user's yes, pushed `4280616` to master (2026-12-06 10:34 PM PST). CI green
       after re-running the Windows job: `apitorrent-plugins` host tests
       `schedules_events_and_roles` and `one_plugin_cannot_see_another_plugins_kv` timed out
       ("probe of bob failed: Timeout") on the first run, unrelated to this change, and
       passed on the re-run. Desktop app rebuilt at `4280616` and started (it wasn't
       running); old exe kept as `apitorrent-desktop.exe.bak-20261206-2310`. Parent thread
       told.

## Findings / gotchas

- The fetch used to collect `Fetched::peers` before `close_all()`; moving that after it
  emptied the list, and core's `magnet_link_end_to_end` (peers only from `x.pe`) never
  downloaded: "never finished: ... peers: 0". Collect peers first.
- `Announcer::tier()` looked lanes up by index; `fit_lanes` can drop or reorder lanes, so
  it now finds the lane by `job.info_hash`.
- Old fetch behaviour, for the record: `started` to every tracker every 10 s while alone
  and every 60 s otherwise. Now trackers follow their interval (min 60 s); only the DHT
  keeps the 10 s retry.
- Tests: `crates/apitorrent-engine/tests/magnet_trackers.rs` (recording tracker with a
  `tracker id`; Deluge identity so the peer id is per torrent): fetch → torrent →
  completed → shutdown is exactly `started, completed, stopped` with one peer id and key;
  starting paused is `started, stopped`; dropping a fetch is `started, stopped`, with no
  re-announce in 12 s. Unit test `fitting_lanes_keeps_the_sessions_of_hashes_that_stay`.
- Docs: `docs/architecture.md` Client identity section, module docs in `metadata.rs`.

## Things not to do

- Don't touch the hybrid lane stats logic in `announce.rs`.
