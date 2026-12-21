# Keeping data safe: trash, leftover files, backups, export

Step 10 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/safety`.

## Goal

1. Files can go to a trash instead of being deleted for good.
2. Find files on the server that no torrent uses, and move the ones someone picks to the trash.
3. Back up a server's torrents to one file, and bring them back from it.
4. Export the `.torrent` of any torrent, one or many.

## Rules

- Nothing ever falls back from the trash to deleting for good. If the trash can't be used, the
  torrent and its files stay, and the reason is shown.
- A file another torrent uses is never deleted or moved to the trash.
- Restoring a backup never touches files, and never takes a torrent or a space away.
- No new page: Settings, the remove dialog, and the torrent menu.
- Never test on the seedbox's real data.

## Decisions (made by the agent; the user can overrule)

### Trash

- **On a server, it is a folder of our own**, `.apitorrent-trash`, at the top of the storage
  folder the files are in. Moving there is a rename and nothing else. Where part of a storage
  folder is another drive, the trash goes on that drive: the highest folder above the file that
  is on the same one.
- **In the desktop app on Windows and macOS it is the system's own trash.** The app hands it to
  the core (`SystemTrash`); the daemon never has it, since nobody would ever empty it there.
- Each removal is one item: a folder with the date and a random part, holding the files under the
  paths they had. The database has what was where. Emptying deletes the files it lists there and
  nothing else.
- Written down before anything moves. A server that stops halfway puts the files back at the next
  start, before the torrents run, so the torrent is simply still there.
- An item can be put back. That brings the files back, not the torrent; add it again and it finds
  them.
- **Off by default**, as removal always worked: with it on, `deleteFiles` from Sonarr and the like
  frees no space until the trash is emptied. The setting decides for everything that doesn't say:
  plugins, the qBittorrent-compatible API, and updated versions. The dialog always offers both.
- Items expire after 30 days unless set otherwise; 0 keeps them until someone empties the trash.
- Held copies of deselected files, and the part store, go as before on any removal.

### Leftover files

- Only files under the storage folders. Links aren't followed.
- Files that changed in the last hour are left out, and so is anything another torrent client on
  the machine has. If a client that was imported from can't be read, the look fails.
- Listed only; whatever is picked is checked again before it moves, and only ever goes to the
  trash.

### Backups

- In: torrents (`.torrent` data, resume state, labels, tags, limits, trackers), spaces, settings,
  and automation rules. Tracker passkeys and the proxy's password are part of those.
- Not in: users, passwords, passkeys, sessions, API tokens, TLS keys, and plugins. A restored
  backup must not bring back a user or a token that was taken away.

## Steps

1. [x] Trash
2. [x] Leftover files
3. [x] Export the `.torrent`
4. [ ] Backup and restore
5. [ ] Gemini review of the new UI text, CI, local build, clean up, tick step 10

## Findings

- Removing a torrent with its files also deleted files that another torrent uses (two torrents
  saving to one folder, as when seeding one release on two trackers). Only the same torrent in
  another space was looked at.
