# Create torrents

Step 8 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/create-torrents`.

## Goal

Make a torrent from a file or folder on the server, through the API and the web UI: v1, v2,
or hybrid; trackers in tiers; web seeds; private; source; comment; piece size, automatic by
default. Hashing runs in the background with progress and cancel. Then download the
`.torrent`, copy the magnet link, and seed in place, without copying the data.

## Decisions

- **Who**: server admins who also administer the space, on every route here. `GET /folders`
  has the same rule, so nobody can read or share what they couldn't already. Jobs of this kind
  are hidden from a space's other admins: they show file names and give out the `.torrent`.
- **Picking files**: `GET /folders?files=true` lists files too. Without it the answer is as
  before.
- **A background job** like an import (`apitorrent_core::jobs`): `POST
  /torrents/create/jobs`, then `GET /jobs/{id}`, `POST /jobs/{id}/cancel`, `GET
  /jobs/{id}/torrent`, `POST /jobs/{id}/seed`, and `DELETE /jobs/{id}` to forget it. One at a
  time per space. The `.torrent` is in memory with its job, so a restart forgets it.
- **Links inside the folder aren't followed**, and the result says so: one could lead to a file
  the admin never meant to share. A link that is picked itself is followed.
- **Nothing else is left out silently.** An unreadable file or folder, or a name that isn't
  Unicode, fails the job. A file that changes while it is read fails it too. apitorrent's own
  temporary files are never included.
- **Seeding in place** trusts the hashes just made when every file still has its size and
  time, so nothing is read twice. Files keep the names they have on disk (`file_paths`), even
  ones the naming policy would change. Such a torrent has its own "move when complete"
  setting, off: nothing moves it. The space's storage roots apply, checked before hashing.
- **UI**: a dialog, opened from the add dialog; the jobs tray shows it when it is closed. No
  new page. Finished ones stay in the tray until dismissed, also after a reload.
- **Desktop app**: its page can't download binary files, so a `save_torrent` command asks where
  to save and writes it.

## Steps

- [x] Core: hashing job, cancel, seeding in place
- [x] API routes, with access tests
- [x] Web: dialog, file picker, jobs tray
- [x] Desktop: save the `.torrent`
- [x] Docs: features row, README, architecture
- [x] Wording review by Gemini 4 Neon
- [ ] Checks, on master, CI green
- [ ] Deployed

## Findings

- The builder reads through `Box<dyn Read>`, so opening late, progress, and cancel need no
  change there: the reader does all three.

- v2 can't write "a folder holding one file": `v1 and v2 file lists disagree: `pack/a` (6
  bytes) vs `a` (6 bytes)`. A v2 or hybrid torrent of such a folder is made of the file itself,
  saved in the folder (`create::layout`).
- A space without storage roots may save, and so seed, from anywhere.
- Gemini's wording review: taken, but for the sentence case of server errors. Every other core
  error is a lowercase phrase.

## Things not to do

- `web/src/jobs.ts`, `Jobs.tsx`, and `JobProgress.tsx` also change on `import-one-click`. Keep
  edits there small.
