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
- The default is to remove the old torrent and keep its files: nothing is deleted unless
  someone chooses it. *(mine)*
- Finding and fetching are two calls, so a version that is already here is linked without
  downloading anything or signing in to the tracker. *(mine)*

## Design

- `tracker-adapter` plugins may provide `findUpdate(query)` → `{ infoHash, name }` or `null`,
  and `fetchUpdate({ tracker, infoHash, name })` → `{ magnet }`, `{ torrent }` or `null`.
- The core asks about a torrent its adapter calls unregistered, that nothing supersedes and
  that `findPack` has no pack for, at most every six hours.
- The link is stored in `superseded` with `is_update = 1` (migration 20).
- `library.updatedVersions`: `keepSeeding`, `removeKeepFiles` (default), `removeDeleteFiles`.
  It acts only once the new version is complete and checked, in the same space. Files are
  kept if any other torrent uses one of the same paths.
- `library.retireSuperseded` still only governs packs.

## Progress

- [x] Plugin API, host and SDK
- [x] Core, migration, tests
- [x] Setting and detail pane
- [x] Docs
- [ ] Review of the new UI text and the README line
- [ ] Pushed, CI passed
- [ ] Proven on a real library

## Things not to do

- Don't guess: an adapter that isn't sure returns `null`, and the torrent is left alone.
