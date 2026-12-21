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
- **Stay unsupported (404)**: a download path per torrent, automatic management, adding peers,
  changing preferences, the log, RSS, search, and shutdown. (Trackers, download order, file
  priorities, and the server's speed limits came with 1.3.0; see below.)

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
- qBitController's main list needs fields of `server_state` that `sync/maindata` didn't send.
  Fixed in 1.3.0.
- `plugin-blocklists` (one commit, `83f850e`, not on master) already conflicts with master in
  the plugin API's and SDK's files. This step adds lines near the same places, so whoever
  brings it up to date resolves a few more of the same kind; the host needs no new op for
  torrents, only one for the speeds.

## Version 1.3.0: phone apps (step 16)

Every call of qBitController (`de915788`, 2026-12-09) and qBitControl (`6bc1903d`, 2026-08-23) was
checked against their source. qBitController 2.3.1's desktop build was run against a daemon (2026-12-21): it listed
torrents, showed every page of one, and paused it. That run found two wrong values, fixed here: the ETA of a finished
torrent was 0, and the creation date was 1000 times too small. Neither app was run on a phone. [`reach.md`](reach.md) has the progress.

- **New endpoints**: `torrents/pieceStates` (qBitController's torrent page doesn't open without it),
  `webseeds`, `export`, `filePrio`, `toggleSequentialDownload`, `toggleFirstLastPiecePrio`,
  `setSuperSeeding`, `addTrackers`, `editTracker`, `removeTrackers`, `sync/torrentPeers`,
  `transfer/downloadLimit`, `uploadLimit`, `setDownloadLimit`, `setUploadLimit`, and `banPeers`.
- **Real values** where they were fixed ones: `seq_dl`, `f_l_piece_prio`, `super_seeding`,
  `priority`, `reannounce`, `dht_nodes`, the session totals, and `trackers` in `sync/maindata`.
  A file at the normal priority showed as high, because 4 is normal here; now it is qBittorrent's 1.
- **Neutral values** where apitorrent measures no such thing (the user: never make a number up):
  what qBittorrent sends with nothing to report. `free_space_on_disk` is -1 when the disk can't be
  read, as in qBittorrent.
- **Refused with a reason (409)**: share limits that wait for all of them, super seeding as what
  happens at a limit, a folder for unfinished files per category, stopping a link at its metadata,
  and stopping after the check. Before, those were taken without effect.
- **Three new permissions**, so an admin approves the update and 1.2.0 runs until then:
  `torrents:trackers`, `speeds:limits`, `peers:ban`. They are separate because each says something
  an admin would want to know, and because `speeds:control` had been granted for the switch alone.
  `torrents:control` also covers choosing files and their order: nothing on disk changes, and
  whoever can add a torrent can already do as much.

## Things not to do

- Don't push or edit `plugin-blocklists`.
- Don't move or rename files other than through the core.
