# Torrent updates: link a dropped torrent to its newer version

## Goal

Some trackers publish a new torrent for each version of a release and drop the old one. When
a tracker drops a torrent, find its newer version, add it if it isn't here yet, link old to
new, and then do what the user chose with the old one.

It extends pack switchover (`docs/architecture.md`, "Pack switchover"). A pack holds the old
torrent's files; an update usually shares none of them (a single archive per version), so it
can't be found by library matching and needs its own link.

## Decisions already made (don't re-ask)

- What happens to the old version is a setting. *(user, 2026-12-18)*
- Adapters for niche trackers stay out of this repo for now; the hook here is generic.
  *(user, 2026-12-18)*
- The default is to keep the old torrent, linked to the newer version. *(user, 2026-12-19)*
- Finding and fetching are two calls, so a version that is already here is linked without
  downloading anything or signing in to the tracker. *(mine)*

## Design

- `tracker-adapter` plugins may provide `findUpdate(query)` → `{ infoHash, name }` or `null`,
  and `fetchUpdate({ tracker, infoHash, name })` → `{ magnet }`, `{ torrent }` or `null`.
- The core asks about a torrent its adapter calls unregistered, that nothing supersedes and
  that `findPack` has no pack for, at most every six hours.
- The link is stored in `superseded` with `is_update = 1` (migration 20).
- `library.updatedVersions`: `keepSeeding` (default), `removeKeepFiles`, `removeDeleteFiles`.
  It acts only once the new version is complete and checked, in the same space. Files are
  kept if any other torrent uses one of the same paths.
- `library.retireSuperseded` still only governs packs.

## Findings

- The first plugin started on a machine that didn't build the binary failed with `could not
  create the isolate: No such file or directory (os error 2)`. `deno_core` 0.413's
  `extension!` no longer embeds the files in its `esm` list: it records their paths on the
  build machine and reads them when an isolate starts. Every release up to v0.3.0 is
  affected, and tests pass because they run next to the source. The runtime's files are now
  embedded by hand (`SOURCES` in `crates/apitorrent-plugins/src/ops.rs`), with a test.

## Progress

- [x] Plugin API, host and SDK
- [x] Core, migration, tests
- [x] Setting and detail pane
- [x] Docs
- [x] Review of the new UI text and the README line
- [x] Pushed, CI passed
- [x] Proven on a real library: 24 dropped torrents linked to 14 newer versions, 4 of them
  downloaded first, and all 24 replaced *(2026-12-19)*

## Things not to do

- Don't guess: an adapter that isn't sure returns `null`, and the torrent is left alone.
