# Fill the feature gaps

Work order for the open rows in `docs/features.md`. One step runs at a time, each in its own
thread and worktree, so they don't step on each other.

## Goal

Everything on `docs/features.md` that people rely on every day, done well: in the engine,
the API, the web UI, and the qBittorrent-compatible layer where it applies.

## Steps

Each step owns only what is listed. Tick it here in the commit that finishes it.

1. [x] **Daily controls** (branch `gaps/daily-controls`)
   - Blocklist as a setting: a file or a URL, with a refresh interval and a "refresh now".
     Today it is only `--blocklist` at start.
   - Announce now, for one torrent or a selection.
   - Alternative speed limits, with a switch and a weekly schedule.
2. [x] **Bind to a network interface** (branch `gaps/bind-interface`)
   - Listening and outgoing traffic alike: peers (TCP and uTP), DHT, trackers, web seeds.
   - Fails closed: when the interface is down, traffic stops and the UI says why. It never
     falls back to another interface.
   - Several at once, backups, a choice per space, and the web UI on its own interfaces:
     [`network-sets.md`](network-sets.md).
3. [x] **Notifications** (branch `gaps/notifications`)
   - A plugin for webhook, email, ntfy, and Discord, on the plugin events that exist.
     See [`notifications.md`](notifications.md).
   - Run a program when a torrent is added or finishes. Set by flag or config file only,
     never from the web UI or the API.
4. [x] **Several tags per torrent** (branch `gaps/tags`)
   - Data model, API, filters, rules, and importers ([`tags.md`](tags.md)). The qBittorrent
     layer's tags are step 7's.
   - Starts only after `client-imports` is on master.
5. [x] **Adding and the queue** (branch `gaps/adding`)
   - Add from a `.torrent` URL, watch folder, force start. See [`adding.md`](adding.md).
   - Add trackers to every new torrent.
6. [x] **Files** (branch `gaps/files`)
   - Incomplete folder or file suffix; rename a torrent, its files, and folders; stop before
     the disk is full. See [`files.md`](files.md).
7. [x] **qBittorrent-compatible API** (branch `gaps/qbittorrent-layer`)
   - Recheck, announce, set location, rename, and several tags, for real. See
     [`qbittorrent-layer.md`](qbittorrent-layer.md).
8. [x] **Create torrents** (branch `gaps/create-torrents`)
   - API and UI over `apitorrent_metainfo::TorrentBuilder`. See
     [`create-torrents.md`](create-torrents.md).

9. [x] **Blocklists from plugins** (branch `plugin-blocklists`)
   - `blocklist:write` and `api.blocklist`. See [`plugin-blocklists.md`](plugin-blocklists.md).
10. [x] **Keeping data safe** (branch `gaps/safety`)
    - Delete files to the trash; find files that belong to no torrent; back up and restore
      torrents; export the `.torrent` of any torrent. See [`data-safety.md`](data-safety.md).
11. [x] **Adding and cleaning up** (branch `gaps/adding-cleanup`)
    - Skip files by pattern, and add or strip the top folder, on every add; stop after idle
      seeding; clean up by rules; saved filters. See [`adding-cleanup.md`](adding-cleanup.md).
12. [x] **Seeing what's going on** (branch `gaps/visibility`)
    - Piece map, peer countries, speed history that survives a reload, all-time totals, and a
      log viewer. See [`visibility.md`](visibility.md).
13. [x] **Control from outside** (branch `gaps/outside-control`)
    - Control torrents from the command line; an OpenAPI document; Prometheus metrics; the web
      UI under a URL sub-path. See [`outside-control.md`](outside-control.md).
14. [x] **Files in the browser** (branch `gaps/browser-files`)
    - Download finished files directly; stream a file while it downloads; links for players. See
      [`browser-files.md`](browser-files.md).
15. [x] **Plugins** (branch `gaps/plugins`)
    - Torrent search through Torznab; unpack archives. See
      [`search-and-unpack.md`](search-and-unpack.md).
16. [x] **Reach** (branch `gaps/reach`)
    - The interface in other languages; phone apps through the qBittorrent-compatible API;
      packages for Linux distros, Homebrew, and NAS systems. Submitting a package to someone
      else's project needs the user's yes for each one.

17. [x] **Peers and disk space** (branch `gaps/peers-and-space`)
    - Add a peer by hand: API and UI over what the engine has. Preallocate files, as a setting
      that is off by default. See [`peers-and-space.md`](peers-and-space.md).
18. [ ] **Finish what is partly there** (branch `gaps/partly`)
    - Notifications: chat and push services that are missing. Cross-seed search built in.
      Phone apps: tried on a phone, with the user, which is all
      that is left. See [`finish-partly.md`](finish-partly.md).
19. [x] **MCP server** (branch `gaps/mcp`)
    - AI assistants control torrents through the Model Context Protocol, with the API's sign-in
      and permissions.
20. [x] **I2P** (branch `gaps/i2p`)
    - Torrents over I2P through a router's SAM interface. An I2P torrent never touches the
      ordinary network unless the user allows it.
21. [x] **SSL torrents** (branch `gaps/ssl-torrents`)
    - Torrents whose peers show a certificate from the publisher.
22. [x] **WebTorrent peers** (branch `gaps/webtorrent`)
    - Peers in web browsers, over WebRTC, found through WebSocket trackers.
23. [x] **Media server for TVs (DLNA)** (branch `gaps/dlna`)
    - Off until the user turns it on (decided 2026-12-22). DLNA has no sign-in, so the user
      chooses what it shares and on which network.
    - An apitorrent at home can also show the media of other apitorrent servers, such as a
      seedbox, to the TVs on its network (asked 2026-12-22). It signs in to them like any
      client, with a grant for reading media only.

Steps 17 to 23 were approved on 2026-12-22. They cover every row of
`docs/features.md` that was open then. Steps 18 to 23 were built side by side and tested and
landed together, as the user said on 2026-12-23.

## Rules for every step

- **Start**: `git fetch`, then bring the branch up to `origin/master`. Check that the step
  before is ticked here. If it isn't, find its thread. When that thread is still working or
  waiting on something other than the user, wait for it (`t3_send_later` with `afterThread`
  to your own thread). When it's blocked on the user, go on, unless this step needs it.
- **Check who else is working** (`t3_thread_list`, unsettled) before touching a file. If
  another thread is changing the same area, do the rest first, and wait for it on that part.
- **Scope**: only this step's list. Something else that needs fixing goes in `ISSUES.md`.
- **UI** goes in the pages, dialogs, and menus that exist. A new page needs the user's yes.
- **Database migrations**: number yours after rebasing, just before pushing.
- **Land it in small commits**, each one complete, with its entry in `docs/features.json`
  updated and `bun run features` run. Don't push over a red master that you caused.
- **Finish**: checks pass, pushed to master, CI watched to the end, the local-build steps in
  `CLAUDE.md` followed, the step ticked here, and your own build output removed.

## Findings

- 2026-12-19: the blocklist is loaded once, from `--blocklist`; `Core::set_blocklist` can
  already swap it while running.
- 2026-12-19: automation rules already fetch a `.torrent` from a URL (`fetch_torrent` in
  `crates/apitorrent-core/src/automation/rules.rs`); `AddSource` has only a file or a magnet.
- `strict_http_client` in `apitorrent-tracker` is the one way to make HTTP requests.
