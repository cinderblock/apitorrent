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

- [x] Core: names, plan, linking, job
- [x] API and access tests
- [x] Web: menu, dialog, jobs tray
- [x] Docs: features row, README, architecture
- [x] Wording review by Gemini 4 Neon
- [x] Checks, on master, CI green (`a2e9c8e8`)
- [x] Deployed (2026-12-20)

## Findings

- Driven in a headless browser against the real server (2026-12-20): menu, a season with one
  episode missing and two trackers, the error for a folder that exists, a free selection, and
  a phone's width. The pack's files were the episodes' own (same inode), and all still seeded.
- `lay_out` keeps the order of each torrent's own files. Making the torrent sorts them.
- Not known: how many episodes a season has. Only gaps are seen, not a missing finale.
- Not done, by choice: offering the pack by itself when a season is complete.
