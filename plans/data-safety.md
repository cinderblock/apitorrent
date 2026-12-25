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
  users with their password hashes and passkeys, automation rules, and the list of plugins with
  their settings. Tracker passkeys and the proxy's password are part of those, and the page says
  so.
- Everything else that is stored is in too, unless a reason below says otherwise (the user,
  2026-12-24): see "Everything is in a backup".
- Server admins only, and a read-only token can't download one.
- Restoring adds: torrents and spaces that aren't here. Those that are stay as they are.
  Settings are replaced only if asked. The network interfaces stay this server's, and those of
  spaces that are here stay theirs. A space that is created brings its own from the backup:
  while they aren't there, it sends nothing.
- If the backup keeps torrents to some interfaces, and here they could use any, the page says so
  and starts with "Add them all paused" checked.
- Torrents whose files are missing or have changed since come back paused.
- The schedule is off by default. Automatic backups replace the oldest of their own kind;
  backups made by hand stay.
- Backups open only on servers of the same version or newer.

### Backups: encryption, secrets, users, rules, and plugins

The user asked for these five on 2026-12-23 ("build them").

- **Encryption is optional.** The whole zip goes into a standard age file with a passphrase
  (scrypt), so `age -d` opens it too. Automatic backups use a passphrase saved on the server. If
  encryption is on and there is no passphrase, the backup fails; it is never made unencrypted
  instead. A lost passphrase can't be recovered.
- The saved passphrase is in no backup, encrypted or not, and the API never sends it back.
- **Users** are added only if "Add users" is ticked, after a recent sign-in. The page names each
  one, and who is a server admin. Users who are here stay as they are. Someone who was disabled
  stays disabled. An API token can't restore users.
- **Automation rules** come back turned off, with what they took and did.
- **Plugins** that aren't here are installed with their settings and data, and wait for approval.
  Settings of installed ones are replaced only if asked.
- **"Leave out passwords and tracker passkeys"** is off at first. Passkeys in tracker addresses become a
  placeholder, and those torrents come back paused until "Tracker passkeys" has the real one.
  Users and plugin settings are left out whole, since any plugin setting may be a secret, and so
  are SSL torrents' certificates. Restoring settings from such a backup keeps the passwords that
  are saved here. An automatic backup is never made this way, and one made this way by hand
  doesn't count for the schedule.
- A full backup has password hashes, so an admin's API token with full access can download them.
  The page says what is in a backup and suggests encrypting it.
- The format is version 2. Backups of version 1 still open.

### Everything is in a backup

The user, 2026-12-24: a backup includes everything unless there is a very good reason. This
replaces the earlier decision to leave out sessions and tokens.

- **In as well:** Usenet servers, saved filters, channels with the key that signs them,
  subscriptions, link and Usenet downloads, saved logins for download servers, library folders,
  which watch-folder files were handled, transfer totals and history, cross-seed results and
  searches, where reused files came from, the clean-up rules' log, and the plugins with their code,
  data, and schedule.
- **Access is in:** sessions, API tokens, paired devices, invitations, and file links. Only their
  hashes are stored, so only whoever has the real one can use it. Restoring them is a choice of its
  own, and needs a recent sign-in, as users do.
- **Options, off at first:** the trash list, and the sign-in log.
- **Also in, found on the way:** connected media servers with their tokens, how TVs know this server,
  its I2P address keys, the alternative-speed switch, and the library's dedupe totals. Restoring
  never replaces an identity that is here. A server makes its media identity only when it first
  needs one, so a new one can take over the backup's.
- **Out:** TLS keys (issued again), SSH keys for moves from other machines (made again), file moves and imports under way (the files may have changed
  since), and caches (blocklist, scanned library files, fingerprints, releases already seen).
- The trash list restores only entries whose files are in our own trash folders right now, since
  emptying the trash deletes what the list says.
- Downloads come back paused if their files aren't there. Plugins that weren't here come back
  switched off, until an admin approves them.
- A copy without passwords leaves out every new secret too.
- A test fails when a table is neither in backups nor listed with a reason.

### Sharing a format with "Import from another machine"

[That step](import-from-another-machine.md) starts from another client's own state, and copies
the files too. This backup's reader could serve it for a move between two apitorrent servers:
`backup::plan` already takes folders at other places, checks which files are there, and says
what it would do. What it lacks is copying files, and making the old server stop. Backups here
stay a way back for one server.

## Steps

1. [x] Trash
2. [x] Leftover files
3. [x] Export the `.torrent`
4. [x] Backup and restore
5. [x] Gemini review of the new UI text and docs, applied (2026-12-20); checks on Linux,
   Windows, and macOS; step 10 ticked
6. [x] A second Gemini review of the restore page's final text arrived after step 10 landed
   (2026-12-21) and was applied: what a restore replaces is said up front, one name for
   "Check folders", "will be replaced" instead of "change", what to do about missing files,
   and clearer errors in `plan.rs` and `restore.rs`. Kept "any more", which the codebase uses
   throughout.
7. [x] A third Gemini review, of that final text (2026-12-22), found flow problems, all fixed:
   "Add all torrents paused" now ticks itself again when "Check folders" brings in torrents
   that were kept to network interfaces (it was set only once, when the page opened, so they
   could start on any interface); the folders show, and apply, when only the settings are
   restored; errors show in the restore card instead of above it, off screen; a missing folder
   is a warning, not an error; no "Added 0 torrents." after a settings-only restore. Kept
   lower-case error fragments, which is how every `CoreError` message in the codebase reads.
8. [x] Encryption, backups without secrets, users, automation rules, and plugins (2026-12-23). A
   Gemini review of the text and the flow was applied: every secret in a backup is named, "tracker
   passkeys" and passkeys for signing in are told apart, "Back up now…" waits while encryption
   changes are unsaved, and plugins without settings aren't asked for. Instead of a second box for
   a new passphrase, it shows as it is typed.
9. [x] Everything else that is stored: see "Everything is in a backup". A test
   (`someone_decided_about_every_table`) fails when a table is added and nobody decided whether it
   belongs in a backup. The text went through a Gemini review: restoring access warns that what was
   revoked since works again, and the parts are grouped by what they are for.

## Findings

- Every new server made itself an identity for sharing media at startup, even with sharing off, so
  one from a backup was never used. It is made when first needed now.
- Counting of transfers begins at a whole second, so a server started in the same second as the
  backup looked older than it, and its totals weren't added. Whole seconds are compared now.
- Removing a torrent with its files also deleted files that another torrent uses (two torrents
  saving to one folder, as when seeding one release on two trackers). Only the same torrent in
  another space was looked at.
- A torrent two spaces share gets hard links in the second one's folder about a second after it is
  added (`place_secondaries`). A backup made before that is restored to a server that then makes
  them, as a restart would. That is new links where the space keeps its files; no file that is
  there changes. A test that compares the folders has to wait for the links first.
