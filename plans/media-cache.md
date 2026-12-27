# Keep films from other servers while they play

Branch `media-cache`. The user asked for it (2026-12-23): when a film from another apitorrent server
starts playing, download all of it as fast as possible and play from that copy, so that the viewer
notices nothing when the internet goes out. Optional.

## Decisions

- Agreed with the user: off by default; a size limit; the films watched longest ago go first, never
  one that is playing; a kept film stays after watching; offline, the folder lists what is kept;
  subtitles and the cover come along; a copy goes when its server stops sharing the film or is removed.
  Not in the first version: the next episode in advance.
- Setting: `Settings.media.cache { enabled, folder, maxSize }`. In Settings → Media, under "Media from
  other servers".
- `maxSize` 0, a blank size limit, is no limit (the user, 2026-12-26: 50 GiB is tiny, look at the free space instead). At least 5 GiB stay free then, or `minFreeSpace` if that is more, and copies go when something else fills the disk. The default stays 50 GiB.
- Players read a bit of each file while browsing. Until a player has taken 16 MiB (or a quarter of a
  small file) over 5 seconds, only what it reads, and a little more, is fetched. Such a start is thrown
  away after 10 minutes.
- Several connections for each film, since 2026-12-25 ([`adaptive-transfers.md`](adaptive-transfers.md)); at first it was one request at a time. It follows the reader that waits; then it fills the gaps.
- Films nobody watches go on in the background, one at a time, and make way for one that plays.
- What doesn't fit, or isn't wanted here, is passed on as before.
- The id of a shared file is a hash of its torrent and place, so other content has another id: nothing
  has to be compared.
- A token that the other server no longer accepts ends playing from the copy too.
- Turning it off, or moving the folder, deletes the copies. Only files with this feature's own names,
  in its own folder, are ever deleted.

## Parts

- `crates/apitorrent-core/src/media/cache.rs` (what is kept, fetching, room), `cache/ranges.rs`.
- `media/servers.rs`: listings while a server can't be reached; `crates/apitorrent-server/src/tv/http.rs`.
- Web: `web/src/settings/MediaCards.tsx`.

## Findings

- Kodi reads about 10 MB of a film at once when it starts, so "how much was read" alone says little.
  The time matters too, and a look after a pause of 30 seconds starts over.
- A player that already reads a copy must not notice when the copy goes (no room, turned off): `Cached`
  goes on with a request to the server on the same connection to the player.
- On Windows the `.part` has to be sparse: players read the end of a film first.
- Real players, 2026-12-23: Kodi 21.2, with the seedbox's container paused in the middle of a film
  (packets vanish, as when the internet is out). It played on, skipped, played to the end, listed the
  folders in 0.5 s, and started the film again.

## Progress

- [x] Core: cache, offline listings, limits
- [x] TV listener reads from it; status in `GET /media/status`
- [x] Tests: a slow and a vanishing server (`crates/apitorrent-server/tests/media_cache.rs`)
- [x] Web, translations, docs, Gemini review
- [x] Kodi in containers
- [x] CI on the branch, on all systems (run 51429567322)
- [ ] Not tried: a real TV
