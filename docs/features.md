# Feature coverage

What people expect from a BitTorrent client, and how much of it apitorrent has. The goal is
to match what people love in the clients they use today, and to add a few new things.

✅ yes · 🟡 partly · 🧩 with a separate plugin or app · ⬜ not in apitorrent yet

A blank means we haven't confirmed it; corrections are welcome. "Covered" is how many of a
client's ✅ and 🧩 features apitorrent fully has. Notes are about apitorrent unless they name
another client. Last checked 2026-12-19: qBittorrent 5.3.1,
qui 1.39.0, Transmission 4.1.5, Deluge 2.2, rTorrent 0.16.30, ruTorrent 5.3.29, and
BiglyBT 4.2.

| Feature | apitorrent | qBittorrent | qBittorrent<br>+ qui | Transmission | Deluge | rTorrent<br>+ ruTorrent | BiglyBT | Notes |
|---|:-:|:-:|:-:|:-:|:-:|:-:|:-:|---|
| **Covered** | **64%**<br>62/96 | **67%**<br>48/71 | **64%**<br>50/77 | **77%**<br>38/49 | **69%**<br>41/59 | **63%**<br>35/55 | **68%**<br>49/72 |  |
| **Protocol and network** |  |  |  |  |  |  |  |  |
| BitTorrent v2 and hybrid torrents | ✅ | ✅ | ✅ | 🟡 | ✅ |  | ✅ |  |
| uTP | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Peer encryption (MSE) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| DHT and peer exchange | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Local peer discovery | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| NAT holepunching | ✅ | ✅ | ✅ |  | ✅ |  | ✅ |  |
| Web seeds | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Super-seeding | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| UPnP and NAT-PMP port forwarding | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| IPv6 | ✅ | ✅ | ✅ | ✅ |  | ✅ | ✅ |  |
| SOCKS5 or HTTP proxy for peers | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Bind to a network interface (VPN) | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | ✅ | Everything torrents send and receive, DNS too. While the interface is down, torrents stop instead of using another one, the UI says why, and they resume without a restart. |
| IP blocklist | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | From a file or a URL, refreshed on its own. The last good list stays when a refresh fails. |
| Ban a peer | ✅ | ✅ | ✅ |  |  | ✅ | ✅ |  |
| I2P | ⬜ | ✅ | ✅ |  | ✅ |  | 🧩 |  |
| WebTorrent peers | ⬜ | 🟡 | 🟡 |  |  |  | 🧩 | In qBittorrent, depends on the build. |
| SSL torrents | ⬜ | ✅ | ✅ |  | ✅ |  |  |  |
| Add a peer by hand | ⬜ | ✅ | ✅ |  | ✅ | ✅ | ✅ | Built into the engine. To do: API and UI. |
| **Files and disk** |  |  |  |  |  |  |  |  |
| Choose files, with priorities | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Choose files before a torrent starts | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ |  |
| Download in order | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ | Per file. |
| First and last pieces first | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Move when complete | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | ✅ | Per torrent or per file, with patterns. |
| Reuse files other torrents already have | ✅ |  | ✅ |  |  |  | 🟡 | By linking them, or piece by piece between running torrents. |
| Merge identical files on disk | ✅ |  |  |  |  |  |  |  |
| Incomplete folder or file suffix | ✅ | ✅ | ✅ | ✅ | 🟡 | 🟡 | ✅ | Either or both, on any drive. |
| Rename a torrent, its files, and folders | ✅ | ✅ | ✅ | ✅ | ✅ |  | ✅ | While it seeds. |
| Recheck files | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Stop before the disk is full | ✅ |  | 🟡 |  |  | ✅ | ✅ | Downloads wait for room. Seeding goes on. |
| Find files that belong to no torrent | ⬜ |  | ✅ |  |  |  |  |  |
| Delete files to the trash | ⬜ | ✅ |  |  |  |  | ✅ |  |
| Skip files by pattern on every add | 🟡 | ✅ | ✅ |  |  |  | ✅ | In rules. To do: for every add. |
| Add or strip the top folder | ⬜ | ✅ | ✅ |  |  |  | ✅ |  |
| Preallocate files | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | Files are sparse: they take up space as they download. |
| **Limits and queue** |  |  |  |  |  |  |  |  |
| Global and per-torrent speed limits | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Connection and upload slot limits | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Limits for a group of torrents | ✅ | 🟡 | 🟡 | ✅ | ✅ | ✅ | ✅ | In qBittorrent, share limits for a category. |
| Queue that skips slow torrents | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 | ✅ |  |
| Stop at a ratio or seeding time | ✅ | ✅ | ✅ | 🟡 | 🟡 | ✅ | ✅ |  |
| Alternative speeds and a weekly schedule | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Force start (skip the queue) | ✅ | ✅ | ✅ | ✅ |  |  | ✅ |  |
| Stop after idle seeding | ⬜ | ✅ | ✅ | ✅ |  |  |  |  |
| **Organizing** |  |  |  |  |  |  |  |  |
| Labels or categories | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Download folder for each label or category | ✅ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Filter by state, label, and tracker | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | Exclusions too. |
| Edit many torrents at once | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Several tags per torrent | ✅ | ✅ | ✅ | ✅ |  |  | ✅ | Next to the one label. |
| Saved filters or a query language | ⬜ |  | ✅ |  |  |  | ✅ |  |
| **Adding and automation** |  |  |  |  |  |  |  |  |
| RSS with download rules | ✅ | ✅ | ✅ |  | 🧩 | ✅ | ✅ |  |
| Keep the latest release, retire the old | ✅ |  | 🟡 |  |  |  | 🟡 | With rules, and signed feeds that other servers can follow. |
| Plugins limited to approved permissions | ✅ |  |  |  |  |  |  | TypeScript, each in its own sandbox. |
| Add from a `.torrent` URL | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | The server downloads it. Addresses on its own network are refused. |
| Watch folder | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Announce now | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Edit a torrent's trackers | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | For many torrents at once, too. |
| Run a program when added or finished | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 🧩 |  |
| Email, chat, or push notifications | 🟡 | ✅ | ✅ | 🟡 | ✅ | ✅ |  | Desktop notifications from the app; ntfy, email, Discord, and webhooks through a plugin. |
| Built-in torrent search | ⬜ | ✅ | ✅ |  |  | ✅ | ✅ |  |
| Create torrents | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | From files on the server: v1, v2, or hybrid, seeded where they are. |
| Export the `.torrent` or magnet | 🟡 | ✅ | ✅ | 🟡 | 🟡 | ✅ | ✅ | Magnet links, and the `.torrent` of a torrent you just created. To do: the `.torrent` of any torrent in the list. |
| Add trackers to every new torrent | ✅ | ✅ | ✅ | ✅ |  | ✅ | ✅ |  |
| Clean up by rules | 🟡 | 🟡 | ✅ | 🟡 | 🟡 | ✅ | ✅ | Seeding limits, and rules that retire old releases. |
| Unpack archives | ⬜ |  |  |  | ✅ | ✅ |  |  |
| Cross-seed search | 🟡 |  | ✅ |  |  |  |  | Through cross-seed, using the qBittorrent-compatible API. |
| Import from other clients | ✅ |  | ✅ |  |  |  |  | Deluge, qBittorrent, Transmission, rTorrent, BiglyBT, Vuze, µTorrent, and BitTorrent. One click for a client found on the server. |
| **Remote use** |  |  |  |  |  |  |  |  |
| Headless daemon | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 |  |
| Web UI included | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 🧩 |  |
| Desktop app that controls a server | ✅ |  |  | ✅ | ✅ |  |  |  |
| Several users with roles | ✅ |  |  |  | 🟡 | 🟡 |  |  |
| Several separate instances in one daemon | ✅ |  | 🟡 |  |  | 🟡 |  |  |
| Passkey or single sign-on | ✅ |  | 🟡 |  |  |  |  | Passkeys. |
| HTTPS built in | ✅ | ✅ | 🟡 |  | ✅ |  |  | With automatic certificates (ACME). qui is made to run behind an HTTPS proxy. |
| API tokens | ✅ | ✅ | ✅ | 🟡 | 🟡 | 🟡 | 🧩 |  |
| Web UI that fits a phone | ✅ |  | ✅ | ✅ |  | ✅ | 🧩 |  |
| Sonarr, Radarr, and autobrr | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  | Through the qBittorrent-compatible API. |
| Phone apps | ⬜ | 🧩 | 🧩 | 🧩 | 🧩 | 🧩 | ✅ | Through the qBittorrent-compatible API. Not yet tested with phone apps. |
| Command line or terminal control | ⬜ |  | 🟡 | ✅ | ✅ | ✅ | ✅ | The command line imports, updates, and pairs desktop apps. To do: control torrents. |
| Works under a URL sub-path | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ |  |  |
| API reference | 🟡 | ✅ | ✅ | ✅ | ✅ | ✅ | 🟡 | Described in [`architecture.md`](architecture.md). To do: an OpenAPI document. |
| Back up and restore torrents | ⬜ |  | ✅ |  |  |  |  |  |
| **Seeing what's going on** |  |  |  |  |  |  |  |  |
| Port test | ✅ | 🟡 | 🟡 | ✅ | ✅ | ✅ | ✅ | From real incoming traffic, or on request. |
| Piece map | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Peer countries | ⬜ | ✅ | ✅ |  | ✅ | ✅ | ✅ |  |
| Speed history | 🟡 | ✅ | ✅ |  | ✅ | ✅ | ✅ | Since the page was opened. |
| All-time totals for the client | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | For each torrent. To do: for the whole client. |
| Log viewer | ⬜ | ✅ | ✅ | 🟡 |  | ✅ | ✅ | For plugins. To do: for everything else. |
| Prometheus metrics | ⬜ | 🧩 | ✅ | 🧩 | 🧩 | 🧩 |  |  |
| MCP server | ⬜ |  | ✅ |  |  |  |  |  |
| **Media** |  |  |  |  |  |  |  |  |
| Download finished files in the web UI | 🟡 | ✅ | ✅ |  |  | ✅ | 🧩 | Links to a web server you already run. To do: direct downloads. |
| Stream while downloading | 🟡 | 🟡 | 🟡 |  | 🧩 |  | ✅ | Files can download in order. To do: serve them to a player. |
| Media server for TVs (DLNA) | ⬜ |  |  |  |  |  | 🧩 |  |
| **Platform** |  |  |  |  |  |  |  |  |
| Windows, macOS, and Linux | ✅ | ✅ | ✅ | ✅ |  | 🟡 | ✅ |  |
| Official Docker image | ✅ | ✅ | ✅ |  |  |  |  |  |
| Signed self-update | ✅ |  | 🟡 |  |  |  | ✅ |  |
| Interface in other languages | ⬜ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |  |
| Linux distro, Homebrew, or NAS packages | ⬜ | ✅ | 🟡 | ✅ | ✅ | ✅ | ✅ |  |

When a feature lands, change its row in the same commit and run `bun run features` to count
the "Covered" row again.
