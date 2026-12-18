# Importers for more clients: qBittorrent, Transmission, rTorrent, µTorrent

## Goal

Asked 2026-12-15: "do we have full featured importers for clients other than deluge? can we
add it for popular clients?" Bring the onboarding import that Deluge has (preview, filters,
per-torrent options, settings, background job, safe take-over) to the other popular clients,
behind one seam with a backend per client.

## Environment

- Worktree `C:\Users\camer\.t3\worktrees\apitorrent\client-imports-40a34ff59f8aefd3`, branch
  `client-imports`, based on local master `7e073f1`.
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

## Steps

1. [x] Seam: neutral types, `clients` dispatch, migration, routes, CLI, web names.
2. [x] qBittorrent: reader (files and SQLite), settings, discovery, Web API take-over.
   - [ ] ← Drop another client's unfinished-file ending (`.!qB`, `.part`, `.!ut`) once a
     file is complete here.
3. [ ] Transmission: reader, settings, discovery, RPC take-over.
4. [ ] rTorrent: reader, discovery, SCGI take-over.
5. [ ] µTorrent/BitTorrent: reader, take-over only once it is closed.
6. [ ] Wizard: client choice, login fields, wording per client; public-facing review.
7. [ ] Interop against the real clients, in throwaway containers on the build host.
8. [ ] README, `docs/architecture.md`; merge to master; rebuild per `apitorrent-local-builds`.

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

### µTorrent/BitTorrent (closed source; layout from `rumanzo/bt2qbt` 465ade4)

- `resume.dat`: a dictionary from `.torrent` file name to `added_on`, `caption`, `path`,
  `prio` (a byte per file; newer versions two), `started`, `downloaded`, `uploaded`,
  `label`, `labels`, `trackers`, `targets` (renamed files). No official description.

## Progress

- [x] 2026-12-18: formats read, plan written.
- [x] 2026-12-18: the seam, with every Rust, web and plugin check passing.
- [x] 2026-12-18: qBittorrent, with every Rust, web and plugin check passing. Not yet tried
  against a real one (step 7), nor the process and lock checks on Windows.

## Open questions

(none yet)

## Things not to do

- Don't write to another client's files, or open its SQLite store for writing.
- Don't log a login, or put one in an error message or a job.
- Don't retry a refused qBittorrent login: it bans the address.
- Don't say what another client can't do, in copy, docs or commits.
