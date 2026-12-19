# Feature coverage

What people expect from a BitTorrent client, and how much of it apitorrent has. The goal is
everything the clients people already love offer, plus what's new here.

✅ yes · 🟡 partly · 🧩 with a separate plugin or app · ⬜ not in apitorrent yet

A blank means we haven't confirmed it; corrections are welcome. "Covered" is how many of a
client's ✅ and 🧩 features apitorrent fully has. Last checked 2026-12-19: qBittorrent 5.3.1,
qui 1.39.0, Transmission 4.1.5, Deluge 2.2, rTorrent 0.16.30, ruTorrent 5.3.29, and
BiglyBT 4.2.

When a feature lands, change its row in the same commit and run `bun run features` to count
the "Covered" row again.

| Feature | apitorrent | qBittorrent | qBittorrent + qui | Transmission | Deluge | rTorrent + ruTorrent | BiglyBT | Notes |
|---|:-:|:-:|:-:|:-:|:-:|:-:|:-:|---|
| **Covered** | **61%** (53/86) | **61%** (39/63) | **60%** (41/68) | **70%** (31/44) | **62%** (34/54) | **55%** (27/49) | **65%** (39/60) |  |
| **Protocol and network** |  |  |  |  |  |  |  |  |
| BitTorrent v2 and hybrid torrents | ✅ | ✅ | ✅ | 🟡 | ✅ |  | ✅ |  |
| uTP | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Peer encryption (MSE) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| DHT and peer exchange | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Local peer discovery | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Holepunching | ✅ | ✅ | ✅ |  | ✅ |  | ✅ |  |
| Web seeds | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Super-seeding | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| UPnP and NAT-PMP port forwarding | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| SOCKS5 or HTTP proxy for peers | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | ✅ |  |
| Bind to a network interface (VPN) | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | ✅ | Everything torrents send and receive, DNS too. While the interface is down, torrents stop and the UI says why. |
| IP blocklist | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | From a file or a URL, refreshed on its own. The last good list stays when a refresh fails. |
| I2P | ⬜ | ✅ | ✅ |  | ✅ |  | 🧩 |  |
| WebTorrent peers | ⬜ | 🟡 | 🟡 |  |  |  | 🧩 | In qBittorrent, depends on the build. |
| SSL torrents | ⬜ | ✅ | ✅ |  | ✅ |  |  |  |
| Add a peer by hand | ⬜ | ✅ | ✅ |  | ✅ | ✅ |  | The engine can. To do: API and UI. |
| **Files and disk** |  |  |  |  |  |  |  |  |
| Choose files, with priorities | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Download in order | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ | Per file. |
| First and last pieces first | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Move when complete | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | ✅ | Per torrent or per file, with patterns. |
| Reuse files other torrents already have | ✅ |  | ✅ |  |  |  | 🟡 | By linking them, or piece by piece between running torrents. |
| Merge identical files on disk | ✅ |  |  |  |  |  |  |  |
| Incomplete folder or file suffix | ✅ | ✅ | ✅ | ✅ | 🟡 | 🟡 | ✅ | Either or both, on any drive. |
| Rename a torrent, its files, and folders | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ | While it seeds. |
| Stop before the disk is full | ✅ |  | 🟡 |  |  | ✅ | ✅ | Downloads wait for room. Seeding goes on. |
| Skip files by pattern on every add | 🟡 | ✅ | ✅ |  |  |  | ✅ | In rules. To do: for every add. |
| Add or strip the top folder | ⬜ | ✅ | ✅ |  |  |  | ✅ |  |
| Preallocate files | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | Files are sparse. |
| **Limits and queue** |  |  |  |  |  |  |  |  |
| Global and per-torrent speed limits | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Limits for a group of torrents | ✅ |  | 🟡 | ✅ | ✅ | ✅ | ✅ |  |
| Queue that skips slow torrents | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 | ✅ |  |
| Stop at a ratio or seeding time | ✅ | ✅ | ✅ | 🟡 | 🟡 | ✅ | ✅ |  |
| Alternative speeds and a weekly schedule | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Force start (skip the queue) | ✅ | ✅ | ✅ | ✅ |  |  | ✅ |  |
| Stop after idle seeding | ⬜ | ✅ | ✅ | ✅ |  |  |  |  |
| **Organising** |  |  |  |  |  |  |  |  |
| Labels or categories | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Filter by state, label, and tracker | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | Exclusions too. |
| Edit many torrents at once | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Several tags per torrent | ✅ | ✅ | ✅ | ✅ |  |  | ✅ | Next to the one label. The qBittorrent layer still keeps its clients' tags apart. |
| Saved filters or a query language | ⬜ |  | ✅ |  |  |  | ✅ |  |
| **Adding and automation** |  |  |  |  |  |  |  |  |
| RSS with download rules | ✅ | ✅ | ✅ |  | 🧩 | ✅ | ✅ |  |
| Keep the latest release, retire the old | ✅ |  | 🟡 |  |  |  | 🟡 | Rules, with signed channels to other servers. |
| Plugins limited to approved permissions | ✅ | 🟡 | 🟡 |  |  |  |  | TypeScript, each in its own sandbox. |
| Add from a `.torrent` URL | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | The server downloads it, from public addresses only. |
| Watch folder | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Announce now | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Run a program when added or finished | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |  |
| Email, chat, or push notifications | 🟡 | ✅ | ✅ | 🟡 | ✅ | ✅ |  | Desktop notifications from the app; ntfy, email, Discord, and webhooks through a plugin. |
| Built-in torrent search | ⬜ | ✅ | ✅ |  |  | ✅ | ✅ |  |
| Create torrents | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | The creator (v1, v2, and hybrid) is written. To do: API and UI. |
| Export the `.torrent` or magnet | 🟡 | ✅ | ✅ | 🟡 | 🟡 | ✅ |  | Magnet links. |
| Add trackers to every new torrent | ✅ | ✅ | ✅ | ✅ |  | ✅ | ✅ |  |
| Clean up by rules | 🟡 | 🟡 | ✅ | 🟡 | 🟡 | ✅ | ✅ | Seeding limits, and rules that retire old releases. |
| Unpack archives | ⬜ | 🟡 | 🟡 |  | ✅ | ✅ |  |  |
| Cross-seed search | 🟡 |  | ✅ |  |  |  |  | Through cross-seed, using the qBittorrent layer. |
| Import from other clients | ✅ |  | ✅ |  |  |  |  | Deluge, qBittorrent, Transmission, rTorrent, µTorrent, and BitTorrent. |
| **Remote use** |  |  |  |  |  |  |  |  |
| Headless daemon | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 |  |
| Web UI included | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 🧩 |  |
| Desktop app that controls a server | ✅ |  |  | ✅ | ✅ |  |  |  |
| Several users with roles | ✅ |  |  |  | 🟡 | 🟡 |  |  |
| Separate setups in one daemon | ✅ |  | 🟡 |  |  | 🟡 |  |  |
| Passkey or single sign-on | ✅ |  | 🟡 |  |  |  |  | Passkeys. |
| HTTPS built in | ✅ | ✅ | 🟡 |  | ✅ |  |  | With automatic certificates (ACME). |
| API tokens | ✅ | ✅ | ✅ | 🟡 | 🟡 | 🟡 | 🧩 |  |
| Web UI that fits a phone | ✅ |  | ✅ | ✅ |  | ✅ | 🧩 |  |
| Sonarr, Radarr, and autobrr | 🟡 | ✅ | ✅ | ✅ | ✅ | ✅ |  | Through the qBittorrent layer. To do: recheck, announce, rename, and move. |
| Phone apps | ⬜ | 🧩 | 🧩 | 🧩 | 🧩 | 🧩 | ✅ | Untested through the qBittorrent layer. |
| Command line or terminal control | ⬜ |  | 🟡 | ✅ | ✅ | ✅ | ✅ | Import, update, and device registration only. |
| Works under a URL sub-path | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ |  |  |
| API reference | 🟡 | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 | Described in [`architecture.md`](architecture.md). To do: an OpenAPI document. |
| **Seeing what's going on** |  |  |  |  |  |  |  |  |
| Port test | ✅ | 🟡 | 🟡 | ✅ | ✅ | ✅ | ✅ | From real incoming traffic, or on request. |
| Piece map | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Peer countries | ⬜ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Speed history | 🟡 | ✅ | ✅ |  | ✅ | ✅ | ✅ | Since the page was opened. |
| All-time totals for the client | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | Per torrent. |
| Log viewer | ⬜ | ✅ | ✅ | 🟡 |  | ✅ | ✅ | Plugin logs. |
| Prometheus metrics | ⬜ | 🧩 | ✅ | 🧩 | 🧩 | 🧩 |  |  |
| MCP server | ⬜ |  | ✅ |  |  |  |  |  |
| **Media** |  |  |  |  |  |  |  |  |
| Download finished files in the web UI | 🟡 | ✅ | ✅ |  |  | ✅ | 🧩 | Links to a web server you already run. |
| Stream while downloading | 🟡 | 🟡 | 🟡 |  | 🧩 |  | ✅ | Files can download in order. To do: serve them to a player. |
| Media server for TVs (DLNA) | ⬜ |  |  |  |  |  | 🧩 |  |
| **Platform** |  |  |  |  |  |  |  |  |
| Windows, macOS, and Linux | ✅ | ✅ | ✅ | ✅ |  | 🟡 | ✅ |  |
| Official Docker image | ✅ | ✅ | ✅ |  |  |  |  |  |
| Signed self-update | ✅ | 🟡 | 🟡 |  |  |  |  |  |
| Interface in other languages | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| In distro, Homebrew, or NAS stores | ⬜ | ✅ | 🟡 | ✅ | ✅ | ✅ | ✅ |  |
