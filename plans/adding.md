# Adding and the queue

Step 5 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/adding`.

## Goal

Add from a `.torrent` URL, watch folders, force start, and trackers added to every new
torrent: in the core, the API, and the pages and dialogs the web UI already has.

## Decisions

### From a URL

- `AddSource::Url`. The server fetches it, through the proxy and the network interface in the
  settings, for anyone who may add torrents.
- **One guarded fetcher** (`apitorrent_tracker::guarded`) holds what the plugin host's `fetch`
  already did: public addresses only, each redirect checked, capped body. The plugin host
  (and so the rules' `fetch_torrent`) and the add use the same code.
- Addresses on the server or its network are refused for everyone. A plugin with a grant for
  that address is how a local indexer is reached.
- A redirect to a `magnet:` link is followed: indexers do that.
- `inspect` returns what the URL led to (`TorrentPreview.source`), and the dialog adds that,
  so a link that works once is fetched once.
- Plugins can't use it: they would reach hosts nobody granted them. They fetch with their own
  grants and add the bytes.
- Errors leave the URL out: it may hold a passkey.

### Force start

- A flag on the torrent, kept in the database: the queue always lets it run, and it takes a
  slot, as in libtorrent, so the others make room for it. It also starts a paused torrent.
- Pausing the torrent clears it; a plain start is a queued start. Seed limits still apply:
  they aren't the queue.

### Trackers for new torrents

- One list for the server, in tiers, put after the torrent's own. Torrents imported from
  another client keep their lists.
- Never on a private torrent. A magnet link doesn't say whether it is one, so it gets them
  only once its metadata is here.

### Watch folders

- In the settings (server admins), each with its space and add options.
- **Polled**, every 5 seconds: change notifications don't cross NFS or SMB. Each folder has a
  thread of its own for its I/O, so a hung network drive stops neither the others nor a
  shutdown.
- A file is read once its size and time were the same on two polls in a row. A `.torrent` that
  doesn't parse may still be arriving, so it fails only after a minute without a change.
- **What happens to a file**: added (or already here) → renamed to `name.torrent.added`,
  deleted, or left, as the folder says. Not a torrent → renamed to `name.torrent.failed`.
  Anything that may pass (a folder that can't be read, a full disk, a space that is gone) →
  the file stays, the settings page says why, and it is tried again.
- A file that has to stay (the folder is read-only, or set to leave files) is remembered in
  the database by path, size, and time, so it isn't added again. One that was renamed or
  deleted isn't: put back, it is added again.
- A watch folder can't be a folder torrents download to: a torrent could bring other
  `.torrent` files along and get them added.
- `.magnet` files (one link per line) work too, as in other clients.

## Steps

1. [x] Force start: core, API, web
2. [x] From a URL: the guarded fetcher, core, API, the dialog
3. [x] Trackers for new torrents
4. [x] Watch folders: core, API
5. [x] Watch folders: web
6. [x] Tell the two threads whose files this touched
7. [x] CI, deploy watched, clean up, tick step 5
8. [ ] Gemini review of the new UI text (out of quota until 2026-12-19 1:52 PM PST)

## Findings

- 2026-12-19: the add dialog thread's work is all on master. What is left in the shared
  checkout there is two lines (a space's icon and color). The queue thread's uncommitted work
  is tooltips in `App.tsx`; it will next hide queue moves in the toolbar and the menu.
- `import-biglybt`, `import-one-click`, and `plugin-blocklists` add no database migration.

- The add dialog dropped the answer about a file or link when another one changed state
  meanwhile (each change of the list ended the effect that waited for it), which left it at
  "Inspecting…". The answers now count for as long as the dialog is open.
- "Advanced options" in that dialog collapsed to a line once its content was taller than the
  window: a grid may squash an item with `overflow: hidden` to nothing. It is `clip` now.
- A browser run against a real daemon (2026-12-19) found that, and that "Downloading (forced)"
  was cut off in the list. The list now has an icon for it.
- `bun run i18n:extract` belongs after the last text change, not before it: CI failed on
  `e514650` because the forced start's tip came later (fixed in `bb47270`).
- Database migrations: 26 (`torrents.forced`) and 27 (`watched_files`).

## Things not to do

- Don't edit or push those three branches, or the shared checkout.
