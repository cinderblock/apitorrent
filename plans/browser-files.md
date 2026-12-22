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
  ending. The playlist ("Save as a playlist") is made in the page, from the link it was just
  given: the server never has the secret again.
- The secret is in the address, as players can't send anything else. The server's own log never
  has it. A reverse proxy's log may: the limits above are for that.

### Limits
- Sending files isn't torrent traffic: it isn't counted in a torrent's totals or its ratio, and
  the speed limits don't slow it. What a stream makes the torrent download counts as ever.
- At most 64 files are sent at once, 16 for one link. Each holds one block of 256 KiB at a time,
  read outside the threads that serve peers.

### Zip
- Made as it is sent: stored, not compressed, ZIP64 where needed. Its size is known before, so a
  browser shows progress and notices when it is cut short. It can be resumed since
  [`save-queue.md`](save-queue.md).
- Only finished files.

### Desktop app
- The window's page never reaches the network, so a player there reads
  `apitorrent-media://…`, which the app answers in parts of at most 1 MiB, from one request to
  the server that stays open while the player reads on. Closing the player closes it.
- "Download" asks where to save. The app has a queue for what it saves
  ([`save-queue.md`](save-queue.md)).

### Web links
- When the storage folder has a web server's address (`web-file-links.md`), "Download" for one
  file still goes there.

## Progress

- [x] Engine: `FileReader`, reader priority in the picker
- [x] Core and server: one file, with ranges
- [x] Zip
- [x] Links
- [x] Web UI: Download, Play, links
- [x] Desktop app
- [x] Command line
- [x] Measured: memory and seeding with a few streams
- [x] Docs, `features.json`, Gemini review
- [x] Step 14 ticked in `feature-gaps.md`

## Findings

- **Zip:** the entries are Deflate made of *stored* blocks, not the "stored" method: a stored
  entry with its size after the data can't be read by programs that read a zip from start to
  end. The CRC and size follow each file, and the whole size is still known before.
- **Seeking was slow at first (8 s):** the requests already sent to peers had to arrive before
  the new place could. While a file is read, 1 second of requests is kept with each peer (at
  least 16) instead of 3 (at least 64).
- **What the player says:** a `<video>` only says "network error". The page then asks the server
  for the place the player had reached, and shows why that can't come (paused, no peers, no free
  space). The place must be noted on `seeking` too, or it asks about a part that is here.
- **On a phone** the Files table's fixed columns covered the buttons after a name. Up to 720 px
  wide each file now has its name and buttons on a line of their own.
- A test that looks at the log sets the process's log subscriber, so it has a test binary of its
  own: next to other tests it saw their lines, or none.
- What is refused has an error code: `file_stopped`, `file_checking`, `file_no_space`,
  `file_no_peers`, `file_stalled`, `file_skipped`, `file_unfinished`, `file_leads_outside`.
  Each has its words in `web/src/auth/flow.ts`.
- **Where playing stopped isn't one byte:** a player reads ahead of the place it shows, and one
  that hasn't started may lack the file's end, where many films keep their index. The page asks
  about 16 places 1 MiB apart, or about the start and the end.
- A server without sign-in (`--insecure-no-auth-loopback`) has no links: each is somebody's. It
  no longer lists `file-links` in `GET /info`, so the page doesn't offer them.
- **Tested end to end** (2026-12-21, generated media, headless Chromium, a seeder limited to 2
  MB/s): plays 2 s after the click with 5–13% here, goes on 4 s after a jump ahead, finished file
  and zip identical to the source, a link in a playlist opens in ffprobe, over IPv6, under a URL
  path, and at phone width. The same in the desktop app's real window (WebView2), hidden: 5 s to
  the first picture, as each part of 1 MiB is sent once it is whole.
- **Refused on Windows and macOS until the first piece** (found by CI on `1236e486`, fixed
  after): a file in the folder for unfinished files got `file_leads_outside`. While that folder
  wasn't there yet, its plain name was compared with the file's real one, and those differ there
  (`\\?\C:\…`, and `/var` is a link on macOS). The same shortcut let a file *beside* a storage
  folder that wasn't there yet through. Both sides are now resolved the same way. The tests on
  Linux couldn't see it: run a change to paths on Windows too before landing it.
- WebView2 can't open in a window on another Windows desktop ("Invalid window handle"): a test
  of the app needs a window that is never shown.
- **Measured** (2026-12-21, release build, loopback, a 2 GiB torrent, films read at 10 Mbit/s):

  | Streams | Torrent | Seeder's memory |
  | --- | --- | --- |
  | none | 206 MiB/s | 41 MiB |
  | 4 films | 187 MiB/s | 48 MiB |
  | 16 films | 205 MiB/s | 78 MiB |
  | 4 downloads at full speed | 187 MiB/s | 83 MiB |
  | none again | 172 MiB/s | 85 MiB |

  About 2 MiB for each stream, reused by later ones. The differences in speed are within the
  noise of the runs without streams. The torrent list still answered in under 1 ms (half of the
  requests) and 12 ms (95%, with 4 downloads at full speed). Four films read from the
  downloader while it downloads: first byte after 0.26 s at most, 206 MiB/s, 108 MiB instead of
  98–101.

## Things not to do

- Never serve a path from a request, or a piece that isn't verified.
- No transcoding, no page of its own without asking the user.
- Never test with the seedbox's real torrents.
