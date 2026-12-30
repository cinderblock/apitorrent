# Media server for TVs (DLNA), and media of other apitorrent servers

Step 23 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/dlna`.

## Goal

1. TVs, consoles, and players on the local network find apitorrent, browse what the user chose to
   share, and play it, also while it downloads. Off until the user turns it on.
2. An apitorrent at home shows the shared media of the user's other apitorrent servers, such as a
   seedbox, to those TVs.

## Decisions

### What is shared
- One list, `Settings.media.shared`: a space, whole or by label. Empty at first. It is what TVs see
  *and* what a token for playing media can read. DLNA itself is a separate switch, so a seedbox
  shares with the server at home without being a DLNA server.
- Films, music, pictures, and subtitles, by the file's ending. Other files aren't shown.
- A file that isn't finished is shown while its torrent runs.

### What a TV gets to know
- Ids are opaque: a keyed hash of the space and the torrent, with a random key of this server. No
  info-hash, path on disk, tracker, or number of peers.
- The listener is its own. It answers only the descriptions, the services, events, and the media.
- Files have their own names in their addresses (the user, 2026-12-30: "build it with the original
  filenames"). They were all `file.mkv` before. Players played them, but the user's list of recently played
  films showed ten `file.mkv` in a row. That addresses changed once doesn't matter; the old ones still work.
- Subtitles are next to their film, under its address, for players that guess (the user, 2026-12-30: "by
  default, _do_ publish that file in the same "dir""), with a setting to turn them off. Off means no
  subtitle files for TVs at all, also not on the list: whoever turns it off doesn't want them to show up.

### Network
- The interfaces the user chooses; there is no "any". IPv4 only: DLNA is, and so are TVs.
- Several of them since 2026-12-25 (asked for by the user), each with its
  own listener. `/api/v1` is stable, so `interface` stayed and `moreInterfaces` came beside it. In
  `TvStatus`, the old fields are those of the first network and `networks` has all.
- All networks see the same media. Sharing different things with each wasn't asked for.
- Requests and searches from outside the interface's own networks get nothing. The `Host` must be
  the address listened on.
- Event callbacks go only to the address that subscribed (CallStranger, CVE-2020-12695).
- Multicast has a TTL of 1.
- At most 16 files at once, 8 for one device; one more waits a little before it is refused.

### Other servers
- `GET /media/shared…` on the other server lists and sends what *it* shares, in the token's space.
  It never has anything of a third server in it, so there is one hop and no loop.
- Only tokens with the purpose `media` (step 19's `purpose`) are meant for it. They reach nothing
  else. The token is stored as the proxy's password is, and never shown again.
- TLS as in the desktop app: the system's CAs, or the server's key after comparing its pairing code.
- The first level is drawn without asking anyone. A server that didn't answer is left alone for 30
  seconds, and a folder of it is empty meanwhile.
- A search from the top looks through this server's media and then the other servers' (2026-12-25;
  before, only this server's). Players search from the top, so at home it found nothing.

### Movies and shows (asked for by the user, 2026-12-25)
- "Alternate view": `Movies` and `Shows` (show, season, episode) come first at the top, one pair for
  each space, and the shares' folders stay as they are. No setting.
- The server that has the torrents sorts them. One that shows another's media passes the folders on,
  so it needs no update for them; it does for the search from the top.
- Sorted by names only: a film before its sequels, whatever their years are, and a season's extras
  after its episodes (2026-12-28). Covers are the one thing that is looked up on the internet, if turned on.
- A show with only one season opens straight to its episodes, and there is no folder for miniseries: names
  don't say what is one, and it would be a second place to look (the user said yes, 2026-12-29).
- Whatever is no episode is in `Movies`. Shows with one name and different years are kept apart.
- Each film and episode is there once. Several copies are a folder, the most lines first and then the
  largest, called by what tells them apart: "The Final Cut · 4K · Blu-ray · 51 GB" (the user said yes,
  2026-12-29). No copy is picked for the user: players differ in what they can play.
- Copies under different names are put together by TMDB's number for them, if their years are at most
  one apart. The same goes for shows. Extras stay on their own.
- Episodes with one number but titles that have little in common stay apart: releases number some
  shows differently. So do specials without the same title. Two releases that count one apart are put
  together by the titles, if one of them has another episode at the other's number.
- Words behind a film's year that aren't known for an edition can be the name of another film
  (specials of a show), so they keep films apart unless TMDB has the film without them.
- Left out there, and still in the share's folder: samples, and the short streams of a Blu-ray.
- In a share's folder, torrents with one file and with several are sorted together, and names are
  shown with spaces for dots.

- A file in a shared folder that belongs to a torrent, of any space, is left to that torrent: it knows
  whether it is finished, and whether its space shares it. So nothing is there twice, and sharing a
  folder can't show another space's downloads.
- Which files on disk belong together is guessed from the folders' names (`media::folders::releases`):
  `Films/` holds several releases, `Film.2020.1080p/` is one, and `Season 1`, `CD2`, or `Subs` make the
  folder around them one.

### Covers (asked for by the user, 2026-12-25: "bring in everything… my tv isn't the only client")
- For films, shows, seasons, and episodes, and for every player: DLNA (`albumArtURI` in two sizes, and a
  thumbnail resource), and `GET /media/shared/{id}/cover`. Not tried on one TV first.
- From TMDB, off by default, with the owner's own token. No key of ours is in the program: it would be
  everyone's, and TMDB's terms are for whoever holds it.
- The server that has the files looks them up. The one at home passes the pictures on, so it needs no
  token, and the same goes for its own copies.
- Pictures next to files are always shown, and win over TMDB's posters, but not over an episode's own
  picture: `folder.jpg` in a season folder isn't of the episode.
- Names that look like somebody's own videos (no year, no words of a release) are never sent.
- No cover rather than a wrong one. TMDB's year filter counts every release of a film, not only the
  first, and `vote_count` tells the film that is meant from one nobody knows with the same name.
- TMDB's logo and its sentence are beside the setting, as its terms ask.

## Parts

- `crates/apitorrent-dlna`: the protocol, without I/O: SSDP, descriptions, SOAP, DIDL-Lite, search.
- `crates/apitorrent-types/src/media.rs`; `Settings.media`.
- `crates/apitorrent-core/src/media/`: the index of shared media, other servers, one view over both.
- `crates/apitorrent-server/src/media_routes.rs` (API) and `src/tv/` (the TVs' listener, SSDP, events).
- Web: Settings → Media (`web/src/settings/MediaCards.tsx`), for server admins.

## Progress

- [x] Protocol crate, index, settings, other servers, TV listener, SSDP, events, API: unit tests pass
- [x] `tests/tv.rs`, a control point of our own on the loopback interface
- [x] Web UI, six languages; docs, `features.json`, README, Gemini review
- [x] Real players in containers on the build host, on a network without a way out (2026-12-23). GUPnP's
  `gssdp-discover` finds it. Kodi 21.3 finds it, browses, plays a film with 10% of it downloaded,
  skips ahead, loads its subtitles, and shows a picture. VLC 3.0.23 finds it, browses, and plays the
  film and a song. The film arrives byte for byte. Off, no port is open and nothing is answered. A
  second network of the server, which wasn't chosen, gets no answer.
- [x] The same with a second server (2026-12-23): one with sign-in, a self-signed certificate, and no
  DLNA. It is added only with the right pairing code. Kodi browses its folder through the first
  server, plays a film from it, and skips ahead; the first server keeps no copy. Its token gets 403
  for the list of torrents. Once revoked, the first server says the token isn't accepted.
- [x] Clippy for Windows; full CI on the branch, with `tests/tv.rs` on Linux, macOS, and Windows
- [x] Settings → Media, a section of its own (the user said yes, 2026-12-23)
- [x] A real TV: works (the user, 2026-12-25)
- [x] Movies and shows, tolerant search, and search over all servers (2026-12-25). Tried on the names
  of a real library of 660 torrents: built in 0.24 s, and a search takes 0.04 s, both in a debug build
- [x] A single other server's folders are at the top, without a folder named after it (the user,
  2026-12-25: "I don't like the seed box folder"). The server at home needs an update for it
- [x] Shared folders (the user, 2026-12-25: "you can share it all"), for films on the server that belong
  to no torrent. Read-only, no links followed, one list for each space
- [x] Shared folders on the user's own server (2026-12-25), for the finished downloads only. Over DLNA,
  films went from 378 to 734 and shows from 82 to 151; nothing went missing, and nothing of the other
  space is there. A folder opens in about 0.16 s the first time and at once after that
- [x] Covers (2026-12-25). On the names of the same library, TMDB was asked for 804 titles in about half a
  minute; 710 of 755 films and 149 of 151 shows have a cover, and every match that looked odd was checked
- [x] Covers on the user's own player: VLC on a phone shows them (the user, 2026-12-28)
- [x] Names that were taken for films (reported by the user, 2026-12-28): `s07extra01`, `Season 1-2-3`, `E1` at
  the end, `E01.`, and names with both dots and spaces. Checked by reading the names of 5,663 real files and folders with the
  old and the new code: 278 differ, and none for the worse in a sample of each kind
- [x] One entry for each film and episode, with its copies inside: on `master` (`3b604c0f`) and on the
  user's server since 2026-12-29 2:45 PM PST. Over DLNA, `Movies` went from 732 entries to 650, 75 of
  them with several copies. After a restart the shared folder's films are missing for up to a minute
- [x] Shows with one season open to their episodes: on `master` (`46ce5535`), and checked over DLNA on
  the user's server, 2026-12-29 6:55 PM PST. 93 of the 150 shows do; the other 57 have several folders
- [ ] Seen by the user on a TV or a phone
- [x] Searching on the user's own player ("search works now", the user, 2026-12-25)
- [x] The same file listed once, with other qualities still there to choose, and the folders Recently
  Added and Movies by Year (the user, 2026-12-25). See [`adaptive-transfers.md`](adaptive-transfers.md)

- [x] Original file names, and subtitles next to the film (2026-12-30): over DLNA in `tests/tv.rs`, for
  the server's own films and another server's. On `master` (`97a965d9`), and on the
  user's server since 2026-12-30 1:01 AM PST. The server at home has it since 0.6.7, 2026-12-30 1:02 PM PST

Not tested: multicast on Windows and macOS with a real player.

## Open questions

- Sorting for players that ask for it? Lists always go out from A to Z now, and players may sort them
  again. Recommended: wait and see whether Recently Added and Movies by Year are enough.
- Correcting a wrong cover by hand? There is no way yet, except a `poster.jpg` next to the file.
  Recommended: wait until it is needed.
- Descriptions and ratings from TMDB, for players that show them? Not asked for. Recommended: later.

## Findings

- What the TV doesn't list can be on the same disk all the same (2026-12-25): torrents that only
  Deluge has, and files whose torrents are gone from both. Compare with the disk, not only with
  apitorrent's list.
- "Some files don't show up" (the user, 2026-12-25): every finished file was listed. Missing were only
  torrents that are stopped with nothing downloaded. But folders came before files, and `A.B` was
  sorted far from `A - B`, so parts of one show were hundreds of entries apart.
- The streams of a show on Blu-ray have numbers for names, so its season folder lists numbers.

- quick-xml 0.42 hands out `&str`; `decode`/`to_vec` of older versions are gone.
- `url::form_urlencoded::Serializer` isn't `Send`. Kept across an `await`, it makes axum say only
  "the trait `Handler<_, _>` is not implemented".
- VLC browses only from its own list of found servers; an `upnp://` address typed by hand sends
  nothing.
- Kodi opens two connections for one film, so the status counts devices, not files.
- Without a default route the server doesn't start (local peer discovery); see `ISSUES.md`.
- Files inside archives aren't shared yet; the README says so.
- The other servers and their tokens aren't in backups.

- One connection between the two servers is too slow for the largest films (2026-12-25, about 160 ms apart).
  A 43 GB film came in at 23 to 92 Mbit/s, with 364,140 segments sent again in 18 minutes. Test
  connections: one got 60 to 143 Mbit/s, eight together 556 to 810. Through a relay near home, one got 46
  to 149: the long leg stays the same. Before measuring, check that nobody is playing something.

## Things not to do

- No discovery traffic on the user's own network, and no Windows Firewall rules.
- No transcoding. No more than one hop. Nothing but media.
