# Make a pack

Branch `gaps/create-torrents` (the worktree of [`create-torrents.md`](create-torrents.md)).

## Goal

Ten episodes came out one by one; once the last is there, make one season pack torrent of
them, in one click from the torrent list. The files are hard-linked into a new folder, so the
pack takes no extra space and the single episodes keep seeding.

## Decisions

- **Asked for by the user** (2026-12-20): "Make a pack…" in the torrent right-click menu.
  No automatic prompt when a season is complete: file names don't say which episode is the
  last. That would need a TV database.
- **One episode is enough to start.** The server finds the others in the space: same show,
  season, resolution, kind of source, and release group. Of two releases of one episode it
  picks the finished one, then the PROPER or REPACK, then the newest. With several torrents
  selected, exactly those are used, episodes or not.
- **The dialog** lists the torrents with checkboxes, warns about missing episodes, and
  suggests a name. Trackers, private, and source come from the torrents when they agree;
  otherwise it asks which to use.
- **Files**: videos and subtitles, flat in the folder when that is unambiguous. Samples,
  `.nfo` files, and other extras are left out unless asked for. A torrent without video goes
  in whole.
- **Hard links**, or copy-on-write clones. Where neither works (another disk) the server
  answers `needs_copy`, and the dialog offers to copy.
- **Who**: whoever may add torrents to the space (its users). It reads only files of the
  space's own torrents. So this is its own job kind (`pack`), which users see; `create` jobs
  stay with server admins.
- **The rest is `core::create`**: hashing with progress and cancel, `.torrent`, magnet, and
  seeding in place. A cancelled or failed pack removes the links it made.
- **The singles** are marked as replaced by the pack when it has every file of theirs, as for
  a pack someone else made: the library's setting then decides whether they are retired once
  their tracker drops them.

## Steps

- [ ] Core: names, plan, linking, job
- [ ] API and access tests
- [ ] Web: menu, dialog, jobs tray
- [ ] Docs: features row, README, architecture
- [ ] Wording review by Gemini 4 Neon
- [ ] Checks, on master, CI green
- [ ] Deployed

## Findings

