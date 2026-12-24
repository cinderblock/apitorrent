# Downloads that aren't torrents: links and Usenet

Branch `generic-downloads`.

## Goal

apitorrent is a generic download tool for a seedbox, not only a BitTorrent client. You give it
a URL and it does the right thing:

- a `.torrent` file or a redirect to a magnet link: adds the torrent (built);
- an `.nzb` file: starts the Usenet download;
- anything else: downloads the file itself, resumes by itself after an interruption, and obeys
  the queue and the speed limits.

## Decided by the user (2026-12-23)

- Not BitTorrent only: "it should be generic download tool for seedbox".
- Usenet: "we should support this".
- Direct links: download the file, "with automatic resume if a download is interrupted, and be
  subject to queue/speed limits".
- Order: the \*arr gap, WebTorrent, then Usenet. The first two are on master already.

- One list and one queue with the torrents "by default yes. I'd let users configure their
  own": sharing is the default, and downloads can have slots and speed limits of their own.
- Credentials: "offer ways to provide credentials in common ways, like bearer tokens or http
  auth. save these credentials per server for later reuse on future downloads".
- Archives and PAR2 files after unpacking: "do whatever the standard usenet thing is".

IPFS, Soulseek, eDonkey, and Direct Connect are out: the agent advised against them, and the
user didn't ask for them.

## What is here to build on

- `core::from_url` and `apitorrent_tracker::guarded`: public addresses only, checked at each
  redirect. It reads the whole body into memory, at most 16 MiB, so files need a streaming
  sibling. Today a URL that isn't a torrent is refused.
- `engine::limits`: buckets for the session, a space, a group, and a torrent.
- `core::settings::plan`: picks what runs from plain `QueueItem`s, so other kinds can join.
  `apply_queue` feeds it from the torrents only.
- `apitorrent-unpack` (RAR, 7z, ZIP), the free-space floor, reserving space, the trash.
- `plugins/torznab`. Newznab is the related protocol for Usenet indexers.

## Design (approved 2026-12-23, with the changes above)

### One new kind of thing: a download

- **Not a torrent with blanks.** `TorrentSummary`, the `torrents` table, and the engine are
  about info-hashes, pieces, peers, and seeding. A download gets its own table, its own type
  (`DownloadSummary`), and its own API (`/downloads`).
- **Shared:** spaces and their roles, labels, tags, the queue, all speed limits, the
  free-space floor, the trash, events, notifications, and the web UI's one list.
- **One list** in the web UI, with the kind as a filter. No new page.
- **One queue.** Downloads and torrents share the order and the download slots. A finished
  download never takes a seed slot.
- **Or their own.** A setting gives downloads their own number of slots, and another their own
  speed limit. Then they don't take the torrents' slots. The server's and the space's total
  speed limits still cover everything.
- **The seam:** a new crate `apitorrent-fetch` with a `Backend` trait (start, stop, progress,
  what to save for resuming). HTTP is the first backend, Usenet the second. The core knows only
  the trait.

### Links to files

- **Telling them apart** goes by content, not by the URL or `Content-Type`: a bencoded
  dictionary that parses is a torrent; XML with an `nzb` root is an NZB; the rest is a file.
- **Web pages.** A sign-in page looks like a file. The dialog says "this is a web page" and
  offers to save it anyway; the API refuses HTML unless the request says it wants it.
- **Credentials.** When a server answers 401 or 403, or with a web page, the dialog offers to
  sign in: user and password (HTTP Basic), a bearer token, a header of any name, or cookies.
  - They can be saved for that server and are used by themselves for later downloads from it.
    A server is a scheme, host, and port, exactly. They are never sent to another one, so a
    redirect elsewhere goes without them, and never over plain HTTP unless they were saved for
    an `http://` server.
  - Saved per space, by those who may add downloads there. Write-only, as the proxy's password
    is: the API says which servers have some and of which kind, never the secret.
  - A user and password in the URL itself are taken out of it and used as Basic.
  - A stopped download can be given new credentials, and goes on from where it was.
- **Links that work once.** `inspect` keeps the open response for up to 2 minutes and the add
  takes it over, so the link is asked for once.
