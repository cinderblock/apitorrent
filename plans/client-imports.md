# Importers for more clients: qBittorrent, Transmission, rTorrent, µTorrent

## Goal

Asked 2026-12-15: "do we have full featured importers for clients other than deluge? can we
add it for popular clients?" Bring the onboarding import that Deluge has (preview, filters,
per-torrent options, settings, background job, safe take-over) to the other popular clients,
behind one seam with a backend per client.

## Environment

- Worktree `C:\Users\camer\.t3\worktrees\apitorrent\client-imports-40a34ff59f8aefd3`, branch
  `client-imports`, based on local master `92efacb`.
- Rust and web checks run on the build host (`rbuild`, default members only). Windows-specific
  code is also tested locally under compute-budget.
- Related plans: `plans/deluge-coexistence.md`, `plans/deluge-import-options.md`.

## Decisions (made by the agent; the user can overrule)

1. **Seam first**, with no behaviour change for Deluge. The neutral types (`ClientState`,
   `ClientTorrent`, `ClientSettings`, `ClientKind`) live in a new crate,
   `apitorrent-import`, with the file readers for the new clients. `apitorrent-deluge` keeps
   Deluge's reader and RPC and fills the same types. The core asks one place (`clients`) to
   load, discover, pause and recheck, by `ClientKind`.
2. **Order**: qBittorrent, Transmission, rTorrent/ruTorrent, µTorrent/BitTorrent.
3. **Routes**: `/import/{client}`, `/import/{client}/preview` and `/import/{client}/jobs`,
   so Deluge's stay where they were. What covers every client has no client in its path:
   `/import/found`, `/import/waiting`, `/import/take-over` (these moved from
   `/import/deluge/...`, with no alias). CLI: `apitorrentd import <client>`.
