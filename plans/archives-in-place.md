# Archives, read in place

Follows step 15 ([`search-and-unpack.md`](search-and-unpack.md)). Branch `archives-in-place`.

## Goal

The files in a torrent's archives are used as if they were files of the torrent, and nothing is
stored twice.

1. The Files tab expands an archive by itself, as soon as its list of files is here, long before
   the archive is.
2. Those files can be downloaded, played, and linked to, also when the archive has a password.
3. A link to a whole folder or torrent opens as a page that lists what is finished, for browsers
   and programs such as `wget` and `rclone`. Archives are folders there.
4. Where the format allows it, one file of an archive is downloaded without the rest.
5. Other programs, such as media servers, read them through a read-only folder.

## Decided by the user (don't ask again)

- 2026-12-21: read straight from the archive, no second copy on disk. "I definitely don't want to
  [duplicate] the stored file size."
- 2026-12-21: for apitorrent itself, and for other programs through a read-only folder.
- Installing FUSE on a server, or turning the folder on there, needs the user's yes for that change.

## Decisions (made by the agent; the user can overrule)

### Reading
- `apitorrent-unpack` reads archives from `Part`s (a blocking `Read + Seek`), not from paths. The
  core's parts read through `Core::open_file`, so everything in `browser-files.md` holds: verified
  pieces only, fetched first, checked against the space's rights on every read, no path from a
  request.
- A **catalog** is what is known about one archive: its files, and for each the ranges of the
  parts it needs. It is read in the background when someone looks, kept in memory, and grows
  volume by volume for RAR and header by header for tar.
- Reading a catalog fetches only the headers: no reading ahead.
- A file is reached one of two ways:
  - **Direct**: stored, not compressed. Any range of it is ranges of the parts.
  - **Decoded**: a thread unpacks from the file's start (or its solid block's) into a small
    buffer. A jump forward unpacks what is between; a jump back starts over. A decoder is kept
    for half a minute, so that a player's next request goes on where the last one ended.
- The memory of all decoders together is limited; one more waits, then is refused.
- An entry that can't be shown (a link, a device, a path out of the folder, a second one of the
  same name) is left out and counted. When unpacking to a copy the whole archive is refused;
  here nothing is written, so the rest is still good.
- An archive in an archive stays a file.

### Passwords
- Those in the settings are tried, and one saved with the torrent. It is saved because a link has
  to work after a restart too. It is never sent back to the page.

### Identity
- In the API an inner file is `(file index of the archive's first part, number in the catalog)`.
  Numbers only grow. In a stored link it is the path in the archive, which can't shift.

### Links to folders
- The same links as to one file, in the same table, with the same limits. The page is plain HTML
  without scripts, sandboxed, with relative links. It lists finished files only.

### The read-only folder
- Linux, with the `fuser` crate, which needs no C library. Off unless the server is started with
  the folder's path, like `--on-finished`: where a server mounts something is not for the web UI.
- `<folder>/<space>/<torrent>/…`, the finished files, archives as folders with their files.
- Only the daemon's own user reads it, unless the setting says everyone may.
- No `auto_unmount`: it needs a recent `fusermount3`. What a killed daemon left is unmounted at the
  next start instead.
- Installed services are sandboxed by systemd (own mount namespace, `NoNewPrivileges`), so the folder
  needs a drop-in that turns that off. The README also gives the way without: rclone mounts a
  folder link.

### Only some files of an archive
- The archive stays selected and in the save folder, with gaps, and never counts as finished. The
  engine is told the only pieces wanted of it (`FilePieces`): those with the chosen files, and
  those with anything that is no file's data. Only for stored files.
- The choice is kept in `FileOptions.picks`. Skipping the archive ends it; choosing all files is no
  choice.

## Steps

