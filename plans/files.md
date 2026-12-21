# Files: unfinished folder, renaming, and a free-space floor

Step 6 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/files`. How moves worked before
this is in [`file-order-and-move.md`](file-order-and-move.md).

## Goal

1. A folder for unfinished files, an ending for them, or both. Files reach their final place
   even if the server stops halfway, on the same drive or another one.
2. Rename a torrent, its files, and its folders, while it keeps seeding.
3. A free-space floor: downloads wait while a disk is nearly full, and go on when there is
   room. Seeding goes on.

All three are off until someone sets them, and existing torrents stay where they are.

## Decisions

### Where a file is

- A file's **home** is where it belongs: `save path / its path`, or where it was moved when it
  completed, or (unfinished) in the torrent's own folder under the unfinished folder.
- A **stray** is a file that is still at an old place because a move was cut short. The torrent
  runs from there, and the mover brings it home while it runs.

### Moves survive a stop

- Every move is written to a journal in the database first (`file_moves`, flushed to disk):
  which files, from where, to where, and what the torrent's record says once they are there.
  The record and the journal's end are one transaction.
- On the next start, before the torrent runs, each file in the journal is looked for. At its
  new place: done. At its old place: it becomes a stray. Nothing is copied before the torrents
  start.
- Both places hold a file: the copy was finished and the original not deleted yet, or someone
  else put a file there. Ours has the size and time the original had, and the same bytes in 64
  blocks spread over it (reading all of it would hold up the start): then the original goes.
  Otherwise ours stays at its old place, and the other file isn't touched.
- The new place has a file and the old one has none: it is ours if it is the same file on disk
  (volume and index), or has the same size and time. Otherwise it is left alone.
- A move never replaces a file: the rename itself refuses (`RENAME_NOREPLACE`, and its
  equivalents on Windows and macOS), not a check before it.
- Across drives: copy to `<name>.apitorrent-moving`, flush, rename, then delete the original.
  Peers are served from the original while it is copied, and what is written to it meanwhile
  is copied again at the end. Stopping the server stops the copy.
- A server stopped while it moves a torrent to another save path goes on with it at the next
  start, instead of moving everything back first.

### Unfinished files

- One server setting (admins): a folder, and whether unfinished files get an ending. Both apply
  to torrents added from then on, never to ones already here or imported from another client.
- Each torrent gets a folder of its own there, `<name> [<start of its id>]`: two torrents bound
  for different places may hold a file of the same name.
- The ending is `.part`. A torrent with a file that really ends so gets a longer one, so no
  real name is ever cut.
- A file that is already at its final place when the torrent is added (to seed it again, or
  from the content library) stays there.
- A file loses the ending once it is complete. Files leave the unfinished folder together, once
  every wanted file is complete, as in other clients. One with a move-when-complete destination
  goes straight there.
- Each file's place in the folder is stored by itself, beside those of files that moved and
  strays. So a later change of the setting moves nothing.
- A torrent is finished once its files are at their final place, so a program that runs then
  finds them. A file that can't get there shows why and doesn't hold that up.
- A watch folder can't be in the unfinished folder: a torrent that downloads there could bring
  others along and get them added.

### Renaming

- The name in the list is the torrent's own setting; it changes nothing on disk.
- Files and folders are renamed by path, so a rename can also put a file in another folder of
  the same torrent. A folder rename moves this torrent's files only, one by one; files that
  aren't its own stay, with the old folder.
- Refused, with the reason: a name that isn't allowed on Windows (on any server, since folders
  are shared), leads out of the download folder, or is taken: by this torrent, by another one
  (ignoring case), or by anything on disk.
- A torrent another client still has can't have its files renamed until it is taken over.
- All of a rename happens or none of it: when one file can't get its name, the others get their
  old ones back.
- Move-when-complete rules, and the file order by name, go by the torrent's own names. So a
  rename never moves a file, and nothing changes for torrents imported with renamed files.
- `TorrentSummary.root` is what the files are in on disk when the torrent's shown name is
  another. Opening a folder, `contentPath` in the qBittorrent API, and the new variable
  `APITORRENT_TORRENT_PATH` for programs use it.
- The web piece is `web/src/components/RenameEditor.tsx`: it takes a torrent's id and a path,
  asks the server itself, and calls `onDone`. `nameOnly` leaves out the folders above, for a
  tree. `renameModel.ts` has the path helpers.

### Free-space floor

- One server setting, in bytes; 0 is off. It counts for every disk unfinished files are written
  to. The disks are asked every 2 seconds, on a thread of their own, so a network drive that
  hangs holds up nothing.
- Below the floor, the torrents writing there ask for no more data. They stay connected and keep
  uploading what they have. They go on once there is the floor plus 5% (64 MiB to 1 GiB).
- **The floor beats force start.** Force start means "don't wait in the queue", not "fill the
  disk": a full disk also stops the database and everyone else. A forced torrent keeps its
  place and goes on by itself when there is room. To download anyway, lower the floor.
- In the queue, downloads waiting for space come after those that can go on, so they don't hold
  up other disks. Forced ones keep their slot.
- A move to another disk is also refused when it would go below the floor, and tried again. A
  move of a whole torrent that someone asked for is refused with the reason, not tried again.
- What was asked for before the floor was reached still arrives: 3 seconds' worth at most.

## Steps

1. [x] Moves that never replace a file, and the journal (`engine/src/moves.rs`,
   `core/src/journal.rs`; `core/tests/file_moves.rs` kills a server while it moves)
2. [x] Renaming: core, API (`core/src/rename.rs`; `core/tests/rename.rs` kills a server while it
   renames)
3. [x] Renaming: web, as a piece the file tree can use
4. [x] Unfinished files: core, API, web (`core/src/unfinished.rs`; `core/tests/unfinished.rs`
   kills a server while the files leave the folder)
5. [x] Free-space floor: engine, core, API, web (`core/src/disk_floor.rs`,
   `core/tests/disk_floor.rs`)
6. [x] Tell "Torrent Multi-Select Panel, File Tree" about the rename piece
7. [x] CI, deploy watched, clean up, tick step 6
8. [x] Gemini review of the new UI text

## Findings

- 2026-12-19: no branch that waits to be merged adds a migration; the next one is 28.
- `rename` on Linux replaces what is at the destination, and the moves before this only looked
  first. Renaming one hard link over another of the same file does nothing and says it worked.
- The database runs with `synchronous = NORMAL`, so a commit may be lost in a power cut. The
  journal needs its own flush.
- Moving a torrent to another save path (`move_storage`) wasn't safe against a stop halfway
  either: the files moved one by one, and the record only at the end.

- Windows takes a hard link to a file for the file itself: renaming one over the other works
  and leaves one name, even without `MOVEFILE_REPLACE_EXISTING`. So the rename looks first.

- macOS clones a file in one step (APFS), so a copy there can't be stopped or cut short halfway.
  Tests of copying turn cloning off.
- A torrent's name was used as its folder's path in the web UI ("Show in folder"), so giving it
  another name needed `root` in the summary.

- After a rename cut short before its first file, all files are at their old names while the
  record has the new ones. A test that only looked for "one of the two folders" read them while
  they were being brought over (failed once on Windows, 2026-12-19).
- A file's new name belongs in its journal record. Without it, a file that still had the ending
  arrives under its own name while the layout keeps the ending, and reads as missing.

- Removing empty folders stopped at the first one that was already gone. So a stop between the
  inner and the outer folder left the torrent's own folder in the unfinished folder, empty
  (`killed_on_the_way`, once, on macOS in CI, 2026-12-19).
- A move's record closes, and empty folders go, a moment after the last file is at its new
  place. Stopping didn't wait for that (`file_moves` failed once on macOS in CI, 2026-12-19).
  Where a server starts again in the same process, as the desktop app can, work left over from
  the old one could even close the new one's record: a file that had moved then read as missing
  and was downloaded again. Stopping now waits for open records, and begins no more.
- Found on the way, older than this step: two refreshes of the torrent list at once could end
  in the wrong order, and the older state stayed until the torrent changed again. Reading the
  torrents and showing them is one step now (`Inner::showing`).
- A peer is asked for up to 3 seconds' worth of data ahead. A test of the floor with a small
  torrent finished anyway, since all of it had been asked for already.
- The free-space check asks one folder per disk use, not one per torrent: torrents in the
  unfinished folder count under the folder they share.
- A commit can be tried on all three systems before it goes to master: push it to a branch and
  `gh workflow run ci.yml --ref <branch>`.

## Things not to do

- Don't test on real downloads: temporary folders only.
- Don't edit or push `import-biglybt`, `import-one-click`, or `plugin-blocklists`.