4. **One wizard**, with a choice of client. No new page.
5. **The `imported` table records the client** (new migration; existing rows are Deluge's).
6. **One owner at a time** holds for every client. "Not running" needs both no answer from
   the client and no process or lock showing it runs. Anything unclear counts as running,
   so the torrents come in paused and won't start here.
7. **Logins** are used for that one request, held in memory only, never stored or logged.
   A later start that needs one to ask the client refuses, and says to stop that client or
   take the torrents over again from the wizard.
8. Labels: apitorrent has one label per torrent. qBittorrent's category, Transmission's first
   label, ruTorrent's label (`custom1`) and µTorrent's `label` become it. More labels or tags
   are listed as not carried.
9. **qBittorrent running or not**: a held `lockfile` means running; on Unix one that is there
   and not held means not running. Not running releases nothing; only a config directory that
   is gone as well releases all.
10. **When its Web API can't be used**, its own saved state (it writes "stopped" at once) is
    accepted as evidence that the user stopped a torrent there.
11. If the Web API doesn't list a torrent its files have, a different qBittorrent is
    answering: that is an error, not a stop.
12. The API key goes only to the address its own settings give. An address the user types is
    used even when no local process is seen.
13. **Share limits**: the torrent's, else its category's, else the parents', else the global
    ones. A limit of 0 becomes one minute seeded. "Match all", super-seeding as an action and
    idle limits are listed as not carried.
14. **One take-over** for every client that can be asked (`apitorrent-import/src/remote.rs`:
    `Installation` and `Remote`; `apitorrent-core/src/clients/remote.rs` does the rest). A
    new client brings only where its files are and how to list, stop and ask about
    announces.
15. **Transmission's saved "paused"** counts only when its resume file is at least 7 minutes
    old: a stop is saved at once, but a start only within its 6-minute save interval.
16. **Transmission's RPC**: JSON-RPC 2.0 where it speaks it (RPC version 6, 4.1 on), else the
    older protocol.
17. **rTorrent's files never say a torrent is stopped.** It saves them all every 20 minutes,
    so a start can be missing from files that look new. While it runs, only its remote
    control counts. Files do say which torrents it has: it removes theirs at once.
18. **An rTorrent installation is its session folder.** Its `rtorrent.rc` is found from the
    process, the home folder, or the folders around the session, and read without running
    anything. `rtorrent.lock` naming a process that is gone on this machine is stale; naming
    another host (a container), it counts as running.
19. **rTorrent's remote control** is asked over SCGI (port or socket), or over HTTP at an
    address the user gives, with a login. Torrents are stopped and closed, as ruTorrent does.
20. **µTorrent and BitTorrent are two clients to the user** and one reader in the code: same
    files, different folder, program name and unfinished ending.
21. **They are never asked to stop a torrent.** Their torrents start here once they are
    closed. While one runs, each torrent on its list counts as running, whatever the list says,
    since it is saved only now and then.
22. **Seeding goals that need several things at once** are listed as not carried, like
    qBittorrent's "match all" (13).
23. **What a take-over starts here is what ran there when it happens**, queued torrents too.
    The client is asked before it is told to stop anything (its files are, when it isn't
    running), so a torrent stopped or started there after the import goes by that. The ones
    it is told to stop are recorded first (`imported.there`): a second try after a failed
    one finds them stopped, and that wasn't the user. One that can't be told (imported
    before this was recorded, and its client's folder is gone) stays stopped. Resuming one
    by hand always starts it. A torrent the client stopped for an error isn't running.
24. **What the client did since the import comes over at the take-over**, read after it
    confirmed the stop. Its saved state can be old, so it is trusted for the pieces it has,
    and the missing ones are hashed from disk when the client ran the torrent until then or
    wrote its files since. Complete torrents are never checked. One whose files can't be found
    keeps waiting, with the reason, in "Take over all"; resuming it by hand starts it.
    Run 2026-12-19 against the real clients in containers (qBittorrent 4.6.3, Transmission
    4.0.5, rTorrent 0.9.8, and Deluge 2.1.2): each was imported halfway, downloaded more, and
    was taken over. No piece was fetched twice, and what was stopped there stayed stopped.
25. **BiglyBT and Vuze are two clients to the user** and one reader in the code, like µTorrent
    and BitTorrent (20). Vuze 5.7.6's files are the same with fewer keys; only the folder, the
    settings file's name, and the program differ.
26. **BiglyBT's category becomes the label**, and its tags become tags.
27. **The BiglyBT Web Remote plugin** speaks Transmission's older RPC, so BiglyBT goes through
    the same `Installation` and `Remote` as Transmission. Without the plugin, or with it off,
    the torrents start here once BiglyBT is closed.
28. **BiglyBT's saved "stopped" counts for nothing while it runs**: its list is saved every 5
    minutes, so a torrent started since looks stopped there. Without the plugin it has to be
    closed, like µTorrent (17).
29. **Archived BiglyBT downloads** come over stopped. They are on its list, and stopped there.

## Steps

1. [x] Seam: neutral types, `clients` dispatch, migration, routes, CLI, web names.
2. [x] qBittorrent: reader (files and SQLite), settings, discovery, Web API take-over.
   - [x] Drop another client's unfinished-file ending (`.!qB`, `.part`, `.!ut`) once a
     file is complete here.
3. [x] Transmission: reader, settings, discovery, RPC take-over.
4. [x] rTorrent: reader, discovery, SCGI take-over.
5. [x] µTorrent/BitTorrent: reader, take-over only once it is closed.
6. [x] Wizard: client choice, login fields, wording per client.
7. [x] Interop against the real clients, in throwaway containers on the build host.
8. [x] Windows: importer tests, process detection, and the wizard in a headless browser.
9. [x] README, `docs/architecture.md`.
10. [x] Public-facing review of the new copy (Gemini 4 Neon, 2026-12-20). The action is
    "take over" everywhere, and a torrent stopped there "stays paused here".
    A second review, of the 2026-12-19 text, came back on 2026-12-23: what still applied is in.
11. [x] Merge `origin/master` into the branch (`94b02bc`, then up to `a112a8a`).
12. [x] Land on master, push, watch CI. The user, 2026-12-19: "you can push now", so it
    doesn't wait for 10.

## Next: make switching trivial and seamless

Asked 2026-12-19: the same import for the other popular clients as for Deluge, and "I want it
to be trivial and seamless to switch to this". The importers above are the first half. The
bar for the rest: someone picks the client they use, confirms, and everything carries on
where it was, with nothing lost, downloaded again, or started that they had stopped.

Known bugs in the way (details in `ISSUES.md`), first:

- [x] "Move over" starts torrents that were stopped in the other client.
- [x] Progress made in the other client between the import and the take-over isn't picked up.
- [x] A Deluge magnet without a `.torrent` file is left out without a word. µTorrent's
      entries without an id were too, and qBittorrent's old way of keeping a magnet link was
      listed as unreadable. Transmission's and rTorrent's magnets came over already.

Approved by the user 2026-12-19, in this order. The usual switch is on the same machine, with
the data already there, so that path comes first and copies nothing.

1. [x] **One-click import**: a client found on the server, brought over with the default
   choices, and the options one click away (`plans/one-click-import.md`).
2. [x] **BiglyBT and Vuze**. One reader does both (decision 25), and the take-over uses the
   Transmission code (decision 27). Tried against a real BiglyBT 4.2.0; Vuze only from its
   source and made-up files. On master at `af4037c`, with its copy reviewed (Gemini 4 Neon) and
   CI green on every job (https://github.com/cinderblock/apitorrent/actions/runs/50549568916).
3. [x] **Stretch: from another machine**, such as moving from one seedbox to another. Copy the
   client's state and its data directly between the machines, resumable and with a disk space
   check, then check the pieces, stop the torrent there, and start it here. Never fetch the
   data over BitTorrent unless the user chooses that.
   Design: `plans/import-from-another-machine.md`.

No importers for more closed-source clients (the user, 2026-12-19), so no Tixati.

## Findings: formats, from each client's own source (read 2026-12-18)

### qBittorrent (`qbittorrent/qBittorrent` 0d3d240)

- `BT_backup/<id>.fastresume` + `<id>.torrent` + `queue` (ids, one a line), in the *data*
  location: Linux `~/.local/share/qBittorrent` (legacy `~/.local/share/data/qBittorrent`),
  Windows `%LOCALAPPDATA%\qBittorrent`, macOS `~/Library/Application Support/qBittorrent`.
  Config is elsewhere (`~/.config/qBittorrent`, `%APPDATA%\qBittorrent`). With `--profile
  DIR`: `DIR/qBittorrent/{config,data}`. So an installation is two directories.
  (`base/profile_p.cpp`)
- Resume data is libtorrent's, plus `qBt-category`, `qBt-tags`, `qBt-name`, `qBt-savePath`,
  `qBt-downloadPath`, `qBt-ratioLimit` (an integer ×1000, or a string in old files; -2 is the
  global limit, -1 none), `qBt-seedingTimeLimit`, `qBt-inactiveSeedingTimeLimit` (minutes),
  `qBt-shareLimitAction`, `qBt-firstLastPiecePriority`. An empty `qBt-savePath` means
  automatic management. Files are at libtorrent's `save_path` either way.
  (`bencoderesumedatastorage.cpp`)
- Stopped = `paused` and not `auto_managed`. `paused` **and** `auto_managed` is only queued.
- Optional SQLite store: `torrents.db` in the data location, table `torrents`, WAL mode:
  `torrent_id`, `queue_position`, `stopped`, `libtorrent_resume_data`, `metadata`, … with
  `target_save_path` in place of `qBt-savePath` (`dbresumedatastorage.cpp`).
- With the file store, the `.torrent` has no trackers of its own: `store()` moves only
  `info`, `creation date`, `created by` and `comment` there. Trackers are in the resume data.
- Settings: `qBittorrent.conf` / `.ini` (QSettings INI), `[BitTorrent]` `Session\...`.
  Encryption: 0 enabled, 1 forced, else disabled. Categories: `config/categories.json`.
- Web API: `WebUI\Enabled`, `Port` 8080, `LocalHostAuth` (false lets loopback in without a
  login), `Username`, `Password_PBKDF2` (a hash), `APIKey`. Failed logins ban the address
  (`MaxAuthenticationFailCount` 5), so never retry a refused login.
- A running instance locks `config/lockfile` (QLockFile: pid, app name, host), beside
  `ipc-socket`.
- Settings moved from `Preferences/WebUI/*` to `WebUI/*`; `APIKey` (5.2+) is in plain text.
  Qt writes ports as `@Variant(\0\0\0\x85\xHH\xLL)`, not as a number.
- Global speed limits are in KiB/s. `MaxRatioAction` (numbers) came before
  `ShareLimitAction` (words). The seeding-time limit counts `finished_time`.
- `queue` holds only the unfinished torrents' ids.

### Transmission (`transmission/transmission` 4c99ee7)

- `torrents/*.torrent` (or `.magnet`), `resume/*.resume`, `settings.json`, `queue.json`
  (an array of .torrent file names), `lock` (empty, held locked while it runs).
- Key spellings changed: kebab-case up to 4.0, snake_case in newer versions. Read both by
  treating `-` as `_` (`api-compat.cc`).
- `progress.blocks` is a bitfield of 16 KiB **blocks** (`all`, `none` or raw), not pieces.
  `progress.pieces` is which pieces were *checked*, not which it has. Very old files have
  `bitfield` instead.
- `destination` is the final folder, `incomplete_dir` where an unfinished one may be.
- `files` holds renamed subpaths; `dnd` the skipped files; `priority` -1, 0 or 1.
- `ratio_mode`: 0 global, 1 its own, 2 unlimited. `speed_Bps` in bytes per second.
- Statuses: 0 stopped, 1 and 2 checking, 3 and 4 downloading, 5 and 6 seeding. RPC refusals:
  401 login, 403 whitelist or too many wrong logins, 409 session id, 421 host name.
- Locations: `~/.config/transmission`, `~/.config/transmission-daemon`,
  `/var/lib/transmission-daemon/.config/transmission-daemon` (Debian), `%LOCALAPPDATA%`,
  `~/Library/Application Support/Transmission`. macOS keeps settings in a plist.

### rTorrent (`rakshasa/rtorrent` b0f8045, `rakshasa/libtorrent` cd0a004)

- The session directory has `<HASH>.torrent`, `.torrent.rtorrent` and
  `.torrent.libtorrent_resume`; older versions keep `rtorrent` and `libtorrent_resume`
  inside the `.torrent`. `rtorrent.lock` names the host and pid.
- `rtorrent.directory` is the directory *base*: for a multi-file torrent it already includes
  the torrent's own folder.
- `state` 0 stopped, 1 started. `custom1` is ruTorrent's label (URL-encoded); `custom` holds
  `addtime` and `seedingtime` (the *time* it finished, not a duration).
- `bitfield`: an integer (all or none) or raw bytes. A file whose `mtime` is ~0, ~1 or ~2
  can't be trusted, and `uncertain_pieces` must be dropped.
- File priority: 0 off, 1 normal, 2 high. Extra trackers: `trackers.<url>.extra_tracker`.
- Control is SCGI (TCP or a Unix socket) with no login.
- `rtorrent.lock` holds `<hostname>:+<pid>`, and is stale when that process is gone. Also
  kept: `trackers.<url>.enabled`. File names are the id in capitals.

### µTorrent/BitTorrent (closed source)

No official description. Read from what three independent readers agree on
(`mikedld/bt-migrate`, `BiglySoftware/BiglyBT-plugin-migratetorrentapp`, `autobrr/qui`), with
`rumanzo/bt2qbt` 465ade4 and the 3.5.5 manual.

- `resume.dat`: a dictionary from `.torrent` file name (or magnet link) to the torrent's
  entry; `.fileguard` and `rec` are its own. Not saved at once: every `bt.save_resume_rate`.
- `have`: a bit per piece, **lowest bit first**; `hashed` the same, for those checked.
- `path` is the torrent's own folder, or its single file. `targets`: `[index, path]`, relative
  to that folder or absolute. `suffixes`: a bit per file that has `.!ut` (BitTorrent: `.!bt`).
- `prio`: 0 and 128 skipped, 1 to 7 low, 8 normal, 9 to 15 high; two bytes a file for v2 and
  hybrid torrents, the first of which counts. `order`: -1 once finished.
- `started`: 0 stopped, 1 forced, 2 started, 3 paused, else an error.
- Characters outside the basic plane are CESU-8 (two encoded surrogates).
- Skipped files' parts of shared pieces are in `~uTorrentPartFile_<size>.dat`, in the
  torrent's folder, `<size>` being the torrent's in uppercase hex. Read from what 3.6.0
  writes: a little-endian `u32` per piece (its slot + 1, or 0), then the slots, a piece long
  each. In a slot only the skipped files' bytes mean anything.
- **It marks finished files read-only.** Seen on 3.6.0. Opening them for writing fails with
  "Access is denied. (os error 5)", which used to stop the check and the seeding here. The
  engine now opens such a file for reading only, and clears the mark when a piece has to be
  written.
- Seeding goal (`seed_ratio` in thousandths, `seed_time` in seconds, `seed_num`; a torrent's
  own in `wanted_*` with `override_seedsettings`): reached when **all** are. It stops then
  only if `seed_prio_limitul_flag` is on with `seed_prio_limitul` 0; else it uploads slower.
- The program's own folder is its settings folder when `settings.dat` is there; else
  `%APPDATA%\uTorrent` or `\BitTorrent`.

### BiglyBT (`BiglySoftware/BiglyBT` 02c509b, read 2026-12-19) and Vuze (5.7.6.0)

Vuze was read in the `svn2github/vuze` mirror at 54aa4a3, `tags/RELEASE_5760`. Every key below
is the same there unless it says otherwise.

- **One folder.** Linux `~/.biglybt`, Windows `%APPDATA%\BiglyBT`, macOS `~/Library/Application
  Support/BiglyBT`. Vuze: `~/.azureus`, `Azureus`, and `Azureus`. The JVM property
  `-Dazureus.config.path=` (BiglyBT also `-Dbiglybt.config.path=`) names another.
- **Running** means `.azlock` there is locked (Java's `tryLock`: `fcntl` on Unix, and
  `LockFileEx` on Windows, which still lets others open the file but not read it). `.lock`
  says nothing. On Linux the process is `java … com.biglybt.ui.Main`
  (`org.gudy.azureus2.ui.swt.Main`), with the JVM's options before the class.
- Every file is bencoded, and has a `.bak` beside it for when it is cut short.
- **`downloads.config`**: `downloads`, a list with `torrent_hash`, `torrent`, `save_dir` and
  `save_file` (the torrent's folder or its only file), `maxdl` and `maxul` (bytes per second),
  `state` (0 waiting, 70 stopped, 75 queued), `forceStart`, `position` (complete and incomplete
  ones are counted apart), `downloaded`, `uploaded`, `secondsOnlySeeding`, `creationTime` (ms),
  `errorType` (one with an error is saved as stopped). `file_priorities_c` maps a priority to
  `0,3-7`: 0 is skipped, -1 normal, 1 and up high, -2 and below low. `pause_data` lists those
  *paused*: saved as stopped, and started again when the user resumes all.
- **Saved** every `Save Resume Interval` (5 minutes), and within seconds of a change of state.
- **`active/<HASH>.dat`** (capitals) is the `.torrent`, with its trackers as they are there now,
  plus `resume` → `data` → `resume data`: a byte per piece, 1 is done. `valid` 0 (it runs, or
  crashed) makes it check the *others* again; those done stay done. `attributes` has
  `category`, `flags` (0x200 a magnet link's stand-in, 0x2000 in order), `parameters`
  (`max.peers`, `max.uploads`, `sr.max` in thousandths, `stats.download.completed.time`),
  `moc.dir` (its own move when complete), and the two below.
- **`filelinks2`**: `<index>\n<from>\n<to>`, absolute paths. Every rename, move and unfinished
  ending (`.az!`, off by default) is one, so a file without a link is at its usual place, with
  `"` as `'` and, on Windows, `\/:?*<>|` as `_`.
- **`storetypes`**: L plain, C compact, R reordered, X both. Only L is the file as it is.
- **`tag.config`**: type `3` is the user's tags, by id: `n` name, `o` the torrents (base32 of
  the hash), `c` options (`fl.comp` move when complete, `rl.up`, `rl.down`).
- **Not in `downloads.config`**: magnet links still without metadata
  (`biglybt.config`, `MagnetPlugin.active.magnets`, with the link in `args`; not in Vuze), and
  archived downloads (`dlarchive.config`, `stubs`, whose `gm` is the entry as above and whose
  state is in `dlarchive/`).
- **`biglybt.config`** (`azureus.config`): only what was changed is there. Built-in plugins'
  settings are under `Plugin.<folder>.`: `Plugin.DHT.dht.enabled`,
  `Plugin.UPnP.upnp.enable`, `Plugin.UPnP.natpmp.enable` (off by default),
  `Plugin.azlocaltracker.Plugin.localtracker.enable`.
- **Seeding** at `Stop Ratio` (or `sr.max`) doesn't stop a torrent: it goes to the end of the
  queue. Pausing is the nearest there is here.
- A hybrid torrent is known by its v1 hash, or by its v2 one cut short when
  `azureus_private_properties` has `hybrid_hash_v2`.

**BiglyBT Web Remote** (`BiglySoftware/BiglyBT-plugin-xmwebui` e3daa90): optional; in
`plugins/xmwebui`. Transmission's older RPC at `/transmission/rpc` on port 9091.

- Settings under `Plugin.xmwebui.`: `Port`, `Bind IP`, `Protocol`, `User`, `Password`,
  `Password Enable` (it turns that on itself the first time, with a password nobody knows).
- Ids have to be in **capitals**. Others are ignored, so it answers with no torrents.
- `status` is 0 while a torrent is still stopping, and for one with an error. It adds
  `status.biglybt`, BiglyBT's own state: 70 is stopped.

## Findings: from the real clients (2026-12-18)

Tried in offline containers: qBittorrent 4.5.2, 4.6.3, and 5.1.4; Transmission 3.00, 4.0.5,
and 4.1.1; rTorrent 0.9.8 on three distributions. Each: a dry run, an import without its
login, one with it, then one after it was killed, and a daemon finding it by itself. All pass
after these fixes:

- `No CA certificates were loaded from the system`: a machine without CA certificates could
  not ask a client even over plain HTTP. Only HTTPS needs them now. The daemon itself still
  needs them, for its trackers, and refuses to start without.
- A command that only mentions a client (`apitorrentd import rtorrent`) was taken for that
  client running. Now it has to be the program, or what an interpreter runs.
- `~/.rtorrent.rc` was found only near the session folder. Now every home is searched.
- A Transmission torrent without saved state lost Transmission's seed limit.
- The importer didn't compile on Windows: `sysinfo` 0.40's `System::new()` returns a `Result`.
  The build host only builds for Linux, so **Windows code needs a local build**. When the system
  won't list its processes, the client counts as maybe running.
- A qBittorrent or Transmission torrent added stopped isn't checked by the client until it is
  told to, so it comes over with nothing checked. That is right.

### BiglyBT 4.2.0 with Web Remote 1.3.3 (2026-12-19)

In a container without a network, as the others were: a dry run, found by a daemon, imported
through the plugin, started by a daemon, without a login, with a wrong one and the right one,
killed, without the plugin, and closed. All pass after these:

- **Java goes by the account's home directory**, whatever `HOME` is, unless it is given
  `-Duser.home=`. Discovery does the same.
- **Tags, settings, and progress are saved some time after they change**, so an import within
  seconds of a change doesn't have it. The pieces are checked at the take-over (decision 24).
- **`Auto Adjust Transfer Defaults`** is on until someone sets a limit: it then picks the
  connections, peers for each torrent, and upload slots by the speed of the line, and saves them
  (400, 80, and 6 on a first run). Those count as defaults here.
- Web Remote's `torrent-rename-path` renames the download too: `displayname` and `save_file`.
- **Web Remote doesn't pass a stop on to a magnet link without its metadata**
  (`getDownloads(ids, false)` leaves them out with `hide_ln`), so BiglyBT goes on fetching it
  until it is closed. That one comes in paused, with the reason, and the others are taken over
  (`clients::until_closed`).
- Web Remote's `uploadLimit` is in bytes per second, and its `uploadLimited` isn't read from the
  request, so a limit set through it isn't kept.
- `Pairing Auto Auth` is on by default, and then a password is compared in capitals: it is meant
  for pairing codes. Setting a password in a config file needs it off.

## Findings: merging and Windows (2026-12-18)

- Master's migration 20 (`superseded.is_update`) was published first, so `imported.client`
  is a later one: **migration 22**, since `torrents.completed_at` then took 21. A database
  an unmerged build of this branch opened has them swapped: don't reuse one.
- Master's completed dates (`70b52a1`) come over from every client: libtorrent's
  `completed_time`, Transmission's `done_date`, rTorrent's `timestamp.finished` (or
  ruTorrent's `seedingtime`), µTorrent's `completed_on`.
- This branch held other threads' local commits, which reached `origin/master` rebased, so a
  plain merge conflicted with itself. Merging over a base that has those commits
  (`git merge-tree --merge-base=<commit>`) left only the real conflicts.
- The plugin SDK's generated `ClientKind.ts` was stale. Regenerate with `cargo test -p
  apitorrent-types -p apitorrent-plugin-api`.
- The wizard was run in a headless browser against a Windows daemon, with Transmission's real
  folder and a made-up µTorrent one, and a stand-in `uTorrent.exe`: nothing starts while it
  runs, and all start once it is closed.
- A Transmission rename made in its last 6 minutes isn't in its files yet, so that file
  comes over under its old name and is checked again.

## Progress

- [x] 2026-12-18: formats read, plan written.
- [x] 2026-12-18: the seam, with every Rust, web and plugin check passing.
- [x] 2026-12-18: qBittorrent, with every Rust, web and plugin check passing. Not yet tried
  against a real one (step 7), nor the process and lock checks on Windows.
- [x] 2026-12-18: unfinished-file endings, and file options that were lost on a restart
  after an import into a running daemon.
- [x] 2026-12-18: Transmission, tested against a fake of both its protocols. Not yet tried
  against a real one (step 7).
- [x] 2026-12-18: rTorrent, tested against a fake over SCGI (port and socket) and HTTP. Not yet
  tried against a real one (step 7).
- [x] 2026-12-18: µTorrent and BitTorrent, tested on files made to the layout above. No real
  `resume.dat` has been read yet.
- [x] 2026-12-18: real qBittorrent, Transmission, and rTorrent, as above.
- [x] 2026-12-18: merged with master at `0f0b330`: every Linux check (1,232 Rust, 245 web,
  plugins), the nine real-client runs, and on Windows 398 tests, clippy, and the wizard.
  Not run: macOS (CI does), and the desktop app's own build.
- [x] 2026-12-19: merged with master up to `a112a8a`: every Linux check (1,253 Rust, 257 web,
  plugins). Before its blocklist commit: the nine real-client runs, now with completion
  dates, and on Windows 403 tests and clippy.
- [x] 2026-12-19: on master at `e2c96e9`, after 1,275 Rust and 269 web tests. CI passed on
  every job, macOS included, at `20362c3`
  (https://github.com/cinderblock/apitorrent/actions/runs/50470455897), and the wizard
  passed again on Windows. Still untried: a real µTorrent or BitTorrent `resume.dat`.
- [x] 2026-12-20: a real µTorrent 3.6.0 (`plans/one-click-import.md`). BitTorrent is still
  untried.

## Open questions

None.

## Things not to do

- Don't write to another client's files, or open its SQLite store for writing.
- Don't log a login, or put one in an error message or a job.
- Don't retry a refused qBittorrent login: it bans the address.
- Don't say what another client can't do, in copy, docs or commits.
