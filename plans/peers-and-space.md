# Peers by hand, and reserving disk space

Step 17 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/peers-and-space`.

## Goal

1. Add peers to a torrent by hand, from the Peers tab, the API, and the qBittorrent-compatible
   API.
2. A setting, off by default, that reserves files' whole space on disk before they download.

## Decisions

### Reserving space

- **Per torrent, decided when it is added** (`FileOptions::reserve`), so the setting never
  touches the files of a torrent already here. It holds after a restart, and for files selected
  later.
- **All wanted files, before the first request.** A full disk shows at once, not at 80%. While
  it works, the torrent stays connected and asks for nothing. A paused or queued torrent reserves
  nothing until it runs.
- **One call per system, checked afterwards:**
  - Linux: `fallocate`. Never glibc's `posix_fallocate`, which writes zeros where the file
    system can't do it.
  - macOS: `F_PREALLOCATE`, then the length.
  - Windows: the length of a file that isn't sparse. **Never `SetFileValidData`**: it needs an
    administrator's privilege and shows whatever was on the disk before.
  - Then the file is asked how much it has. A file system that says yes and reserves nothing
    (ZFS) counts as one that can't.
- **Where it can't be done**, the torrent goes on with sparse files, and its details say so.
- **Windows fills with zeros up to a write** that lands beyond what was written before. In one
  call that takes as long as writing the whole gap, and it blocks every read of the file,
  including the threads that serve all other torrents' peers. So the gap is closed in steps of
  64 MiB, with reads in between, and a stop ends it. Each byte is written twice at worst. The
  setting says that it costs time there.
- **No room**: with a free-space floor, reserving must leave the floor free. Otherwise the torrent
  waits like any other below the floor, and goes on by itself. Without a floor it stops with an
  error that says how much is missing. Files made for it are removed again.
- **The floor doesn't hold back a torrent that has its space.** Its data takes no more room.
- **A deselected file** without a piece of its own is deleted, as before. One with pieces keeps
  its whole space while it is held; releasing it frees that. Punching holes in it would save the
  space, but one mistake there destroys verified data.
- Hard links to another torrent's file are never reserved: that file isn't this torrent's.

### Peers by hand

- `POST /torrents/{id}/peers` answers for each peer what became of it, after 6 seconds at most. One
  bad address refuses them all, and the message names each bad one by its number.
- **No exemption.** The engine asks the ban list, the blocklist, the interfaces, and the connection
  limits, and dials through the proxy, as for any peer. A peer that can't be tried now because of a
  limit, an interface, or a stopped torrent is kept and tried later; a banned or listed one isn't.
- **Private torrents refuse them** (409, `private_torrent`), in the interface, the API, and the
  qBittorrent-compatible API. BEP 27 has their peers come from the tracker alone, and a tracker that
  sees a transfer with someone it didn't name may take it for cheating, which costs the user their
  account. qBittorrent's peer list and rTorrent refuse too ("Cannot add peers to a private
  torrent", "Download is private."). Deluge and qBittorrent's web API pass them on without a check.
- **A magnet link without its metadata takes them**: whether it is private isn't known yet, and it
  needs a peer to find out.
- qBittorrent's `torrents/addPeers` answers `{hash: {added, failed}}`. A banned or listed peer, and
  every peer of a private torrent, counts as failed. With no valid address at all it answers 400.

## Steps

1. [x] Reserving: engine (`engine/src/reserve.rs`, the actor's wait)
2. [x] Reserving: core, API, qBittorrent `preallocate_all`, web, docs
3. [x] Peers: engine and core, API, qBittorrent `torrents/addPeers`
4. [x] Peers: web
5. [x] Gemini review, CI, clean up, tick step 17

## Findings

- 2026-12-22, NTFS on Windows 11, a 2 GiB file:
  - Setting the length of a plain file takes 4 ms and takes the space.
  - Marking that file sparse keeps the space only until the first write past the valid data:
    then NTFS gives the gap back. So a file is either sparse or reserved, never both.
  - A write at the end of a reserved file took 1,082 ms (0.7 ms in a sparse one).
  - 4 KiB of zeros every 64 MiB took the same second in total, 35 ms at a time. A single zero byte
    doesn't move the valid data at all.
  - `FSCTL_QUERY_FILE_REGIONS` tells where the valid data ends, also after the file is opened
    again.
- rustix's `fallocate` on macOS also shortens a file that is longer than what is asked for, and
  counts from the end of what is allocated. So `reserve.rs` makes that call itself.
- 2026-12-22, two debug builds on Windows, one with reserving on: a peer added by hand connected at
  once, and 40 MiB arrived identical. The debug build only starts with a bigger stack (`ISSUES.md`).
- `place_files` took any file with a size above 0 for one with data. A reserved file always has
  its full size.

## Things not to do

- Don't test with a length near the disk's free space: `fallocate` in steps would fill the disk
  before it fails. Tests of a full disk inject the error.
- Temporary folders only, never the user's downloads.
