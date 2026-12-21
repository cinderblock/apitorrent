# The qBittorrent-compatible API, for real

Step 7 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/qbittorrent-layer`.

## Goal

`plugins/qbittorrent-api` does what it used to accept without effect: recheck, announce, set
location, renaming a torrent, its files, and its folders, and several tags. Alternative
speeds, force start, and the folder for unfinished files show up where qBittorrent's API has
a place for them. What isn't supported answers with an error, never with a false success.

Not in scope: anything else qBittorrent's API has, and testing against a real Sonarr or
Radarr (the user dropped it).

## The plugin asks to be approved again

Version 1.2.0 asks for two permissions 1.1.1 didn't have. It waits on the Plugins page until
an admin approves it, and **the old version keeps running meanwhile**, so nothing stops
working. Until then recheck and the rest still do nothing.

## Decisions

- **Permissions.** The line is what an admin would want to know before saying yes.
  - `torrents:control` (as before) also covers recheck, announce, force start, and the name
    a torrent is shown under. Nothing on disk changes.
  - `torrents:files` (new): move torrents' files within the download directory, and rename
    them.
  - `speeds:control` (new): turn the alternative speed limits on and off. They are the whole
    server's, not one space's or one torrent's.
- **Plugin API**: `torrents.recheck`, `announce`, `forceStart`, `setName`, `move`, and
  `rename`; `app.setAltSpeeds`; and `app.info()` has `speeds` and `unfinished`.
- **Moves and renames go through the core** (`move_storage`, `rename_path`), with its checks
  and its journal. A plugin names folders relative to the download directory, as for an add.
- **Errors**: 400 for a missing or unreadable parameter, 404 for an unknown endpoint or
  torrent, 409 with the reason when apitorrent refuses. As in qBittorrent, hashes it doesn't
  know are skipped in lists. One refusal doesn't keep the other torrents from it.
- **Reannounce**: a torrent that is queued, being checked, moving, or fetching metadata
  counts as done, because it announces when it starts. autobrr reannounces new torrents and
  gives up on any other answer than 200. When nothing announced, because all of them are
  paused or have no trackers, it is a 409.
- **Recheck** skips magnet links without their metadata, as qBittorrent does.
- **Force start off** puts a torrent back in the queue's hands, and starts a paused one, as
  qBittorrent does. So does resume.
- **Alternative speeds** can be switched only by a server admin's token (403 otherwise), as
  in apitorrent's own API. Anyone signed in can read them.
- **Tags** are the torrents' own (step 4). The plugin keeps only a list of tags clients used,
  because in qBittorrent a tag stays when its last torrent loses it. At its first start the new
  version puts the tags it kept (`torrent-tags:<id>`) on their torrents, then deletes them.
- **Stay unsupported (404)**: a download path per torrent, changing preferences, changing the
  server's speed limits, download order, trackers, RSS, search, and shutdown.

## Steps

- [x] Plugin API, core, host, SDK, test host, permission texts
- [x] Plugin: everything above, and moving the old tags
- [x] Conversations: Sonarr and autobrr extended; qBitController (Android) and qBitControl
  (iPhone) new
- [x] End to end in Rust, over the real core
- [x] Docs
- [x] Wording review by Gemini 4 Neon (2026-12-19). Not taken: "download folder" instead of
  "download directory" in the README and errors (the rest of the README says directory).
- [x] All checks green
- [x] On master (`0ffdb72`, `790dca5`), CI green (2026-12-19); step 7 ticked
- [x] Deployed 2026-12-19; version 1.2.0 approved and running there since 2026-12-20 4:39 PM PST

## Findings

- Checked against qBittorrent 4.6.7's source (`torrentscontroller.cpp`,
  `transfercontroller.cpp`, `appcontroller.cpp`, `abstractfilestorage.cpp`), and 5.1.2's for
  `setTags`.
- qBitControl sends everything that has parameters as a form post, reads included. Reads
  already take any method.
- qBitController's main list needs fields of `server_state` that `sync/maindata` doesn't send,
  so that app can't show the list yet. In `ISSUES.md`.
- `plugin-blocklists` (one commit, `83f850e`, not on master) already conflicts with master in
  the plugin API's and SDK's files. This step adds lines near the same places, so whoever
  brings it up to date resolves a few more of the same kind; the host needs no new op for
  torrents, only one for the speeds.

## Things not to do

- Don't push or edit `plugin-blocklists`.
- Don't move or rename files other than through the core.
