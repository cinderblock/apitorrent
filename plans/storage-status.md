# Storage volumes in the status bar

## Goal

For each disk (block device, partition or network share) that holds a space's storage,
show its free space in the status bar. A click changes what the segment shows; hovering
shows every number: torrents' size, % free and used, total size, and so on.

## Decisions

- **One volume per filesystem**, found from the space's storage folders (storage roots,
  download folder, folder rules' folders) and its torrents' save paths. Space-scoped:
  `GET /api/v1/storage`, any member of the space.
- **Numbers come from `fs4::statvfs` per path** (statvfs / `GetDiskFreeSpaceExW`), not a
  whole-system disk list (sysinfo): it covers network shares and mapped drives on Windows,
  and it never touches mounts we don't use (a hard NFS mount elsewhere can't hang it). The
  workspace denies `unsafe`, so no raw FFI.
- **Grouping:** Unix by `st_dev`, with the mount point found by walking up while the device
  stays the same; device and filesystem type from `/proc/self/mountinfo` on Linux. Windows
  by the path's prefix (drive letter or `\\server\share`).
- A folder that doesn't exist yet counts on its nearest existing parent's volume. One that
  can't be read at all (an offline drive) is reported with its error, shown in red.
- Torrent bytes: size of all files; on disk and still to download from the engine's piece
  counts (to within a piece). Counted by save path (files moved elsewhere on completion
  still count where the torrent saves).
- UI: one segment per volume. Click cycles the display mode (free, % used, free of total,
  torrents' size), the same mode for every volume, remembered in localStorage. Hover or
  focus opens the stats bubble; on touch a tap cycles and pins it. Warns when nearly full
  or when the torrents still to download don't fit. Polled every 15 s.
- A click also lights, for about a second, the numbers in the bubble that the segment now
  shows. Only a click does: opening the bubble never replays it.

## Progress

- [x] Plan
- [x] Types + core (`storage.rs`) + route
- [x] Web: status bar segment, Tip with a custom trigger
- [x] Tests and checks (Windows locally, Linux on the build host)
- [x] Commit, push (`a241735`), CI green (with the desktop dead-code fix `6cf90f6`), deployed through the identity pipeline

## Findings

- `sysinfo` statvfs's every mount (and skips NFS/CIFS unless a feature is on, since a hard
  mount can hang); on Windows it lists only local volumes, so mapped drives are missing.
- Public CI on macOS and Linux was already red from `b07cc2e` (Windows-only prompt code was dead
  code elsewhere); fixed in `6cf90f6`.
