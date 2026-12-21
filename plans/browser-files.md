# Files in the browser

Step 14 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/browser-files`.

## Goal

Each part lands as its own commit:

1. **Download** finished files from the web UI, served by the daemon: one file (with ranges, so
   it can be resumed), or several files or a folder as one zip made on the fly.
2. **Stream** a file while it downloads: what a player asks for moves to the front, and is sent
   once it is checked against its hash. In the page, or in a player such as VLC or mpv.
3. **Links** for players outside the browser: one file, for a limited time, revocable.
4. **Desktop app** and **command line**.

## Decisions

### Reading
- File contents come only through the engine: `TorrentHandle::open_file(file)` gives a
  `FileReader`, by torrent and file index. No path is ever taken from a request. The engine's
  storage knows where each file is, so renames, moves, the unfinished folder, and files moved
  while they are read need nothing special.
- A reader asks the torrent's actor for a range. The actor answers when every piece of it is
  had (a piece is had only once it verified and was written), or with why it can't come: not
  running, checking, waiting for free space, or nothing arrived for 30 seconds.
- While it waits, the pieces from the reader's place on (a window of 32 MiB, at least 4 pieces)
  come before everything else, for every reader in turn. Beyond the window the torrent
  downloads as before, so the swarm still gets its rare pieces. A piece waited for longer than
  3 seconds is also asked of a second peer.
- Dropping the reader ends its priority. The server drops it when the connection closes.
- Not the same as "Download in order", which is a setting of the file and stays as it is.

### Who may read
- Whoever may see the torrent in its space, viewers and read-only tokens too: it is a read. A
  file the space skips isn't its file, so it isn't served, even when another space has it.
- A file on disk that is a symbolic link is served only when it leads to a folder that is
  itself a storage folder, or inside the torrent's own save folder.
- Every answer is an attachment, sandboxed by its `Content-Security-Policy`, `nosniff`, and has
  a type only from a fixed list of audio and video types, by the file's ending. Anything else is
  `application/octet-stream`. A `<video>` plays an attachment.

### Links
- In `auth.db`: the SHA-256 of a 256-bit secret, who made it, and the space, torrent, and file.
  It works while it hasn't expired (24 hours unless chosen, at most 30 days) or been revoked,
  and while who made it may still see the space. It opens that one file and nothing else.
- `/api/v1/links/<secret>/<name>`: the name is only for players, which show it and go by its
  ending. `/api/v1/links/<secret>/playlist.m3u` is the same in a playlist.
- The secret is in the address, as players can't send anything else. The server's own log never
  has it. A reverse proxy's log may: the limits above are for that.

### Limits
- Sending files isn't torrent traffic: it isn't counted in a torrent's totals or its ratio, and
  the speed limits don't slow it. What a stream makes the torrent download counts as ever.
- At most 64 files are sent at once, 16 for one link. Each holds one block of 256 KiB at a time,
  read outside the threads that serve peers.

### Zip
- Made as it is sent: stored, not compressed, ZIP64 where needed. Its size is known before, so a
  browser shows progress and notices when it is cut short. It can't be resumed.
- Only finished files.

### Web links
- When the storage folder has a web server's address (`web-file-links.md`), "Download" for one
  file still goes there.

## Progress

- [ ] Engine: `FileReader`, reader priority in the picker
- [ ] Core and server: one file, with ranges
- [ ] Zip
- [ ] Links
- [ ] Web UI: Download, Play, links
- [ ] Desktop app
- [ ] Command line
- [ ] Measured: memory and seeding with a few streams
- [ ] Docs, `features.json`, Gemini review
- [ ] Step 14 ticked in `feature-gaps.md`

## Findings

(none yet)

## Things not to do

- Never serve a path from a request, or a piece that isn't verified.
- No transcoding, no page of its own without asking the user.
- Never test with the seedbox's real torrents.
