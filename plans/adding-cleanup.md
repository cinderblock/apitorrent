# Adding and cleaning up

Step 11 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/adding-cleanup`.

## Goal

1. **Skip files by pattern** on every add: the dialog, a URL, a watch folder, the
   qBittorrent-compatible API, plugins, and rules.
2. **Add or strip the top folder** on add.
3. **Stop after idle seeding**, next to the ratio and seeding-time limits.
4. **Clean up by rules**: which torrents, and what to do with them.
5. **Saved filters** in the sidebar, per user, on the server.

Each part is its own commit on master, with its `docs/features.json` entry.

## Decisions

All of these are the agent's, inside the scope the user approved on 2026-12-20.

### Skipping files

- The setting is `skipFiles: { enabled, patterns }`. Patterns are the globs rules already use
  (`FileGlob`): without a `/` they match a file's name in any folder, with one the whole path.
- The matching happens only on the server. A preview says per file which pattern skips it, so the
  dialog never has its own idea of it.
- `AddTorrentRequest.skipFiles`: absent follows the setting, `false` leaves it out this time.
  Priorities given with a request are somebody's choice and win, unless `skipFiles: true` says to
  apply the patterns on top. Rules say so: their own file selection and the setting both count.
- A magnet applies the setting when its files are known, with the patterns as they are then.
- **Every file skipped:** the patterns still count (they may be there to keep something out), but
  the torrent is added stopped, so it doesn't pass for a finished one, and the list says why.
- Why a file was skipped is kept with the torrent, and the Files tab shows it.
- Imported torrents are left alone.

### Top folder

- `asIs` (default), `always`, or `never`, as a setting and per torrent. A folder that is added is
  named after the file without its ending.
- The result is an ordinary custom layout (`file_paths`), so moves, renames, the unfinished folder,
  and the content library use it as they use a renamed torrent's.
- **A clash** is a path another torrent uses, or a file on disk that isn't this torrent's data.
  With a clash the torrent keeps the layout it has itself, and says so.

### Idle seeding

- `SeedLimits.idleMinutes`, counted while it seeds and uploads nothing, kept across restarts, and
  reset by any upload. The first limit reached acts.

### Clean-up rules

- One more kind of rule in the automation that exists: `RuleSpec.cleanup`. Same table, page, pass,
  dry run, and routes.
- All conditions of a rule must hold; another rule is an "or". A rule without a condition is
  refused.
- New clean-up rules start switched off, whatever the request says. Removing files always means the
  trash.
- **Missing facts hold back**: a tracker that doesn't answer, free space that can't be read, a ratio
  or idle time that isn't known. Torrents that are moving, being checked, waiting in another client,
  or without metadata are never touched. Unfinished downloads only when the rule says so.
- Free space counts what is in the trash on that drive, or a rule would go on removing while
  nothing gets freed.
- A torrent is checked again right before it is acted on. A rule acts once per torrent until that
  torrent stops matching.
- Everything done is logged with the facts that decided it.

### Saved filters

- In `auth.db`, per user. No query syntax: the filters that exist, saved under a name.

## Steps

1. [ ] Skip files by pattern  ← current
2. [ ] Top folder
3. [ ] Idle seeding
4. [ ] Clean-up rules
5. [ ] Saved filters
6. [ ] Gemini review, local build, tick step 11

## Findings

- A torrent with every file skipped has `progress` 1 and would finish at once: hence "added stopped".

## Things not to do

- No second rule engine, no new page without the user's yes.
- Don't touch importers or Settings → Import: the "Import from another machine" thread has them.
- Never test on the seedbox's torrents.