1. [x] Crate: parts, catalogs for RAR, ZIP, 7z, and tar, direct and decoded reading
2. [x] Engine: a reader without reading ahead, and one that prepares the next volume
3. [x] Core: catalogs in the background, inner files as `Content`, passwords
4. [x] API: catalog, contents, links to inner files
5. [x] Web: the Files tab
6. [x] Links to folders (with 3 to 7 in one commit)
7. [x] Only some files of an archive
8. [x] The read-only folder: `crates/apitorrent-mount`, its test mounts for real on the build host and in CI
9. [x] Docs, `features.json`, Gemini review, translations
10. [x] Lint (Linux and Windows), all tests, the mount test, and a look at the Files tab
11. [x] Push to `master`, CI, the desktop app (2026-12-21)
12. [x] The read-only folder is a setting, changed while the server runs, off by default (the user,
    2026-12-22: "a feature a user can manage via apitorrent"). It replaces `--mount` and
    `--mount-allow-other`, which only 0.4.0 had. The server says so when it is started with one of
    them, or with `APITORRENT_MOUNT` or `APITORRENT_MOUNT_ALLOW_OTHER` set (`removed.rs`).
    `Keeper` in `apitorrent-mount`, `GET /read-only-folder`, and a card in Settings → Files.

## Open questions

1. ~~Does unpacking to a copy (step 15) stay?~~ Yes, off by default (the user, 2026-12-22).
2. ~~Should unpacked files take part in deduplication?~~ Not now: the read-only folder shows them
   without a copy, which saves more. They are recorded, and removed with their torrent, as before.

## Findings

- `rars` 0.13 parses a volume from any `Read + Seek`, and its file headers have the packed range,
  so stored members can be mapped. A run of volumes that starts late in a set is accepted once
  `drop_incomplete_members` took the cut members out.
- `zip`: `by_index_raw` reads each file's local header, all over the archive. `by_index_data` only
  uses the central directory. Where the data starts is known only from the local header.
- `sevenz-rust2` has the pack offsets public, so a stored block can be mapped.

- `fuser` 0.23 asks for `FUSE_ASYNC_READ` by default: the kernel then reads ahead with several
  requests at once, in any order. Unpacking can't go back, so it is taken out in `init`.
- On Windows, `ArchiveRows.tsx` and `archiveRows.ts` are the same file. The model is `insideArchive.ts`.
- ts-rs writes LF, so `web/src/api/generated` needs `unix2dos` after a run on Windows.
- apitorrent compiles only on the build host since 2026-12-21 (a hook refuses local Cargo builds).
- utoipa writes no parameter for a catch-all (`{*path}`): `params(("secret" = String, Path),
  ("path" = String, Path))` on the route, or `every_operation_is_described` fails.
- Tests read with 2 s of patience. A 1 MiB/s seeder has more than that queued, so a test that reads
  while it downloads gets `file_stalled` ("no connected peer sends this part"): `Server::patient`.
- `rbuild`'s floor check runs before the shared tree's size cap, so a full disk from an oversized
  `apitorrent-shared/target` stops every run (exit 73). Cleared by hand with the script's own rule
  (`gc.sh cap`) on 2026-12-21; told the thread that owns the build host's disk.
- The detail pane kept the torrent selected before until the next one's details came, so the Files
  tab asked for its archives with the new id (404). `useDetail` now gives nothing until they match.
- A Windows debug daemon built with `cargo xwin` overflows its main thread's stack right after it
  starts listening, on master too (`ISSUES.md`). A release build runs; the browser check used one.
- CI's first run failed in two jobs with "could not find native static library `rusty_v8`": the
  cache of an older `Cargo.lock` has V8's build script as run, without its library. Both jobs now
  clean V8 unless the cache is an exact match.
- The piece map's bytes keep the state in the top two bits (`PieceMap::STATE`), the peer count in
  the rest.

## Things not to do

- Never write an inner file to disk.
- Never run anything from an archive, and never follow a link in one.
- No test with the seedbox's real torrents.
- Don't mount anything on a server without the user's yes.