- **Resuming.** `Range` with `If-Range` on a strong `ETag`, else on `Last-Modified`. With
  neither, the total length must match, and the last 64 KiB is fetched again and compared. If
  the file changed, or the server has no ranges, it starts from the beginning and says so.
  Pausing, a restart of the daemon, and a lost connection all resume the same way.
- **Retries** back off from 5 seconds to 10 minutes. 404, 410, 401, and 403 stop with an
  error, because waiting doesn't help. `Retry-After` is obeyed.
- **While it downloads** it has the unfinished folder or ending from the settings, else
  `.part`. It gets its name when complete, and never overwrites: a taken name gets a number.
- **Names** come from `Content-Disposition`, else the last part of the final URL, through the
  same sanitising as torrents' files.
- **One connection per file** at first. Several at once is a later option, if it is needed.
- **Security:** the same guard as today (public addresses only, no HTTPS to HTTP). A URL may
  hold a secret, so it stays out of logs and errors, and only those who may change the
  download see it. An expected checksum can be given and is checked.
- FTP and SFTP fit behind the same trait. Neither is in the first version.

### Usenet

- **Servers** in the settings, server admins only: host, TLS (strict, on by default), user,
  password (write-only, as the proxy's), connections, and priority. Later ones are asked for
  what earlier ones don't have.
- **Steps of a download:** fetch the articles, decode yEnc and check each CRC, write to the
  place in the file, repair with PAR2, unpack, and tidy up.
- **PAR2 recovery blocks** are fetched only when something is missing, and only as many as it
  takes.
- **Tidying up:** once unpacked and checked, the archives and PAR2 files are deleted, as Usenet
  clients commonly do. When repair or unpacking fails they stay. A setting keeps them always.
- **Resuming** is by article: a bitmap of those written is saved as it goes.
- **Adding:** an `.nzb` file, a URL to one, or a watch folder.
- **\*arr apps:** a plugin that answers the parts of SABnzbd's API they call, next to
  `qbittorrent-api`, tested by replaying their requests. Which calls those are has to be read
  from their source. The plugin API needs `downloads:*` scopes for it.
- **Search:** Newznab in `plugins/torznab`.
- **Content library:** finished files are offered to it as any library folder's are, so a
  torrent with the same file can reuse it.

### Libraries (looked up 2026-12-23 on crates.io, none tried yet)

- PAR2: `oxipar-core` 0.2.0 (MIT or Apache-2.0, no `unsafe` but for one SIMD kernel). Tested
  2026-12-23 against files that par2cmdline and par2cmdline-turbo made, and against `rust-par2`
  on random damage: both always agreed. It also finds files that were renamed, cut short, or
  shifted, refuses unsafe names, writes to temporary files, and can be stopped. It is only days
  old, so it stays behind one module.
  - **A set that lies about its sizes kills the process** ("memory allocation of
    1152921504606846976 bytes failed"). Check a set's block size, lengths, and number of blocks
    against the size of the post before giving it to the library.
  - Not `rust-par2`: it writes in place, takes a file that was cut short for lost as a whole, and
    puts names from the set in paths unchecked. Not `par2-rs`: 100,000 lines and Rust 1.94.
- NZB: `nzb-rs` 0.6.0 (MIT or Apache-2.0).
- NNTP and yEnc: write our own. We need few commands, plus our proxy, network interfaces, and
  strict TLS. `nntp-rs` is small and new, `yenc` dates from 2020, and `rek2_nntp` is GPL-3.0.

## Steps

1. [x] The \*arr gap: recheck and set location through the qBittorrent-compatible API
   (`48d5d2a0`, `c3e5787c`)
2. [x] WebTorrent peers (`85f4081e`)
3. [x] **Links to files**
   - [x] `apitorrent-fetch`: the HTTP backend, tested against a server that drops connections,
     changes the file, and ignores ranges
   - [x] credentials, saved per server
   - [x] core: the table, the queue, limits, floor; a restart in the middle
   - [x] API: `/downloads`. `POST /torrents` stays for torrents: a URL that leads to a file is
     still refused there, and clients ask `/downloads/inspect` first
   - [x] web: the Add dialog, the list, the details, the settings, six languages (614 web tests
     pass; wording reviewed)
   - [x] CLI (`add`, `list`, `show`, `start`, `stop`, `remove`, `label`, `tag`, `limits`) and MCP
     (`add_torrent`, `list_files`, `control_files`)
   - [x] notifications (the plugin and the desktop app) and "run a program" for files, too
   - [x] README, architecture, `docs/mcp.md`, `docs/features.json`
4. [ ] **Usenet: downloading**
   - [x] `apitorrent-usenet`: NZB, yEnc, NNTP, the pool of connections, resuming, and a stand-in
     news server for tests
   - [x] core and API: news servers (server admins), posts in the same table and queue, watch
     folders
   - [x] web, desktop app ("Open with" on an `.nzb` file, not registered for it), CLI, MCP
   - [x] six languages (wording reviewed), README, architecture, `docs/mcp.md`,
     `docs/features.json`, fuzz targets
   - [x] full checks, a look at the UI in a browser, and landing on master
   - [ ] a real test with a provider's account (see the open question)
5. [x] **Usenet: repair, unpack, tidy up**
   - Everything happens in the unfinished folder, before the download counts as complete. PAR2
     repair goes to a folder in it: files that are whole are moved there under their real names,
     the others are rebuilt. So a crash in the middle only means doing the rest again.
   - Recovery volumes are fetched when the check says how many blocks are missing, the smallest
     that suffice.
   - Unpacking is `apitorrent-unpack`, with the NZB file's password, then those in the settings.
     Without the right password the download stops and asks for it.
   - [x] `apitorrent-usenet`: checking and repairing, choosing volumes
   - [x] `apitorrent-usenet`: unpacking and tidying up
   - [x] core and API: the steps as states, a password, the settings
   - [x] web (states, progress, the password in the details and the Add dialog, two settings),
     six languages, docs
   - The CLI and MCP show the steps. Neither takes an archive password yet: the web UI, the
     settings, and the API do.
6. [x] **Usenet for \*arr apps, and Newznab search**
   - [x] `downloads:*` scopes and `api.downloads` for plugins, and `plugins/sabnzbd-api`
   - [x] Newznab results in the search, beside Torznab's
7. [x] Say what apitorrent is now: the README and the architecture call it a BitTorrent client.
   Goes out with step 3, after a review of the wording.

Each step lands on master alone, works by itself, and follows the rules in
[`feature-gaps.md`](feature-gaps.md).

## Open questions

1. A real test of Usenet needs an account with a provider. Which one? Not needed until step 4
   is built: the tests bring their own server.

## Findings

- 2026-12-23: the shared checkout was 618 commits behind `origin/master`, so a first look there
  wrongly said the \*arr gap was open and WebTorrent missing. Read `origin/master`.
- `apply_queue` returns early when there are no limits, and pauses through torrent handles.
  Both need care when downloads join.

- The scan for files that nothing uses would have offered finished downloads for removal. It
  counts them as used now, and so does the check before a torrent's files are removed.
- The advanced options in the Add dialog are a torrent's. They are hidden when only files are
  being added.
- MCP can't remove files from links. Removal there takes two calls with a confirm code, which is
  written for torrents only.

- 2026-12-23: tried in a browser against a real daemon: a file, a web page, a server that wants
  credentials (wrong, then right), pause and resume of a 62 MiB image (same SHA-256 as one
  downloaded in one go), and a speed limit. A Windows debug daemon needs a larger main thread
  stack for this (`ISSUES.md`).

- The desktop window opens its sync through the app (`sync_open`), with its own list of what to
  ask for. A new query parameter has to go there as well as in `web/src/api/sync.ts`.
- A new plugin event has to be named in `04_api.js`, too: a plugin that listens for one it doesn't
  know fails to start.

- The SABnzbd plugin has no folder setting: a category becomes a label, and the space's folder
  rules for labels decide where files go.
- SABnzbd's API makes changes by GET. The plugin wants its key in each request that changes
  something: being signed in isn't enough, or any web page could send one.
- The key is in the query, so the server's log leaves out the query of plugin routes.
- A Usenet result never merges with a torrent of the same name in the search.
- Gaps: when a post holds several PAR2 sets, recovery volumes aren't matched to their set.
  "Pause all" through the SABnzbd API doesn't hold downloads that are added later.

## Things not to do

- Don't loosen the guard on addresses to reach a local server. A plugin with a grant is the way.
- In the docs, say what works with apitorrent; don't rank it against other download clients.
