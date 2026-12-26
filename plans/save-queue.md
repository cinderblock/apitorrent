# Desktop app: a queue for files being saved, that survives interruptions

Branch `save-downloads`. Follows [`browser-files.md`](browser-files.md), which added saving a
torrent's files to this computer.

## Goal

Asked 2026-12-21:

1. The list of files being saved swaps places all the time: keep it in the order they were
   started. Show it as a panel of the status bar instead of cards in the corner.
2. Queue: one at a time, or at most so many at once.
3. Changing spaces breaks a save, and it starts over in the new space.
4. A save goes on after the connection drops or the computer sleeps.

## Decisions

- **The app owns the saves, not the page** (`apps/desktop/src-tauri/src/saving.rs`). A page
  asks for one and gets an answer at once; every page hears about all of them by an event
  (`apitorrent://saves`), and asks for the list when it loads.
- **A save belongs to the connection (profile) it was started from**, by id. Remote ones go on
  while the app shows another server. Ones from a core in the app wait until it runs again.
- **An unfinished file has its final name** (the user, 2026-12-25), so that it can be watched while it
  downloads, and comes over several connections: see [`adaptive-transfers.md`](adaptive-transfers.md).
  A temporary name beside it (`.apitorrent-….part`) is a setting, and what a file gets that would
  replace another. The list is kept in `saves.json`, so a restart of the app (an update) goes on too.
- **Stopping a save ("Pause") keeps what was downloaded** (the user, 2026-12-25). It stays in the
  list, also after a restart, until the user resumes it or deletes the file, which is a button of
  its own. Saving the same file to the same place again resumes it. At first the
  only button was "Cancel", and it deleted the unfinished file.
- **Resuming** asks for the rest with `Range` and `If-Range`: when what the server has isn't the
  same any more, it sends the whole thing and the save starts over, never mixing the two.
- **What is tried again**: a lost connection, silence for 45 s, and answers that say "later"
  (408, 425, 429, 5xx). It waits 1 s, 2 s, 4 s… up to 30 s, for as long as it takes, and keeps
  its turn. Other refusals, and a disk that can't be written, end it with "Try again", which
  goes on from where it was.
- **How many at once**: 3 unless chosen (1, 2, 3, 5, or no limit), for the whole app. Lowering it
  puts the latest ones back in the queue, unless they would have to start over.
- **A zip can be resumed too.** Its `ETag` holds the time its files are dated with and a hash of
  what goes in it, so the server can make the same zip again without remembering anything. The
  checksums of what it already sent are kept in memory; after a restart they are read again.

## Progress

- [x] Server: zips in parts
- [x] Client and embedded server: `If-Range`
- [x] App: queue, retry, keep across restarts
- [x] Web: status bar panel, translations
- [x] Tests, README, API docs, `features.json`
- [x] Try it in the real app: space change, connection cut, restart

## Findings

- **Why it started over on a space change:** a space is another page load. That aborts the page's
  waiting `save_content` call, and Tauri takes an aborted call for a blocked protocol and sends
  it again another way (`scripts/ipc-protocol.js`, `customProtocolIpcFailed`). So any command
  that takes long can run twice when the page changes. Commands that start something must be
  short, and safe to get twice: a save has a number from the page, and a number counts once.
- **Why they swapped places:** each report of progress moved its save to the end of the list.
- **Tried in the real app** (2026-12-21, a hidden build with its own data folder, a daemon behind a
  proxy limited to 7 MiB/s): two files of 60 MiB and a zip of both kept their order and went on
  through a change of space, a cut connection, a change from two at once to one and to no limit,
  and the app being killed. All three were the same as on the server, byte for byte.
- A crash or a kill goes back to what was last made safe, up to 10 s before.
- Not tried: a computer that really sleeps. It comes down to a dead connection, which is noticed
  after 45 s of silence at most.
