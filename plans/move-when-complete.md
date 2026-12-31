# Move when complete: per space, from now on, and from the other client's default

## Goal

Asked 2026-12-31. "Move when complete" should be able to match Deluge's: each space moves its torrents to its own folder at the moment they complete, and never pulls back files that finished earlier or were sorted by hand.

1. Each space can have its own setting and destination.
2. A default (server, space, or label) applies to torrents that complete from then on. Torrents that were already complete when it was turned on or changed, or were imported complete, stay put, and so do files someone moved after they completed. A move that was due and failed, or was cut short by a restart, is still tried again.
3. An import offers the client's own default into the space's settings, in the wizard and on the command line, through the path map.
4. Existing users who rely on finished torrents being swept up get an explicit way to do it.

Builds on [`file-order-and-move.md`](file-order-and-move.md) and [`client-imports.md`](client-imports.md).

## Decisions

- **Order: torrent → label (its group) → space → server.** A label says more about a torrent than its space does, as with Deluge's labels over its defaults.
- **`SpaceSettings.moveCompleted`**, null to follow the server's. Its destinations must be inside the space's storage roots, like its download folder.
- **What stays put is remembered per file** (`FileOptions::stay`, ranges of file indexes, stored with the entry). A wanted, complete file that isn't in there is due. So a crash between completing and moving loses nothing, and no list of pending moves is needed. Files get in there:
  - when the torrent completes and no setting moves them, or they are where the setting sends them;
  - at an import, when the client had the whole torrent, and at a take-over, when it completed there meanwhile;
  - when someone moves a finished torrent's files to another folder;
  - at the start, for torrents that completed while no setting moved them (all of them after an upgrade).
- **Choosing more files later** makes only those due: the ones that finished before stay where they are.
- **Files that were already there when a torrent was added** aren't moved by a default: nothing was downloaded, so nothing completed. (Deluge does the same.) Files that came from the content library do count as downloaded.
- **A torrent's own setting still moves its finished files at once.** It is a choice about this torrent, made now. One that an import brings applies like a default does: not to a torrent that was complete there.
- **An upgrade changes nothing by itself.** With a default on, the first start moves what the old version would have moved at that start, and from then on those stay. With it off, everything complete stays.
- **"Move finished files now"** is a box in the dialog that edits the selected torrents (`PATCH /torrents` with `moveFinished: true`), not a button beside the setting: a button there would take the files sorted by hand too, and a selection can be a label, a folder, or everything.
- **An import always puts the client's default in the space**, the default space too, never in the server's settings: other spaces would follow it. Off there means off here only where something here would move files; otherwise nothing changes.
- **Which clients have such a default:** Deluge (`move_completed`, `move_completed_path`), µTorrent and BitTorrent ("Move completed downloads to"), BiglyBT and Vuze ("Move completed files"). qBittorrent and Transmission have a folder for unfinished files instead: their torrents download there, then go to their save folder. That is apitorrent's folder for unfinished files, not a move when complete, and already unfinished torrents bring their final folder along. rTorrent does it in scripts.
- **One torrent in several spaces:** its files are the first space's, and that space's setting moves them, as before. The other spaces' copies stay in their save folders.

## Steps

- [x] Types, core rule, and what stays put
- [x] Import: settings, wizard, CLI, report
- [x] Bulk edit: move finished files now
- [x] Web UI: the space's setting, the bulk edit box, texts, every language
- [x] Tests, docs (`features.json`, README, architecture, openapi)
- [x] Review of the texts, checks, push

## Findings

- Before this, a space's settings had no place for it: `effective_move` read the torrent, its group, and `settings.move_completed`.
- A move from another machine doesn't take the client's folder: it is a path on that machine. The wizard doesn't offer it there, and the request is refused.
- An import that doesn't know a torrent's pieces marks its files as staying. The mark goes when the torrent turns out to be unfinished, so its files move once they complete.
- `Completed::Unknown` is also what an unfinished import without a date gets, so it doesn't say that a torrent is complete. The pieces decide.
- Moving a torrent to another folder leaves the files that move-when-complete already moved where they are (`moving_storage_leaves_completed_moves_in_place`), a decision from when they would have been moved back. See `ISSUES.md`.

## Things not to do

- Don't put pending moves in a list of their own: what is due follows from what is complete and doesn't stay.
- Don't take a setting's age against `completed_at`: a changed setting would drop the moves that failed.
