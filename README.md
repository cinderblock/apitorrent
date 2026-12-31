# apitorrent

A download client for your seedbox or home server: BitTorrent, files from links, and Usenet, in
one list and one queue. It takes the best ideas from the BitTorrent clients people already love
(Deluge, qBittorrent, Transmission, and others) and builds on them, with features of its own
for the communities that use them. It has its own Rust engine, a native desktop app, a full
web UI with passkey sign-in, and sandboxed TypeScript plugins.

> **Status: early development.** The engine downloads and seeds v1, v2 and hybrid
> torrents from `.torrent` files and magnet links, finds peers through HTTP, HTTPS, UDP, and
> WebSocket trackers, the DHT, local discovery and peer exchange, over TCP, uTP, or WebRTC with
> optional encryption, and can be driven from the web UI, with passkey sign-in, or from the desktop
> app (a thin client to a daemon, or the engine built in). Sandboxed TypeScript plugins
> run inside the daemon (RSS feeds, a qBittorrent Web API layer, and more). Don't point it at
> anything you care about yet. See
> [`plans/apitorrent-bootstrap.md`](plans/apitorrent-bootstrap.md) for progress,
> [`docs/features.md`](docs/features.md) for feature coverage, and
> [`docs/architecture.md`](docs/architecture.md) for the design.

## Highlights

Most of this is built.

- **Its own Rust engine.** BitTorrent v1, v2 and hybrid torrents, uTP, DHT, PEX, LSD,
  encryption and webseeds. The protocol core is deterministic, so it can be tested by
  simulation.
- **On the network interfaces you choose.** Pick one or more in Settings → Network, such as a
  VPN, to keep torrent traffic on them: peers, the DHT, trackers, web seeds, and DNS lookups.
  Torrents use every main interface at once, and a backup only while no main one is up. If
  none can be used, torrents stop instead of using another connection, and the status bar says
  why. They resume without a restart when one is available again. Each space can have its own
  interfaces, and the web UI has a separate setting, so you can still reach it while the
  torrents' interfaces are down. On Linux this needs kernel 5.7 or newer, or the `CAP_NET_RAW`
  capability.
- **Through a proxy, if you like.** Peers, web seeds and trackers can go through a SOCKS4,
  SOCKS5 or HTTP proxy (Settings → Network → Proxy), with or without a password, with
  host names resolved by the proxy. UDP trackers go through SOCKS5 too. Force proxy turns
  off everything that can't go through it: incoming connections, DHT, local discovery,
  uTP, and UPnP and NAT-PMP port forwarding. The password is write-only: the API never sends it back.
  When trackers go through the proxy, feeds, files from links, Usenet, the blocklist, and what plugins fetch or email do too.
- **You choose the way of each connection, and see it.** The connections to a proxy and to an I2P
  router on another computer go the way torrents do, or over a network interface of their own, or
  directly. Settings → Network has a diagram of what goes through what, with addresses, and it
  marks what can't connect. Nothing switches to another way by itself.
- **Peers in web browsers.** For torrents with a WebSocket tracker (`ws://` or `wss://`),
  apitorrent also exchanges data with WebTorrent peers in web browsers, over WebRTC. Those
  trackers and peers see your IP address, as with any other tracker or peer. WebTorrent is on
  by default, isn't used while a proxy is set, and can be turned off in Settings → Network →
  WebTorrent. No STUN server is used unless you enter one; if you do, it sees your IP address.
- **Over I2P, if you run a router.** Torrents can use I2P, an anonymous network, through an I2P
  router you already run, such as i2pd or the Java I2P router (Settings → Network → I2P). A
  torrent on I2P only uses no Internet trackers, peers, DHT, local peer discovery, or web seeds.
  Its peers and trackers see an I2P address instead of your IP address, and apitorrent doesn't
  tell them which client it is. If the router can't be reached, the torrent waits and says why.
  It never switches to the Internet. New torrents whose trackers are all on I2P start this way,
  and you can choose for each torrent. One can also be on both networks: that can find more
  peers, but doesn't hide your IP address. Magnet links on I2P need a tracker or a peer you add,
  since I2P's own DHT isn't supported.
- **One API for everything.** The web UI, desktop app, CLI and plugins all use it, and it
  has an OpenAPI reference: [`docs/openapi.json`](docs/openapi.json), or
  `/api/v1/openapi.json` on your own server. The desktop app embeds the engine, or acts as a
  thin client to a headless daemon. Path mappings open remote download folders in your file
  manager.
- **From the command line too.** `apitorrent` lists, adds, and controls downloads on a server
  here or elsewhere, with tables for people and JSON for scripts. See
  [From the command line](#from-the-command-line).
- **Secure by default.**
  - Passkey login.
  - Strict TLS: a certificate is trusted through a CA or a key pinned at pairing, never
    accepted unverified.
  - Plugins are sandboxed and get only the capabilities you grant them.
  - Signed updates: the daemon and the desktop app install only builds signed with
    apitorrent's key, never an older version, and only when you say so.
- **Skipped files stay out of your folders.** A deselected file is never in the save
  directory, not even partly: bytes it shares with wanted files go to an internal part
  store, and a file deselected after downloading moves to a held area (or is deleted), so
  selecting it again needs no download.
- **Files in order, watched while they download, moved when done.** A torrent's files can
  download in an order (by name, by size, or the torrent's own): a strong preference,
  not a rule, so peers without the first file's pieces still supply the next ones. A
  file marked "download in order" comes front to back, its start and end first (where
  players look for a video's header and index), so it can be played as it arrives.
  "First and last pieces first" fetches every wanted file's ends early, for previews. A
  completed file can move on its own (to a public folder, say) before the rest of its
  torrent is done, or every file once the whole torrent is, by patterns such as
  `*.mkv`; it keeps seeding from where it went. Set for the server, a space, a group, or
  one torrent. It applies to torrents that complete afterward; finished ones move only when
  you ask.
- **Limits that nest.** Rates, connections and memory are capped for the whole session,
  for groups of torrents (chosen by label), and per torrent. A second pair of speed limits
  for the whole session takes over on a weekly schedule or at the flip of a switch. A
  Deluge-style queue limits how many torrents download and seed at once, and can let slow
  torrents stop holding a slot. "Force start" runs a torrent even when the queue's limits
  would make it wait.
  Seeding stops at a ratio, a seeding time, or a time without uploading (for everything, a
  group, or one torrent), then pauses or removes the torrent. A torrent can have its own
  number of upload slots, and the first seed of a new torrent can super-seed (BEP 16): peers
  see a piece or two at a time, so the first full copy gets out with less upload.
- **Add from anywhere.** Drop `.torrent` or `.nzb` files, or paste magnet links and links to
  torrents or files. Watch folders on the server, network drives included, add the
  `.torrent`, `.magnet`, and `.nzb` files put in them, each with its own label, tags, download
  folder, and other options. You can also add a list of trackers to every new torrent;
  private torrents never get it.
- **Download files from links.** Paste an HTTP or HTTPS link to any file. It shares the queue
  and speed limits with your torrents, or uses separate limits for files from links. After a lost
  connection or a restart, the download resumes where it stopped if the server supports it, and
  starts over if the file has changed. For servers that need you to sign in, provide a username
  and password, a bearer token, a header, or cookies. You can save those credentials for later
  downloads from the same server, and they are sent only to that server. See
  [Files from links](#files-from-links).
- **Download from Usenet.** Add an `.nzb` file, or a link to one, and apitorrent downloads what it
  lists from the Usenet servers you set up, over encrypted connections. Every part is checked, and
  backup servers fill in what your main one doesn't have. Damaged files are repaired with PAR2, and
  archives are unpacked. See [Usenet](#usenet).
- **Create torrents.** Pick a file or folder on the server to get a `.torrent` file and a
  magnet link: v1, v2, or hybrid, with tracker tiers and web seeds. Hashing runs in the
  background. Then seed the files from where they are, without copying them. You can save the
  `.torrent` file of any torrent in the list, or of several at once.
- **Make a pack.** Right-click any episode of a season to combine its episodes into one
  torrent. apitorrent finds the other episodes of the same release, points out any that are
  missing, and suggests the name and trackers. The files are hard-linked, so the pack takes
  no extra disk space and the original torrents keep seeding. You can also select any group
  of torrents and pack them together.
- **A label and any number of tags.** A torrent's label sets its group and the folder for
  new torrents. Tags only describe a torrent, so it can have many. Filter the list by label
  and tags: click a tag in the sidebar, Ctrl+click another to require both, or Alt+click to
  exclude one.
- **Saved filters.** Save your current filters and search under a name, and bring them back from
  the sidebar. Saved filters are yours alone and stored on the server, so they are there on your
  phone too.
- **Edit many torrents at once.** Select torrents (a checkbox per row, or Ctrl- and
  Shift-click) and Edit sets their label, tags (add and remove), rate and connection limits, seed limits,
  trackers (add, remove, replace a URL), deselected-file policy and location for all of
  them, showing where they differ. Moving files runs in the background, one torrent at a
  time, and keeps what was downloaded. Recheck verifies the files on disk again.
- **Leave out the files you never want.** Patterns such as `*.nfo` or `**/Sample/**` skip files in
  every new torrent, however it is added. The Add dialog shows what is skipped and why, and one
  click brings a file back. You can also choose whether each torrent gets a folder of its own.
- **Files where you want them.** Rename a torrent, its files, and its folders while it
  seeds. Unfinished files can have a folder of their own, a `.part` ending, or both, until
  the torrent is done. Completed files can move elsewhere, even to another drive. If the
  server stops halfway through a move, it picks up where it left off, and it never replaces
  a file that is already there. Set how much space to keep free on each disk: downloads
  wait when space runs low, while seeding continues. It can also reserve disk
  space for a torrent before downloading, so you know immediately whether it fits.
- **Archives that open like folders.** The Files tab lists the files in a torrent's RAR (including
  multi-part), ZIP, 7z, and tar archives, often while they are still downloading. Play a file,
  download it, or share a link to it, even if the archive has a password. Files are unpacked as
  they are read, so nothing takes up space twice. In uncompressed archives, you can download only
  the files you want. On Linux, media servers can read them too, through
  [a read-only folder](#a-folder-for-media-servers).
- **On your TV.** Turn on the [media server](#on-your-tv-dlna) (DLNA), and TVs, consoles, and players on
  your network can browse and play the films, music, and pictures you share, even while they
  download. Films, shows, seasons, and episodes can have covers. It can also show the shared media of
  your other apitorrent servers, such as a seedbox. It is off until you turn it on.
- **Archives, unpacked.** If you want unpacked copies on disk, RAR, ZIP, and 7z archives can also
  unpack automatically when a torrent finishes: for every torrent, for a label group, or for one torrent. Each
  archive unpacks into a new folder, next to it or inside a folder you choose. The archives stay,
  so the torrent keeps seeding. Nothing that is already there is replaced. No other program is
  needed.
- **A trash for removed files.** Remove a torrent and keep its files, delete them for good, or
  move them to a trash folder on the same drive. Settings shows what is in the trash and how
  much space it takes. Put files back, empty the trash, or have old files deleted after a set
  number of days. The desktop app uses the Recycle Bin on Windows and the Trash on macOS. Files
  used by another torrent in apitorrent stay. Settings can also find files that no torrent uses,
  so you can choose which ones go to the trash.
- **Backups.** One file holds everything the server keeps, so that a new one can take over:
  torrents (progress, labels, tags, and limits), other downloads, spaces, settings, users with
  their sessions, API tokens, and paired devices, automation rules, channels, and subscriptions,
  plugins with their settings and data, Usenet and media servers, saved filters, and transfer
  history. If you choose, it has the sign-in log and the list of what is in the trash too. Make
  one in Settings, or have the server make one every few days and choose how many to keep.
- **Restore what you choose.** Before a restore, apitorrent shows what it would add and change. If
  your files are in other folders now, say where, and torrents keep seeding from there. Torrents
  and downloads whose files are missing or changed come back paused. Restoring never removes
  anything, and never changes your downloaded files. Users, their sessions, the sign-in log, and the
  trash list are added, and settings are replaced, only if you choose to. Automation rules come back
  turned off, and new plugins wait for your approval. Not in a backup: the downloaded files
  themselves, the server's HTTPS certificate and SSH keys, imports and file moves in progress, and which clients
  it keeps importing from.
- **Encrypted backups.** A backup has passwords, tracker passkeys, private keys, and API tokens for
  other servers, plus hashes of your users' passwords, sessions, and API tokens. Encrypt it with a
  passphrase, or make one without secrets, users, and plugin settings and data. Encrypted backups
  are standard [age](https://age-encryption.org) files, so `age -d` opens them without apitorrent
  too. Nobody can open one without its passphrase, so keep a copy of the passphrase somewhere other
  than the server.
- **See every piece.** A torrent's Pieces tab maps which pieces are here, downloading, or
  missing, and how many connected peers have the missing ones. It updates live, and stays fast
  at 100,000 pieces.
- **Add peers manually.** Paste IPv4, IPv6, or I2P peer addresses, and see whether each one connected,
  or why it didn't. Your blocklist, proxy, and connection limits still apply. Private torrents
  take peers only from their trackers.
- **SSL torrents.** Some publishers share torrents only with people they give a certificate to. Add
  your certificate and private key when you add the torrent, or later in its details. Every
  connection to its peers is then encrypted, and both sides show a certificate from that publisher.
  If yours is missing, expired, or for another torrent, apitorrent tells you why and doesn't
  connect. The server never shows the private key again. SSL torrents use the same port as other
  torrents.
- **See which country peers are in.** The server looks it up in a local database, so peers'
  addresses aren't sent anywhere. It uses DB-IP's free database, updated while you use it, or a
  file you supply, and you can switch it off.
  [IP Geolocation by DB-IP](https://db-ip.com).
- **Speeds and totals that last.** The server records transfer speeds over the last day, week,
  month, year, and longer, and all-time totals for each space and the whole server. Removing a
  torrent doesn't reduce the totals. Click the speeds to see them.
- **See what the server is doing.** Server admins can read the server's log live in Settings,
  filter it by level or words, and download it. Passwords, tokens, and tracker passkeys are left
  out.
- **Knows whether peers can reach it.** The peer port takes IPv4 and IPv6 peers, over TCP
  and uTP, on one port number. The status bar says whether that port is open,
  judged from connections that come in on their own (over TCP and uTP, and DHT queries
  from nodes it never contacted). For an answer right away, a button has the daemon ask
  Transmission's port test or ifconfig.co to connect back, over IPv4 and IPv6. It shows
  the public address that peers, DHT nodes and trackers see, and notices when another NAT
  sits in front of the router, where a port forward on the router can't help.
- **Bad peers are banned on evidence.** Corrupt data is traced to the peer that sent it,
  block by block, before anyone is banned. An IP blocklist loads from a file or a URL,
  in the common formats, and refreshes on its own. Plugins can supply more lists.
- **A content library.** A new torrent reuses files other torrents already have (hard
  links, so no extra space), instead of downloading them again. A season pack picks up
  the single episodes you have; they keep seeding until their tracker drops them, then
  retire on their own. With a plugin for its tracker, apitorrent can tell when a torrent
  was dropped, and download the pack or the newer version that replaced it.
  Torrents running at the same time share too: two downloading the same file download it
  once, and a file one finishes is linked into another still waiting for it. Each file
  shows where its bytes came from. Library folders (a media folder you already have) are candidates too, read
  but never changed, and identical files that were downloaded separately are merged
  into links to free the space, soon after a torrent finishes. Files of imported torrents
  are only reported until you say to merge them. Shared files are copy-on-write, so one torrent never changes another's data.
- **Cross-seeding.** Seed what you have on your other trackers too. apitorrent searches your
  indexers for torrents with the same files, links the files you have, checks them, and seeds
  complete matches without downloading the data again. Search for one torrent from its menu, or
  turn on the paced automatic search for finished torrents. [More about it](#cross-seeding).
- **Automation.** Plugins watch sources such as feeds and Ubuntu releases and offer what
  they find. Rules decide what to fetch (the latest N, with a label, tags, a folder, and
  only the files you want) and what to retire, keep a stable "latest" path, and signed channels push
  it to your other servers.
- **Spaces.** One daemon can be several separate setups, each with its own storage,
  limits, labels, tags, rules, plugin settings, and members, behind one peer port. The same
  torrent in two spaces is downloaded once and seeded as one swarm; each space keeps its
  own files and its own tracker statistics.
- **Bringing your torrents along.** Import from Deluge, qBittorrent, Transmission,
  rTorrent (and ruTorrent), BiglyBT, Vuze, µTorrent, and BitTorrent: torrents keep their
  files, progress, labels, queue order, limits, and totals, with no rehash and no
  re-download. apitorrent finds the clients on the server and brings one over with a click:
  what ran there runs here, and what was stopped stays stopped. A wizard has the options and
  filters. Moving to a new server? It copies the files over SSH too, and checks every piece.
  Move a few torrents at a time if you like: each one stops in the other client before it
  starts here. Two installations can become two spaces.
- **In your language.** English, German, Spanish, French, Brazilian Portuguese, Russian,
  Arabic, and Simplified Chinese, on the command line too. The translations are machine-made, and
  [corrections are welcome](docs/translating.md).
- **Tells you when something happens.** A plugin sends a message through ntfy, email,
  Telegram, Slack, Pushover, Gotify, Discord, or a webhook when a torrent is added, finishes,
  or has an error. The server can also run a program of yours when one is added or finishes.
- **qBittorrent Web API compatibility** (a plugin), so Sonarr, Radarr, Prowlarr, autobrr,
  cross-seed, and phone apps for qBittorrent work unchanged, signing in with apitorrent API
  tokens. Another plugin speaks **SABnzbd's API**, for Usenet downloads from
  Sonarr, Radarr, and Prowlarr.

## Installing

**The desktop app**: the installers on the [latest
release](https://github.com/cinderblock/apitorrent/releases/latest) (`.exe`/`.msi`,
`.dmg`, `.deb`/`.rpm`/`.AppImage`). It runs the engine itself, or connects to a daemon.

**The daemon on a Linux server**, as a systemd service:

```sh
curl -fsSL https://github.com/cinderblock/apitorrent/releases/latest/download/install.sh | sudo sh
```

It installs `apitorrentd` in `/opt/apitorrent` and the command `apitorrent`, keeps its data in `/var/lib/apitorrent`,
runs it as a new system user `apitorrent`, starts it, and prints the link for creating
the first admin. Settings go in `/etc/apitorrent/apitorrentd.env` (any `APITORRENT_*`
variable from `apitorrentd --help`). The API stays on `127.0.0.1:8742`: open it through
an SSH tunnel, `ssh -L 8742:localhost:8742 your-server`, at `http://localhost:8742`
(passkeys work there), and point the desktop app at the same address. To reach it
without a tunnel, see "Reaching it from other machines" below.

- `--user deluge` runs it as an existing user instead. Moving from Deluge, use Deluge's
  user: apitorrent then reads Deluge's config and shares its files.
- `--data-dir`, `--download-dir`, `--version vX.Y.Z`, `--binary ./apitorrentd` (a build
  of your own); `--uninstall` removes the program and keeps the data. `--help` lists
  them all.
- `--remote` listens on all addresses with built-in HTTPS (a self-signed certificate;
  the desktop app pins its key by the code the installer prints), so the app connects
  without a tunnel.
- It updates itself (Settings → Updates). Running the script again also upgrades, and
  keeps the choices made the first time.

**With apt**, on Debian or Ubuntu:

```sh
sudo curl -fsSLo /usr/share/keyrings/apitorrent.asc https://cinderblock.github.io/apitorrent/key.asc
sudo curl -fsSLo /etc/apt/sources.list.d/apitorrent.sources https://cinderblock.github.io/apitorrent/apitorrent.sources
sudo apt update && sudo apt install apitorrentd
```

**With dnf**, on Fedora, RHEL, Rocky Linux, or AlmaLinux:

```sh
sudo curl -fsSLo /etc/yum.repos.d/apitorrent.repo https://cinderblock.github.io/apitorrent/apitorrent.repo
sudo dnf install apitorrentd
sudo systemctl enable --now apitorrentd
```

`sudo cat /var/lib/apitorrent/setup-token` shows the setup token for creating the first admin.
[More about the packages](packaging/linux/README.md): settings, running as another user, and upgrades.

**With Homebrew**, on Linux or a Mac with Apple silicon:

```sh
brew tap cinderblock/apitorrent https://github.com/cinderblock/apitorrent
brew install cinderblock/apitorrent/apitorrentd         # the daemon
brew install --cask cinderblock/apitorrent/apitorrent   # the desktop app, on a Mac
```

`brew services start apitorrentd` starts the daemon now and at login. `brew info apitorrentd` says where the setup token
is: enter it at `http://localhost:8742/setup`, or in the desktop app, to create the first admin.

**On a NAS** (Synology, Unraid, TrueNAS, or QNAP): [step by step](packaging/nas/README.md), with a file for each.

Elsewhere, run the `apitorrentd` executable from the release directly.

### Docker

The daemon, with the web UI and the first-party plugins, is the image
`ghcr.io/cinderblock/apitorrent` (amd64 and arm64):

```sh
docker run -d --name apitorrent --restart unless-stopped \
  -p 127.0.0.1:8742:8742 \
  -p 28742:28742/tcp -p 28742:28742/udp -p 28743:28743/udp \
  -v apitorrent-config:/config -v /srv/torrents:/downloads \
  ghcr.io/cinderblock/apitorrent:latest
```

Or with Compose, as `compose.yaml`, then `docker compose up -d`:

```yaml
services:
  apitorrent:
    image: ghcr.io/cinderblock/apitorrent:latest
    restart: unless-stopped
    ports:
      - "127.0.0.1:8742:8742" # web UI and API, this machine only
      - "28742:28742/tcp"     # peers
      - "28742:28742/udp"     # peers over uTP
      - "28743:28743/udp"     # DHT
    volumes:
      - config:/config              # database and state
      - /srv/torrents:/downloads    # downloads
volumes:
  config:
```

- **First admin**: `docker logs apitorrent` shows the setup link,
  `http://localhost:8742/setup#token=…`. Open it on the Docker host, or from another
  computer through `ssh -L 8742:localhost:8742 your-server` (passkeys work on
  `localhost`). Or give the token to the desktop app ("Register with a token"). Later
  devices: `docker exec apitorrent apitorrentd register-device [--user NAME]`.
- **The UI** is at `http://localhost:8742` on the host. Inside the container the API
  serves plain HTTP on all addresses (`APITORRENT_ALLOW_INSECURE_LAN=true`), so publish it
  on `127.0.0.1` only. To reach it from other machines, put a TLS reverse proxy on the same
  Docker network and set `APITORRENT_PUBLIC_URLS=https://torrents.example.com` and
  `APITORRENT_TRUSTED_PROXIES` to the proxy's address (see "Reaching it from other
  machines"), or use built-in HTTPS (`APITORRENT_ACME_DOMAINS`, `APITORRENT_TLS_CERT`; see
  "Built-in HTTPS") and publish the port on all addresses.
- **Host networking** (`--network host`, `network_mode: host`) shares the host's
  addresses: peers reach it over IPv6 too and local discovery works, with no port
  mappings. Then set `APITORRENT_API=127.0.0.1:8742`, or the API serves plain HTTP on
  every address of the host.
- **Settings** are `APITORRENT_*` variables (`-e`, or `environment:` in Compose); `docker
  run --rm ghcr.io/cinderblock/apitorrent --help` lists them. The image sets the data and
  download directories, the API address, the peer port (28742, TCP and UDP) and the DHT
  port (28743, UDP). To use other ports, change the variable and the mapping together:
  `-e APITORRENT_PEER_LISTEN=0.0.0.0:51000,[::]:51000 -p 51000:51000/tcp -p
  51000:51000/udp`. The peer port listens on IPv4 and IPv6; IPv6 peers reach it where the
  Docker network has IPv6, or with host networking.
- **Files** belong to UID/GID 65532. A bind-mounted download folder must be writable by
  it (`sudo chown 65532:65532 /srv/torrents`), or run the container as your own user
  (`--user 1000:1000`, `user: "1000:1000"`) with `/config` owned by that user too.
- **Health**: the image's health check runs `apitorrentd healthcheck`, which asks the
  daemon's `GET /health`. It needs nothing extra.
- **Upgrading**: `docker compose pull && docker compose up -d` (or pull and recreate the
  container). The data stays in the `/config` volume. The image doesn't update itself.
  Tags: `0.2.0` (exact; pushed when the version is tagged), `0.2` (its latest patch) and
  `latest` (both moved once the release is published). Each version's image has a signed
  build provenance: `gh attestation verify oci://ghcr.io/cinderblock/apitorrent:0.2.0 -R
  cinderblock/apitorrent`.

## Development

You need Rust (stable) and Bun. CI (`.github/workflows/ci.yml`) runs the same checks on
Linux, Windows and macOS; `release.yml` builds the release binaries and installers from a
version tag into a draft release, and pushes the container image. `docker build -t
apitorrent .` builds the image locally (`Dockerfile`; CI builds and runs it on amd64 and
arm64).

The reflink tests (`cargo test -p apitorrent-core -p apitorrent-engine --lib reflink`) only
prove cloning on a volume that clones. Set `APITORRENT_REFLINK_DIR` to a directory on
Btrfs, XFS, APFS or ReFS, and they fail unless a clone succeeds there. CI's reflink job
does this on loop-mounted Btrfs and XFS.

```sh
bun install                            # plugin SDK and first-party plugins (root workspace)
cargo test                             # Rust tests, all but the desktop app (the plugin
                                       # end-to-end test runs Bun)
cargo test -p apitorrent-desktop       # the desktop app: build web/ first, it embeds the UI
cd web && bun install && bun test      # web UI tests (web/ has its own lockfile)
bun run test:plugins                   # plugin SDK and plugin tests, from the root
bun run build:first-party              # the bundles a release daemon ships
cargo build -p apitorrentd --features first-party-plugins   # ...embedded, offered at start

# Run the daemon with the web UI at http://localhost:8742
cd web && bun run build && cd ..
cargo run -p apitorrentd -- --web-root web/dist
```

For a release build, compile the UI into the binary, so the daemon is a single file with
nothing to deploy beside it:

```sh
cd web && bun install && bun run build && cd ..
cargo build --release -p apitorrentd --features embedded-ui
```

The embedded UI is served with brotli or gzip, ETags, and year-long caching for Vite's
hashed assets. `--web-root` still overrides it. Without the feature, the daemon serves the
API only unless `--web-root` is given.

`apitorrentd --help` lists the options; each one can also be set with an `APITORRENT_*`
environment variable.

For UI work, run `bun run dev` in `web/` alongside the daemon: Vite proxies `/api` to it,
and you sign in at http://localhost:5173 as usual.
Everything that parses input from the network or from files has a fuzz target in `fuzz/`
(bencode, `.torrent` files, magnet links, the peer wire protocol and its extensions, DHT
messages, tracker responses, Deluge's pickle). With nightly and `cargo install cargo-fuzz`:
`cd fuzz && cargo +nightly fuzz run bencode -- -max_total_time=60`. On Windows, put MSVC's
`clang_rt.asan_dynamic-x86_64.dll` directory (`VC/Tools/MSVC/<version>/bin/Hostx64/x64`)
on `PATH` first.

The UI's text is marked for translation with [Lingui](https://lingui.dev)
(`plans/ui-translation.md` has the conventions), and the server's with `text!`. After changing text, run
`bun run i18n:extract` in `web/` and commit the catalogs it changes; CI checks
that they match, and `bun run lint` finds unmarked text. New text needs its translations in the same
change: [docs/translating.md](docs/translating.md) has the commands. To see what isn't marked, set
`localStorage["apitorrent.locale"] = "en-XA"` under `bun run dev` and reload: marked text
shows accented and lengthened.

The UI's API types in `web/src/api/generated` are generated from the Rust types with
`cargo test -p apitorrent-types`.

The desktop app (`apps/desktop`, Tauri 2) is a workspace member but not a default one, so
plain `cargo build` and `cargo test` skip its slow build; name it to include it. It embeds
the built web UI, so build that first:

```sh
cd web && bun run build && cd ..
cargo build -p apitorrent-desktop      # or: cargo test -p apitorrent-desktop
cd apps/desktop/src-tauri && cargo tauri dev     # runs Vite and the app together
cd apps/desktop/src-tauri && cargo tauri build   # installers in target/release/bundle
```

## Plugins

Plugins are TypeScript, bundled into one ES module and run inside the daemon on embedded
V8, each in its own isolate with memory limits and a watchdog. A plugin can do only what
its manifest declares and an admin approved on the Plugins page: the hosts `fetch` may
reach (strict TLS, as everywhere), torrent calls, storage, scheduled jobs, HTTP routes
under `/api/v1/plugins/<id>/`, and roles such as `source`. It has no filesystem, process,
environment or socket access. An update that asks for more waits for approval while the
current version keeps running.

- `packages/plugin-sdk` (`@apitorrent/plugin-sdk`): types, a `bun test` harness that
  enforces capabilities like the daemon, and `apitorrent-plugin-build`, which writes the
  installable `dist/<id>-<version>.plugin.json`.
- `plugins/rss`: RSS, Atom and JSON feeds with per-feed filters, deduplicated by guid.
  Offers items to rules, and adds them directly per feed (on by default).
- `plugins/ubuntu-releases`: new Ubuntu release torrents as they come out, offered to rules
  (or added directly, if you ask).
- `plugins/qbittorrent-api`: qBittorrent's Web API v2 (see below).
- `plugins/sabnzbd-api`: SABnzbd's API, for Usenet downloads (see below).
- `plugins/cloudflare-dns`: ACME DNS-01 records through Cloudflare's API (see "HTTPS").
- `plugins/remote-add`: add a torrent by opening a link with a key in it (see below).
- `plugins/notifications`: messages through ntfy, email, Telegram, Slack, Pushover, Gotify,
  Discord, or a webhook (see below).
- `plugins/torznab`: torrent and Usenet search through Torznab and Newznab endpoints (see below).

Release builds ship these first-party plugins: on start the daemon installs any it hasn't
offered before, and each waits on the Plugins page for an admin to approve what it asks
for. One you uninstall isn't offered again. To build and install one by hand:

```sh
cd plugins/rss && bun test && bun run build   # then install dist/rss-1.1.0.plugin.json
```

Plugins live in `<data dir>/plugins`; `--no-plugins` turns them off. See "Plugins" in
[`docs/architecture.md`](docs/architecture.md) for the design and the full API.

### Torrent and Usenet search

The Add dialog can search your own indexers: torrent indexers through Torznab, which Prowlarr and
Jackett offer, and Usenet indexers directly, through Newznab.
Approve and enable `torznab` on the Plugins page, and add an endpoint for each indexer there, with
its URL and API key. Endpoints can be on your own network. Each space has its own endpoints, and
only a server admin can change them.

A search asks all your indexers at once and shows results as they arrive. Sort and filter them, pick one
or several, and add them with the usual options. The server downloads the `.torrent` and NZB
files, so API keys never reach the browser.

### Cross-seeding

The indexers you set up for [search](#torrent-and-usenet-search) can also find other torrents with
the files you already have, so you can seed those too:

- **One torrent**: choose **Cross-seed…** in the menu of a finished torrent.
- **All finished torrents**: turn it on under Settings, Library, Cross-seeding. It is off until
  you do. It searches for one torrent at a time, a minute apart, and asks each indexer about at
  most 100 torrents in 24 hours. You can change both. Check your indexers' rules about automatic
  searches first.

Torrents that are only on I2P are never searched for, since the indexers would learn of them.

apitorrent compares names and sizes, then downloads the `.torrent` files that could match and
compares their files with yours. File and folder names may differ. A match whose files are all
here is added with links to them and the tag `cross-seed`, checked in full, and then seeded. If
some of its files are missing, it is listed, and you can add it, which downloads the rest, or
dismiss it. You can have those added automatically too, in Settings.

Your files are never moved, renamed, or changed. The links go in a `cross-seeds` folder in the
original torrent's save folder, or in a folder you choose, and take no extra space. That folder
needs to be on the same drive as your downloads.

The idea, and the care not to burden trackers with it, come from
[cross-seed](https://www.cross-seed.org), which does much more: it matches files that aren't in
any torrent, follows new releases as they are announced, and works with several clients. It works
with apitorrent too, through the API below.

### qBittorrent clients (Sonarr, Radarr, Prowlarr, autobrr, cross-seed, phone apps)

Approve and enable `qbittorrent-api` on the Plugins page, then add apitorrent to the client
as a qBittorrent download client:

- **Host and port**: apitorrent's, and **URL base** `/api/v1/plugins/qbittorrent-api`
  (for another space, `/s/<slug>/api/v1/plugins/qbittorrent-api`, and a token made in
  that space). A client that can't take a URL base gets a port of its own:
  `--plugin-listen qbittorrent-api=127.0.0.1:8080` serves the API at that port's root
  (the same rules as `--api` apply to where it may listen), for `default`;
  `--plugin-listen qbittorrent-api@tv=127.0.0.1:8081` serves space `tv` there.
- **Username**: anything. **Password**: an apitorrent API token (Account page, API
  tokens). A `read` token can watch but not change anything. Revoking the token signs
  the client out at once. There is no other password: the token is the credential.
- **Categories and tags**: a category is a label; tags are tags.
- **Folders**: a category's folder, and any folder a client saves or moves a torrent to,
  must be inside the download directory.
- **`.torrent` links**: adding by URL works for the hosts listed in the plugin's "download
  hosts" setting (your Prowlarr or Jackett address, say). Magnet links and uploaded files
  always work.

It reports itself as qBittorrent 4.6.7 (Web API 2.9.3). Clients can add, start, force start,
pause, queue, recheck, reannounce, move, export, and remove torrents. They can also rename a
torrent or its files and folders, choose its files and their order, add peers, and change labels,
tags, trackers, limits, and SSL torrents' certificates. A server admin's token can also change the server's speed limits, turn the
alternative speed limits on and off, and ban peers. Anything else returns an error.

What differs from qBittorrent: completion times are approximate, `sync/maindata` always
sends a full update, and an SSL torrent's private key can be set but not read.
`torrents/SSLParameters` returns `ssl_private_key` empty, and sending it empty to
`torrents/setSSLParameters` keeps the stored key. `ssl_dh_params` can also be left empty, because
apitorrent doesn't use it.

**Phone apps** for qBittorrent connect the same way. The API was checked against the source code of
[qBitController](https://github.com/Bartuzen/qBitController) (Android and iOS),
[qBitControl](https://github.com/Michael-128/qBitControl) (iPhone), and
[qRemote](https://github.com/taylorcox75/qRemote) (iPhone, in the App Store), covering the calls they
make for torrents, files, peers, trackers, categories, tags, and speeds. qBitController's desktop
version was also tried with apitorrent; none of the apps has been tested on a phone yet. In
qRemote, enter the host with the URL base after it, choose API Key, and paste the token. The apps'
pages for RSS, search, the log, and qBittorrent's preferences stay empty or show an error, because
those are handled on apitorrent's own pages, not in this API.

### Usenet downloads from Sonarr, Radarr, and Prowlarr

Set up a [Usenet server](#usenet), approve and enable `sabnzbd-api` on the Plugins page, then add
apitorrent in Sonarr, Radarr, or Prowlarr as a SABnzbd download client:

- **Host and port**: apitorrent's, and **URL base** `/api/v1/plugins/sabnzbd-api` (for another
  space, `/s/<slug>/api/v1/plugins/sabnzbd-api`, and a token made in that space). For a client
  that expects SABnzbd at the root path, give the plugin a port of its own, as above:
  `--plugin-listen sabnzbd-api=127.0.0.1:8081`.
- **API key**: an apitorrent API token (Account page, API tokens). Leave the username and password
  empty.
- **Category**: a label. Clients choose from the categories in the plugin's settings (`tv`,
  `movies`, `music`, `books`, and `prowlarr` to start with), and the labels your Usenet downloads
  already have. The space's folder rules decide where each label's downloads go.
- **NZB links**: adding by URL works for the hosts listed in the plugin's settings, such as your
  Prowlarr's. Uploaded NZB files always work.

Clients see only Usenet downloads. They can add, pause, resume, prioritize, and remove them, change
their categories, and give the password for an archive. Removing a finished download keeps its
files, even if the client asks to delete them: Sonarr and Radarr delete imported files on their own.
The plugin reports itself as SABnzbd 4.5.5.

### Adding from a link (`remote-add`)

For links you inject into a tracker's pages with your own JavaScript there: opening
`/api/v1/plugins/remote-add/add?key=<key>&url=<.torrent link>` makes apitorrent fetch the
`.torrent` and add it, so the file never passes through your browser. Such a script can
only open a URL (it can't send an apitorrent token in a header to another site), so the
key rides in the link, where proxy logs and the tracker's staff can see it. It is narrow
on purpose:

- **The key only adds.** It's the plugin's own setting (random, at least 32 characters),
  not an apitorrent API token.
- **Only from the hosts you list** (your tracker), redirects included, so a leaked key
  can't make apitorrent fetch anything else. No magnet links.
- **Per space**: in another space use `/s/<slug>/api/v1/plugins/remote-add/add` with that
  space's key. Label, folder and "add paused" are settings too.

The reply is a short page for a popup (plugin pages can't run script, so it can't close
itself), or, with `&reply=image`, a 1×1 GIF when the torrent was added or already there and
an error status otherwise, so an `<img>`'s `load`/`error` events show the result on the
tracker's page without a popup:

```js
const img = new Image();
img.onload = () => mark(link, "added");
img.onerror = () => mark(link, "failed"); // open the URL without &reply=image to see why
img.src = `${BASE}/add?key=${KEY}&url=${encodeURIComponent(torrentUrl)}&reply=image`;
```

### Notifications

Approve and enable `notifications` on the Plugins page, open its settings, fill in the
services you want, save, and press **Send a test**. Choose which events to hear about:
added, finished, or an error, for torrents and for other downloads. The messages are in English until you pick another
**Message language**. In another space, switch to it first: each has its own settings.

- **ntfy** (phone and desktop): press **Generate** for a topic, copy it before you save,
  and subscribe to it in the ntfy app. Anyone who knows a topic can read it. The server is
  `https://ntfy.sh` unless you give your own.
- **Email**: your address, and the mail server your email account sends through, with its
  username and password. Many providers want an app password, which you make in your
  account's security settings. Email is always sent over an encrypted connection: TLS
  (port 465), or STARTTLS (port 587) if your provider gives that.
- **Telegram**: send `/newbot` to @BotFather for a bot and its token. Send your new bot a
  message, since it can't start a chat, and enter your chat ID, which a bot such as
  @userinfobot tells you. For a group or a channel, add the bot there and enter that one's ID.
- **Slack**: a webhook URL from an app of yours at [api.slack.com/apps](https://api.slack.com/apps)
  (Incoming Webhooks, Add New Webhook).
- **Pushover** (phone and desktop): your user key, and the API token of an application you
  make at [pushover.net](https://pushover.net/apps/build).
- **Gotify**: your server's URL, and the token of an application you make there under Apps.
- **Discord**: a channel's webhook URL (Edit Channel, Integrations, Webhooks).
- **Webhook**: a URL of yours, which gets a POST with JSON for every event:
  `event` (`added`, `finished`, `error`, or `test`), `time`, `title`, `message`, and
  `torrent` (`id`, `name`, `infoHashV1`, `infoHashV2`, `size`, `label`, `tags`,
  `savePath`, `error`; null for a test). If it needs
  a token, set its `Authorization` header, such as `Bearer abc123`.

A server on your own network is given by its IP address, and a mail server there needs a
certificate for that address that the system trusts. The ntfy topic, every token and key, the
mail password, the Slack, Discord, and webhook URLs, and the `Authorization` header are never
shown again once saved, and never logged. Events a few seconds apart share one
message, except on a webhook. A message that can't be delivered is tried again for a few
minutes. Torrents imported from another client don't count as added.

## Files from links

Paste an HTTP or HTTPS link in the web UI, run `apitorrent add <link>`, or send it to the API:

```sh
curl https://torrents.example.com/api/v1/downloads \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"url": "https://files.example.com/disc.iso", "label": "iso"}'
```

apitorrent opens the link to see what it is. A torrent is added like any other; everything else is
downloaded as a file.

- **Queue and limits.** Files and torrents share the download queue, the speed limits, and the
  minimum free space. In Settings → Transfers, you can give files a queue and a speed limit of
  their own. Each file can have its own limit too.
- **Resuming.** Pausing, a lost connection, and a restart all continue from the same byte, if the
  file's server supports it. If the file has changed since, the download starts over. When a server
  is busy or down, apitorrent tries again after a while, and waits longer each time.
- **Signing in.** When a server wants credentials, the web UI asks for them: a username and
  password, a bearer token, any other header, or cookies. You can also put `"login"` in the API
  request, such as `{"kind": "bearer", "token": "…"}`, and add `"saveLogin": true` to keep it.
  Saved credentials belong to a space and to one exact server (scheme, host, and port). They are
  never shown again, and are never sent to another server, even after a redirect. Manage them in
  Settings → Transfers.
- **Web pages.** A link to a web page is refused, because servers often send a sign-in page instead
  of the file. To download it anyway, use `--web-page` on the command line, `"webPage": true` in the
  API, or the checkbox in the web UI.
- **Names while downloading.** Files have their final name from the start, so you can open a video while
  it downloads. To keep unfinished files separate, give them their own folder, a `.part` ending, or
  both, under **Unfinished files** in Settings → Files. Existing files are never overwritten.
- **Checksums.** Give `"checksum"` in the API request: a SHA-1, SHA-256, or SHA-512 in hex, with or
  without a prefix such as `sha256:`. The file is checked when the download finishes.
- **Network and safety.** Downloads use the space's network interfaces, and the proxy when it is
  on for trackers or forced. Links to private networks are refused, redirects included, so people
  who can add downloads can't use the server to reach the rest of your network. HTTPS links never
  downgrade to HTTP.

## Usenet

You need an account with a Usenet provider. In Settings → Transfers, under **Usenet servers**, a
server admin enters the server address, username, and password, and how many connections the
account allows. **Test connection** signs in without saving anything.

Then add an `.nzb` file, which lists the parts of a post: drop it in the web UI, paste
a link to it, put it in a watch folder, or run `apitorrent add post.nzb`. In the API, send it in
Base64 as `"nzb"` to `POST /api/v1/downloads`.

- **Queue and limits.** A post is in the same list and queue as torrents and files from links. It
  has the same limits, labels, tags, and notifications.
- **Where it goes.** A post gets a folder of its own, named after the `.nzb` file. The files appear
  in it once everything is downloaded, repaired, and unpacked.
- **Several servers.** Turn on **Backup server** for one that should only be asked for parts the
  others don't have, such as an account with a data limit.
- **Resuming.** Pausing, a lost connection, and a restart continue with the parts that aren't
  here yet.
- **Repairing.** Many posts come with PAR2 files, which can rebuild missing or damaged parts. apitorrent
  uses them to check the download. If anything is missing or damaged, it downloads only as many
  extra PAR2 files as the repair needs. If that isn't enough, the download stops and says how much
  is missing. **Try again** asks your servers for the missing parts again.
- **Unpacking.** RAR, ZIP, and 7z archives are unpacked, and then the archives and PAR2 files
  are deleted. To keep them, or to turn off unpacking, go to Settings → Transfers, under **Links
  and Usenet**.
- **Passwords.** For an archive with a password, apitorrent tries the one in the `.nzb` file, the
  one you entered when adding the post, and those saved in Settings → Files, under **Archives**.
  If none of them work, the download stops and asks for a password in its details.
- **Security.** Connections use TLS, and certificates are always checked. You can turn encryption
  off for a server without it. Passwords are never shown again once saved, and one that was saved
  for a server is never sent to another. Connections use the space's network interfaces, and the
  proxy when it is on for trackers or forced.

## Running a program when a download is added or finishes

Start the daemon with `--on-added` or `--on-finished` (or `APITORRENT_ON_ADDED` and
`APITORRENT_ON_FINISHED`, in `/etc/apitorrent/apitorrentd.env` for the Linux package). The
value is a program's full path, or a JSON list of the path and arguments:

```sh
apitorrentd --on-finished /opt/scripts/done.sh
apitorrentd --on-finished '["/usr/bin/python3", "/opt/scripts/done.py", "--verbose"]'
```

The program runs for torrents, files from links, and Usenet posts, and gets details from
environment variables. All kinds use the same variable names (including the `APITORRENT_TORRENT_`
prefix), so one script can handle them:

| Variable | Holds |
|---|---|
| `APITORRENT_EVENT` | `added` or `finished` |
| `APITORRENT_KIND` | `torrent`, `file` for a file from a link, or `usenet` |
| `APITORRENT_SPACE` | The space's short name, such as `default` |
| `APITORRENT_TORRENT_ID` | Its id in the API |
| `APITORRENT_TORRENT_NAME` | Its name |
| `APITORRENT_TORRENT_SAVE_PATH` | The folder it is saved in |
| `APITORRENT_TORRENT_PATH` | The full path of its own file or folder on disk |
| `APITORRENT_TORRENT_LABEL` | Its label, or empty |
| `APITORRENT_TORRENT_TAGS` | Its tags with commas between them, or empty |
| `APITORRENT_TORRENT_SIZE` | Its size in bytes, or 0 while unknown |
| `APITORRENT_TORRENT_INFO_HASH_V1`, `…_V2` | Its info-hashes, or empty; only torrents have them |

- **Names come from strangers.** apitorrent starts the program directly, never
  through a shell. In a shell script, always quote the variables, such as
  `"$APITORRENT_TORRENT_NAME"` and `"$APITORRENT_TORRENT_PATH"`.
- **Only these options set it.** The web UI shows server admins which programs run, under
  Settings, Files. Nothing in the UI or the API can change them, so signing in is never
  enough to run something on the server.
- It runs as the daemon's user, at most four at a time, and its output goes to the daemon's
  log. A program that fails is logged and not run again.
- On Windows, give a program or a PowerShell script
  (`["C:\\Program Files\\PowerShell\\7\\pwsh.exe", "-File", "C:\\done.ps1"]`). Batch files are
  refused, because `cmd` would run parts of a name as commands.
- The Docker image holds only apitorrent, with no shell or Python, so there it needs a
  self-contained program mounted in.
- Torrents imported from another client don't count as added.

## Rules, aliases and channels

`source` plugins offer **release candidates** (a title, a version, a date, links and
metadata such as the flavour). **Rules**, on the Rules page (`/rules`) or under
`/api/v1/rules`, decide what becomes a torrent:

- **Match** by source, title (contains, is, glob or regular expression, and a title to
  exclude) and metadata fields.
- **Order** by version (`24.04.1`, `2.1.0-rc.1`), date, or text with numbers compared as
  numbers, and **keep the latest N** (or all).
- **Place** them: a label, tags, a folder, paused or not, and which files to download by glob
  (`*.iso` matches the name in any folder).
- **Retire** what newer releases push out: keep seeding, pause, or seed to a ratio or a
  time and then pause or remove (the same seed limits as everywhere else). An older release
  with a tag you choose, such as `keep`, is left as it is until the tag is removed.
- **Dry run** a rule against the current candidates before saving it.
- **Keep a "latest" path**, such as `library/ubuntu/latest-desktop-amd64.iso` inside the
  download directory: a hard link to the newest completed release (a copy on another
  drive), swapped in one step, and still valid after the old torrent is removed. If a
  program has the old one open on Windows, it is swapped once it's closed.

**Clean-up rules**, on the same page, look at the torrents you already have:

- **Which**: ratio, seeding time, time without an upload, age, tracker, label, tags (having or
  lacking specific ones), size, low free space on their drive, or trackers that say they aren't
  registered any more. Everything you fill in has to be true.
- **What**: pause, change the label, add tags, remove (keeping the files), or remove and
  move the files to the trash.
- **You see it first**: a new or changed rule is off. Before it turns on, it shows every torrent it
  matches now, why, and what would happen to it. The rule keeps a log of what it did.
- **When something isn't certain, nothing happens**: a tracker that is down hasn't said anything,
  torrents being checked or moved wait, and removing for space stops as soon as free
  space plus what is in the trash reaches your target.

**Channels** publish what a rule keeps, or every torrent with a label or a tag, as a signed,
revisioned list with the `.torrent` files. Another apitorrent subscribes with an API token
(a read-only one is enough) over the same strict TLS as the desktop app: by the publisher's
pairing code, a private CA or the OS. It checks each list against the publisher's channel
key (Ed25519, kept in `<data dir>/automation/`), refuses one whose revision goes back, and
runs its own rules over the entries. Rules, channels and subscriptions belong to a space;
channels and subscriptions are for the space's admins. Rules and everything they took live
in `<data dir>/automation.db`. See "Automation" in
[`docs/architecture.md`](docs/architecture.md).

## Spaces

A space is a separate setup inside one daemon: its own torrents, storage roots and default
folder, folders by label, rate, connection and queue limits, labels, rules, plugin
settings and members. Every install starts with one, `default`, and looks and works as it
always did until a server admin adds another (Settings → Spaces).

- **Pages and API** of a space are under `/s/<slug>/`: `/s/tv/` in a browser, and
  `/s/tv/api/v1/…` for scripts. A header switcher appears once you have more than one.
- **Name and badge.** Right-click a space in the switcher to rename it, or to change its
  icon, color, or description. The space's own admins can do this too, though only a
  server admin can change its other settings. For scripts: `PATCH /api/v1/spaces/<slug>`.
- **Members** hold a role per space: viewer, user or admin. Server admins (the
  instance's admins) use every space. Someone who isn't a member gets 404, as if the
  space didn't exist. A space's admins invite people into it and manage its members
  (Settings → Spaces, Members and invitations), and manage its per-space plugins'
  settings on the Plugins page.
- **API tokens** work in the space they were made in (switch to it on the Account page
  first), so a Sonarr or Radarr signed in with one lands in its space.
- **The same torrent in two spaces** is one swarm: downloaded once, with each space's
  copy of the files placed by hard link (a clone or a copy across disks). Removing it
  from one space, with its files or not, leaves the other's files and seeding alone.
  Each space announces to its own trackers and reports only its own transfers: data one
  space brought in is never reported to another space's trackers. A space's users edit
  its tracker list in the details' Trackers tab (add, remove and reorder tiers); a
  tracker two spaces list is announced to once.
- **Tracker passkeys.** Settings → Tracker passkeys lists the passkeys private trackers
  put in this space's announce URLs (`/<passkey>/announce`, `?passkey=…`, `authkey`,
  `torrent_pass`, `pid`), with the hosts and how many torrents use each. After rolling
  one at the tracker, enter the new one there and every torrent that used the old one
  gets it. Passkeys are shown masked and kept out of the logs.
- **One network identity**: a single peer port, DHT node and peer id for every space.
- `--space-host torrents-tv.example.com=tv` puts requests for a host name in a space.

### Importing from another client

With the daemon stopped:

```sh
apitorrentd import deluge --config ~/.config/deluge --space tv --dry-run
apitorrentd import deluge --config ~/.config/deluge --space tv
```

The clients, and what `--config` takes for each:

| Client | Command | Usual folder |
| --- | --- | --- |
| Deluge 1.3 and 2 | `import deluge` | `~/.config/deluge` |
| qBittorrent | `import qbittorrent` | `~/.config/qBittorrent` |
| Transmission | `import transmission` | `~/.config/transmission-daemon` or `~/.config/transmission` |
| rTorrent, with or without ruTorrent | `import rtorrent` | its session folder, or the home folder with `.rtorrent.rc` |
| BiglyBT | `import biglybt` | `~/.biglybt` |
| Vuze | `import vuze` | `~/.azureus` |
| µTorrent | `import utorrent` | `%APPDATA%\uTorrent` |
| BitTorrent | `import bittorrent` | `%APPDATA%\BitTorrent` |

`--dry-run` changes nothing and prints a plain-text report (counts, every save path and
the storage root it falls in, labels, tags, limits, and what can't be carried over). The import
creates the space if it's missing; the torrents start when the daemon does. `--map
FROM=TO` rewrites save paths, `--settings` takes the client's own settings, `--paused` adds
everything paused. Running it again skips what the space already has.

To take only some torrents, filter them (each flag repeats; a torrent must match every
kind given, and any one value of a kind): `--label tv`, `--exclude-label music`,
`--tracker example.org` (and its subdomains), `--save-path /srv/torrents/tv`,
`--only-complete` or `--only-incomplete`, `--only-paused` or `--only-active` (as in
the other client), `--name "words in the name"`, `--hash <info-hash>`. The report says how many
the filter left out.

A torrent's category or first label becomes its label in apitorrent. Its tags and any
additional labels become tags. Commas in tag names become spaces.

Everything about each torrent comes over unless you leave it out: `--no-labels`,
`--rename-label FROM=TO` (an empty TO drops that label), `--no-tags`, `--no-queue-order`,
`--no-added-dates`, `--no-totals` (downloaded/uploaded and seeding time),
`--download-skipped`, `--original-trackers` (the .torrent's, not the lists as edited there),
`--no-limits` (rates, connections, and upload slots), `--no-seed-limits`,
`--no-move-completed`, `--no-sequential`, `--no-first-last`, `--no-super-seed`. The report
lists private tracker hosts: they will see apitorrent. `--settings` takes all of
the client's own settings; `--setting NAME` takes one (`download-rate`, `upload-rate`,
`connections`, `slots`, `slow-torrents`, `seed-limits`, `encryption`, `discovery`,
`proxy`, `move-completed`, the folder for completed files). The report lists each choice,
which of the client's settings were changed from its defaults, and what has no equivalent here.

With the daemon running, the quickest way is a click. The empty torrent list, the new-space
form, and Settings → Import show a card for each client found on the server. It says how
many torrents come over and into which space, how many are running there (they stop there,
then start here) or stopped (they stay paused here), which private trackers to check first, and
which torrents can't come over yet and why: their files aren't where that client says, say.
The files stay where they are. A login is asked for only where the client wants one. If
something stops it partway, what didn't move is listed and waits, paused, under Settings →
Import; trying again is safe. The only client found goes into the space you're in, if that
is empty; otherwise each gets a space of its own.

"Options…" on a card, or Settings → Import → "Import from another client…", opens the same as a
wizard. It starts with the installations it finds on the server (running clients and the
folders they were started with, systemd units, and the usual places in each home folder),
each a click away with a space of its own. It lists the chosen
installation's torrents, with the same filters and a tick box each, then imports the
ticked ones into a space you choose, or into a new one it creates (server admins), with
the outermost save paths as its storage roots. Before importing, "What comes over" lists
every option the ticked torrents carry (files and progress, labels, tags, queue order, dates,
totals, skipped files, edited trackers, limits, stop-at-ratio, move when complete,
sequential download, first and last pieces first, super-seeding, any private trackers,
whether running torrents start here, and each of the client's own settings, marked
when changed from its default), each
with what it amounts to and a box to leave it out; labels can be renamed on the way in.
What can't come over is listed too. Afterwards it offers to take them over
at once, and to go on to the next installation.

If new torrents are still added to the other client, tick "Keep importing new torrents" in the
wizard. apitorrent reads that client's files every minute and imports new torrents with the
choices you made. They can wait in apitorrent, paused, or be taken over automatically. Torrents
you leave unticked or later remove from apitorrent won't be imported. Settings → Import shows
when it last checked, lists anything it couldn't import or take over yet, and lets you stop
importing.

A torrent runs in only one client at a time. apitorrent asks the other client to
pause an imported torrent, and starts it here only after it has stopped there. Taking
torrents over starts those that were running there; those already stopped there stay paused
here. Whatever the other client downloaded, finished, moved, or renamed since the import
comes along: apitorrent reads that client's state again after the torrent has stopped there,
and checks the files of unfinished ones for pieces that client hadn't recorded yet. How each
client is asked:

- **Deluge**: through its daemon, with the port, certificate, and `localclient` password
  from its config folder.
- **qBittorrent**: through its Web UI, found in its settings. If that asks for a login, the
  wizard asks you for it.
- **Transmission**: through its remote access, in the same way.
- **rTorrent**: through its SCGI port or socket, found in `rtorrent.rc`, or an `https://`
  address you give (ruTorrent's `/RPC2`, say).
- **BiglyBT and Vuze**: through the program's Web Remote plugin, found in its settings. If
  that asks for a login, the wizard asks you for it. Without the plugin, close the program
  first.
- **µTorrent and BitTorrent**: close the program first. apitorrent checks that it isn't
  running.

Any client that apitorrent can ask may keep running while you import. A login you type is
used for that one request and never stored; on the command line, give it with
`--username` and `--password-file` (and `--web-url` for another address). apitorrent never
changes another client's own settings or lists.

After asking, apitorrent waits until the client itself reports the torrents stopped and, where
the client reports what its trackers say, until they have answered (at most 20 s). The tracker
sees the other client quit, then apitorrent start from zero: the imported totals are shown here but never
announced again, so no byte counts twice. If the client isn't running, the torrent starts
right away; if the client is running but can't be reached, the torrent stays paused here, with the
reason. The import does this for the torrents it starts; ones imported paused wait, and
resuming one takes it over then. Settings → Import → "Take over all" takes over everything
still waiting at once. Every later start asks the other client again, in case the torrent
was resumed there since, and pauses it there first the same way; after a restart, those
torrents wait until the client has been asked. For µTorrent and BitTorrent, it checks that the
program is closed instead. The asking stops once that client no longer
has the torrent, or its config folder is gone.

### Moving from another machine

From one seedbox to another, say: Settings → Import → "Move from another machine…". apitorrent
signs in to the old machine over SSH, with the account your client runs under, and shows the
clients it finds there. It needs no root and installs nothing there. It only reads files, and
asks the client to stop each torrent when it is ready here.

Torrents move one at a time. Each keeps running there while its files are copied and every piece
is checked. Then it stops there, and starts here if it was running. So until the move is done, some run
there and some run here; the page says where each one is. Nothing is deleted there, and nothing is
downloaded again.

- **Disk space.** Free space here is checked before the move, and before each torrent. One that doesn't
  fit stays on the other machine, as it was.
- **If it stops partway.** If the connection drops, apitorrent reconnects by itself. If apitorrent
  restarts, or you stop the move, it continues from what was copied. The password is kept in memory
  only, so you sign in again; with a key, it continues on its own.
- **The first time**, you confirm the machine's SSH key. If the key ever changes, the move stops.
- **Stopping them there** goes through the client's own remote control, as above, inside the SSH
  connection. If the server doesn't allow that, close the client there first.
- **Files that are here already**, copied with `rsync` say, are checked instead of copied.

Linux machines work; others weren't tried. On the command line, with the daemon stopped (`--config`
is a folder on the other machine):

```sh
apitorrentd import qbittorrent --config /home/me/.config/qBittorrent --from me@old-box
```

It prints the machine's SSH key for you to check, and what to do next. `--to` is the folder for the
files here, `--ssh-password-file` signs in with a password instead of a key. The filters work as
above. Run the same command again to continue a move that was stopped.

Private trackers will see apitorrent, so check that each allows apitorrent before
starting its torrents here.

Upgrading from a version with client identity rules (Settings → Client identity) pauses
the covered torrents once and logs their trackers: check that each allows apitorrent
before resuming them.

## Signing in

Everything except the sign-in pages needs an account. On first start, with no users yet,
the daemon prints a one-time setup link on its console:

```text
========================================================================
 apitorrent has no users yet. To create the first admin, open

   http://localhost:8742/setup#token=abcd-efgh-ijkl-mnop-qrst-uvwx-yz23-4567
 ...
```

Open it in a browser (or open `/setup` and paste the token), pick a username and create
a passkey. That account is the admin. The token works once and expires after ten
minutes; a new one is printed while nobody has used one. Pass `--write-setup-token` to
also write it to `<data dir>/setup-token` (owner-only on Unix), for headless installs. It
is deleted once used.

**A headless server needs no browser at all.** In the desktop app, add the server, choose
"Register with a token", and give it the setup token from the server's console (or its
log, `journalctl -u apitorrentd`) and a username: the app makes the first admin and
becomes that admin's device. To use the web UI too, open the app's Account page and choose
"Open in my browser, signed in": the server makes a new one-use link (ten minutes), the
browser opens it, creates a passkey for the server's address, and is signed in; that
passkey signs it in from then on. Once the server is set up, a new device registers with a token from the server's command line, which works once
for ten minutes:

```sh
sudo -u <the daemon's user> apitorrentd register-device --data-dir /var/lib/apitorrent [--user NAME]
```

It isn't printed at every start, because a server's log is often readable by more people
than its data directory. A device registered this way works in every space its user is
in.

> [!TIP]
> **Setting up over SSH, or with an AI assistant? You don't need a browser or the desktop app.**
> Sign in with [the command line](#from-the-command-line) on the server itself:
>
> ```sh
> # A new server: paste or pipe in the setup token from its log. This makes the first admin.
> apitorrent login --token --first-admin NAME
>
> # A server that has users already:
> sudo -u <the daemon's user> apitorrentd register-device --data-dir /var/lib/apitorrent \
>   | sed -n 3p | apitorrent login --token
> ```
>
> In Docker, put `docker exec -i apitorrent` in front of `apitorrent` and `apitorrentd`, and leave
> out `sudo` and `--data-dir`.
>
> The `apitorrent` commands cover torrents and files. For everything else, such as settings and
> media servers, call the [API](docs/openapi.json) with `Authorization: Bearer <token>`. `login`
> saves the token in `~/.config/apitorrent/servers.json` (`/config/command/servers.json` in the
> container). It can do whatever its user can, so keep it on that machine. To revoke it, remove the
> device under Account → Paired devices.

- **Passkeys** are the sign-in method. Browsers only allow them on `https://` or
  `http://localhost`, so open the UI as `http://localhost:8742`, not
  `http://127.0.0.1:8742`. Each passkey works on the host it was made on.
- **Passwords** are off by default. `--passwords fallback` lets a password sign in on its
  own (for hosts without passkey support); `--passwords second-factor` asks for it after
  the passkey.
- **API tokens** for scripts are made on the Account page or with [`apitorrent
  tokens`](#from-the-command-line), read-only or full, and sent as `Authorization: Bearer
  <token>`. "New secret" replaces one that may have leaked, and the old one stops working at
  once.
- **Paired devices**: the desktop app pairs instead of taking a token. It shows a short
  code and opens the server's `/pair` page in your browser, where you approve it (or enter
  the code under Account → Paired devices), or it registers with a token from the
  server's console (above). Each device is listed there and can be removed on its own.
  A device may also be allowed to manage the account (the approval's checkbox; devices
  registered from the console always are): it can then open the web UI signed in on a
  browser, which creates a passkey there first, and make API tokens.

### Inviting people

Everyone after the first admin joins with an **invitation**: a link that works once and
expires (after 7 days unless you choose otherwise). It carries the spaces and roles the
new user gets; they open it, pick a username and create a passkey (or a password, with
`--passwords fallback`). The secret is in the link's `#` part, so it never reaches a
server log. Send it privately.

- **Server admins** invite from Settings → Users, into any spaces and with any server
  role; a **space's admins** invite into their own space from Settings → Spaces.
- **Someone who already has an account** opens the link while signed in and picks "Join
  as …": the invitation's spaces are added to their account (a higher role they already
  have stays), and no new user is made. That is how a space's admins add existing users.
  Joining never changes the server role, so an invitation that makes a server admin only
  creates a new account.
- A space's **last admin** can't leave it or step down; make someone else its admin
  first. Server admins don't count as its admins, and can still change anything.
- The **Users** page (server admins) lists everyone; changes server roles; disables a
  user (signed out everywhere at once, API tokens paused until enabled again) or deletes
  one; and issues a **recovery link** for someone who lost their passkey. Opening it
  replaces their passkeys and password with a new one and signs out their devices. You
  can't disable, demote or delete yourself, and the last server admin stays.
- Waiting invitations can be revoked; used, revoked and expired ones are listed for a
  month.
- `--insecure-no-auth-loopback` turns sign-in off for requests from this machine. It is
  for development only, and refused with a non-loopback `--api`.

### Reaching it from other machines

The API listens on `127.0.0.1:8742` by default. The supported way to expose it is a reverse
proxy with TLS in front (Caddy, nginx), which passes the `Host` header through:

```sh
apitorrentd --api 0.0.0.0:8742 \
  --public-url https://torrents.example.com \
  --trusted-proxy 10.0.0.5
```

`--public-url` makes that host a passkey host and an accepted `Host` name, and
`--trusted-proxy` makes the daemon believe that proxy's `X-Forwarded-For` and
`X-Forwarded-Proto` headers. Without a trusted proxy a non-loopback address is refused,
unless you pass `--allow-insecure-lan` and accept plain HTTP on your network (passkeys
won't work there; use `--passwords fallback`). See "Security model" in
[`docs/architecture.md`](docs/architecture.md) for the details.

`--api` accepts several addresses and network interfaces, separated by commas. For example,
`--api 127.0.0.1:8742,wg0:8742` listens on this machine and on whatever addresses `wg0` has,
even if it comes up later or its address changes. The rules above apply to each.

A server admin can also choose the web UI's interfaces in Settings → Network → Web UI, without
a restart. That list replaces `--api` and keeps its first port. If the change closes the
address you are using, open one of the links shown within 60 seconds, or the change is undone.
`127.0.0.1` always stays open, so you can always get back in through an SSH tunnel to it.

### Under a path of a site you already have

apitorrent can share a host name with other apps, such as at `https://example.com/torrents/`.
Include the path in `--public-url` (or `APITORRENT_PUBLIC_URLS`). The path has no setting of its
own:

```sh
apitorrentd --public-url https://example.com/torrents/ --trusted-proxy 127.0.0.1
```

With nginx:

```nginx
# In the http block, outside the server blocks, once. It passes WebSocket connections on.
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

# In the server block for example.com.
location /torrents/ {
    proxy_pass http://127.0.0.1:8742;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
    client_max_body_size 64m;  # large .torrent files
}
```

With Caddy:

```caddyfile
example.com {
    redir /torrents /torrents/
    handle /torrents/* {
        reverse_proxy 127.0.0.1:8742
    }
    # The rest of your site.
}
```

A proxy that removes the path before passing a request on works too.

- **Everything is under the path**: the web UI, the API (`https://example.com/torrents/api/v1`),
  `/torrents/metrics`, and invitation links. In the desktop app and the command line, the
  server's address is `https://example.com/torrents`. For Sonarr and the like, put the path in
  front of the [URL base](#qbittorrent-clients-sonarr-radarr-prowlarr-autobrr-cross-seed-phone-apps):
  `/torrents/api/v1/plugins/qbittorrent-api`. A space is at `/torrents/s/<slug>/`.
- **At its other addresses**, such as `http://localhost:8742`, nothing changes: there is no path
  there.
- **Share a host name only with apps you trust.** To a browser, everything at one host name is
  one origin, so a page from another app there can act as you in apitorrent while you are signed
  in. If you don't trust them all, give apitorrent a host name of its own, such as
  `torrents.example.com`.
- The path can't begin with `/api`, `/assets`, `/health`, `/metrics`, or `/s`, which apitorrent
  uses itself.

### Built-in HTTPS

The daemon can also serve HTTPS itself. With built-in TLS a non-loopback `--api` needs no
proxy and no `--allow-insecure-lan`; responses carry HSTS, and sign-in cookies are
`Secure`. TLS is always strict: there is no option to accept a certificate that fails
verification, on either end.

**Your own certificate.** Give a PEM chain (leaf first) and its key. The files are
checked every 10 seconds and a new certificate is picked up without a restart. If the
new files don't load (bad PEM, a key that doesn't match, already expired) the daemon logs
an error and keeps serving the previous certificate.

```sh
apitorrentd --api 0.0.0.0:443 \
  --tls-cert /etc/apitorrent/fullchain.pem --tls-key /etc/apitorrent/privkey.pem
```

**Let's Encrypt (ACME).** The names must resolve to this machine, and the CA must reach
it on port 443 (the default `tls-alpn-01` challenge) or on port 80 (`http-01`, which
needs `--http-redirect-port`; that listener also redirects plain HTTP to HTTPS).
Certificates renew on their own, two thirds of the way through their lifetime. Using
`--acme-domain` accepts the CA's terms of service. Try a setup with `--acme-staging`
first: its certificates aren't trusted, but its rate limits are generous. If you choose the web
UI's interfaces, include the one the CA's requests arrive on, or use `dns-01` below.

```sh
apitorrentd --api 0.0.0.0:443 --http-redirect-port 80 \
  --acme-domain torrents.example.com --acme-email you@example.com
```

`--acme-directory` (and `--acme-directory-ca` for a root your OS doesn't trust) points at
another CA, such as a private step-ca.

**DNS-01 and wildcards.** With `--acme-challenge dns-01` the CA checks a TXT record instead
of connecting to the daemon, so no port needs to be reachable, and wildcard names work.
A `dns-provider` plugin publishes the records: approve `cloudflare-dns`, give it an API
token limited to the zone (Zone > DNS > Edit, and Zone > Zone > Read unless you also set
the zone ID), enable it, and name it:

```sh
apitorrentd --api 0.0.0.0:443   --acme-domain example.com --acme-domain '*.example.com'   --acme-challenge dns-01 --acme-dns-plugin cloudflare-dns
```

After the plugin publishes a record, the daemon waits until every authoritative name server
of the zone serves it before the CA looks (up to `--acme-dns-timeout`, 300 s). Where
outbound DNS is blocked, or for split-horizon DNS, name resolvers to ask instead with
`--acme-dns-resolver`. A wildcard isn't a host name the server answers to: name the hosts
you use under it with `--public-url`.

The names on the certificate become passkey hosts at `https://<name>:<port>`. If a port
forward makes the public port differ from `--api`'s (say 443 outside, 8443 inside), pass
`--public-url https://torrents.example.com` so passkeys and redirects use the public one.

**Self-signed, for the desktop app on a LAN.** `--tls-self-signed` makes a certificate
whose key is kept in the data directory, and prints a pairing code at startup:

```
 To pair the desktop app or CLI, check that it shows this code:

   K3QZ-7XWA-PL2M-ND4R-B6TE
```

When the desktop app first connects, it shows the code it computed from the certificate
it received. Pair only if the two match. The app then trusts exactly that key. Browsers
warn about a self-signed certificate (and won't offer passkeys behind the warning), so
for browser use prefer your own certificate or ACME. The code is also shown by
`GET /api/v1/tls`, which reports the current certificate and ACME progress.

### Downloading and playing files

In a torrent's Files tab, **Download** saves a finished file to your device, or a folder as a
single zip. A zip is made as it is sent, so it takes no extra space on the server, and it includes
only finished files. Both can be paused and resumed.

In the desktop app, these downloads queue in the status bar, where you choose how many run at
once. They keep running when you switch spaces or servers, and resume where they left off after
the connection drops, the computer sleeps, or the app restarts. **Pause** keeps what is
already downloaded, so you can resume later. Only **Delete file** removes it from disk.

**Play** opens video and sound in your browser, even while they are still downloading: the part
you are playing downloads first, and you can jump ahead. What plays depends on your browser, since
apitorrent sends files as they are and never converts them.

For everything else there is **Open in another player…** (or **Get a link…** in a file's
right-click menu): a link that VLC, mpv, or another browser opens without signing in. It is to
that one file, works for a day unless you choose an hour or a week, and can be revoked there or
on your Account page. Anyone who has the link can download the file, so share it like the file
itself. On the command line:

```bash
mpv "$(apitorrent link 3fa9 --file episode.02)"
```

The desktop app does the same with the server it is connected to. With the server built into the
app, the files are on your computer already, and **Open** opens them.

**Archives** appear as folders in the Files tab. You can play, download, and share links to the
files in them like any other. Compressed files are unpacked as you play or download them, so
skipping ahead or back takes longer. If an archive has a password, enter it once in the Files tab,
or save the ones you often need in Settings. In uncompressed archives, such as most multi-part RARs
and all plain tar files, each file has a checkbox: clear the ones you don't want before the
archive finishes downloading.

**A folder**, such as a torrent's top one, can have a link too: right-click it in the Files tab
and choose **Get a link…**, or **Get a link to its contents…** for an archive. It opens as a plain
page that lists the finished files, with archives as folders, and works in a browser and in tools
that follow links:

```bash
wget --recursive --no-parent "https://torrents.example.com/api/v1/links/…/Show/"
rclone copy --http-url "https://torrents.example.com/api/v1/links/…/Show/" :http: ./here
```

Files sent this way don't count towards a torrent's upload or ratio, and the speed limits don't
slow them. What the torrent downloads from its peers while you play counts as usual. If a
reverse proxy in front of apitorrent keeps an access log, these links show up in it. Whoever
reads that log can use them until they expire.

#### A folder for media servers

On Linux, apitorrent can show every finished file in one read-only folder, for Jellyfin, Plex,
backups, or anything else that reads files. Archives appear as folders, and their files are
unpacked as they are read, with no second copy on disk.

A server admin turns it on under Settings → Files → Folder for other programs, and picks an empty
folder outside the download folders. It is off by default, and changes apply at once, without a
restart. apitorrent creates the folder if it has permission. Otherwise, such as in `/srv`, create it
yourself, owned by the user apitorrent runs as:

```sh
sudo install -d -o apitorrent -g apitorrent /srv/media
```

Files are at `/srv/media/<space>/<torrent>/…`; the first [space](#spaces) is called `default`. New
files show up within a few seconds. A password-protected archive appears as a regular file until you
enter its password in the Files tab or in Settings. If apitorrent can't set up the folder, Settings
says why, and apitorrent keeps trying.

- **It needs FUSE**: your distribution's `fuse3` package, unless apitorrent runs as root.
- **Who can read it**: by default, only the user apitorrent runs as. If your media server runs as a
  different user, turn on "Let every user on the server read it". Every account on the server can
  then read finished files from every space, regardless of who has access in apitorrent. Unless
  apitorrent runs as root, `/etc/fuse.conf` must have the line `user_allow_other` (it is often
  there, commented out).
- **As a systemd service**: the installed service is sandboxed. It can't write to system folders,
  can't gain privileges through helpers such as `fusermount3`, and has its own view of the file
  system, so other programs can't see what it mounts. To use the folder, you have to turn these
  protections off; the service then relies on normal Linux user permissions. If that is fine with
  you, run `sudo systemctl edit apitorrentd`, add the lines below, and then run
  `sudo systemctl restart apitorrentd`. You only do this once:

  ```ini
  [Service]
  NoNewPrivileges=no
  PrivateTmp=no
  ProtectSystem=no
  ProtectKernelTunables=no
  ProtectKernelModules=no
  ProtectControlGroups=no
  RestrictSUIDSGID=no
  LockPersonality=no
  ```

- **In Docker**: the container must run as root, with permission to mount, and without AppArmor.
  That removes most of its isolation from the host. New files in `/config` and `/downloads` will
  also belong to root. Create an empty `/srv/media` on the host, add these options to `docker run`,
  and enter `/media` in Settings:

  ```sh
  --user 0:0 --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  -v /srv/media:/media:rshared
  ```

  A media server in a container of its own needs `-v /srv/media:/media:ro,rslave`, or it won't see
  the files after apitorrent restarts.
- **To keep the sandbox, or on another machine**: get a link to a folder, and let rclone mount it,
  with `rclone mount --read-only --http-url "https://…/Show/" :http: /srv/media`. This shows only
  that folder, and only for as long as the link works.

#### On your TV (DLNA)

apitorrent can be a media server for the TVs, consoles, and players on your network. They find it
automatically, list the films, music, and pictures you share, and play them, even while they are still
downloading. Files are sent as they are, so a TV plays only the formats it supports.

Subtitle files that come with a film are listed with it. Players that look for `Film.srt` to match
`Film.mkv` find them too, even when the file is named `Film.en.srt` or is in a `Subs` folder. To leave
subtitles out, turn off "Subtitle files" in the media server settings.

It is off until a server admin turns it on in Settings → Media:

1. Choose what to share: everything in a [space](#spaces) or only some labels, plus any folders on the
   server. At first, nothing is shared.
2. Turn on "Media server for TVs (DLNA)", choose each network your TVs are on, and save.
3. On the TV, open its media player or list of sources, and choose "apitorrent".

At the top are four folders, organized from file and torrent names only:

- **Movies** lists films by title and year. A video not named like an episode goes here.
- **Movies by Year** has a folder for each year, newest first, and **No Year** for films without one.
- **Shows** groups episodes by show and season. A show with only one season opens straight to its
  episodes.
- **Recently Added** has the 50 newest films and episodes. When several episodes of a season arrive
  within a day, it shows the season once.

Each film and episode appears once. With one copy, it plays right away; with several, such as an
extended cut or another resolution, opening the entry lists them, highest resolution first (for example,
"4K · Dolby Vision · Blu-ray · 51 GB"). The same file in more than one place is listed once. With TMDB
covers on (see below), copies that match the same entry are grouped together even under different names,
such as a film's original and English titles.

Below those four folders, each shared space or label lists everything torrent by torrent, including
duplicates, music, and pictures. Any folders you share from the server appear alongside them.
If your player has search, it looks through this server and any other apitorrent servers shown here,
ignoring dots, dashes, and accents.

**Files that aren't in a torrent.** Share a folder on the server to add films, music, and pictures that
don't belong to any torrent, such as older downloads. Films go in **Movies** and **Shows** with the rest,
and new files show up within a few minutes. apitorrent only reads the folder, and never changes anything
in it. A file that belongs to one of your torrents is shared only if that torrent is, so nothing is
listed twice and unshared torrents stay private. Hidden files, symbolic links, and other file types are
left out.

**Covers.** apitorrent uses pictures next to your files as covers, such as `poster.jpg`, `cover.jpg`, or
`folder.jpg`. For everything else, turn on "Get covers from TMDB" in Settings → Media. apitorrent then
gets posters for films, shows, and seasons, and a picture for each episode, from
[The Movie Database](https://www.themoviedb.org) (TMDB). This is off by default, and needs a free TMDB
account and its API Read Access Token.

- **What TMDB gets**: your token, which belongs to your TMDB account, your server's public IP address,
  and the titles, years, and season numbers from the names of the films and shows you share. It gets no
  full file names, folders, or torrent details. A video with neither a year nor something like "1080p"
  in its name isn't looked up, so most home videos aren't, but one named "Wedding 2023" is.
- When apitorrent can't tell which film or show a name means, it shows no cover instead of a wrong one.
- apitorrent keeps the covers on your server, so your TVs and players never contact TMDB.
- Media from your other servers uses their covers, so turn this on where the files are.
- Not every TV or player shows covers, and some show them for films but not for folders.

This product uses the TMDB API but is not endorsed or certified by TMDB.

**DLNA has no sign-in.** Everyone on the networks you choose can see and play what you share, so
choose ones you trust. Only devices on those networks can connect. They see the names of your torrents
and files, but no trackers, file paths on the server, or anything else in apitorrent.

- **Firewall**: let in TCP port 8743 (you can change it) and UDP port 1900 from your network.
- **Several networks**, such as home and guest networks: TVs can find only servers on their own
  network, so the machine running apitorrent needs a network interface on each (for example, a VLAN
  interface). Every network you choose sees the same shared media.
- **In Docker**: TVs can find the server only with [host networking](#docker).
- **Tested with** Kodi 21 and VLC 3. If your TV can't find or play something, please
  [tell us](https://github.com/cinderblock/apitorrent/issues) which TV it is.
- **Not on TVs yet**: files inside archives.

**From your other servers.** An apitorrent at home can also show the media of your other apitorrent
servers, such as a seedbox. Each one is a folder on the TV. If there is only one, and the server at home
has no media of its own to show, the TV opens straight to that server's Movies and Shows. Everything plays
through the server at home, and the other server doesn't need DLNA.

1. On the other server, open Settings → Media, choose what to share, and save. DLNA doesn't need to
   be on there.
2. There, under "Shared media access", press "Create token", and name it for your server at home. The
   token can read that space's shared media and nothing else, and you can revoke it there at any time.
3. At home, open Settings → Media and add the server under "Media from other servers": a name for its
   folder, its `https://` address, and the token. If it uses a self-signed certificate, also enter the
   pairing code from Settings → HTTPS on the other server.
4. If the media server for TVs isn't on at home yet, turn it on, as above.

**Several addresses.** If the connection to the other server is sometimes slow, put a reverse proxy on a
machine closer to home that forwards `/api/v1/media/shared` to that server. Then add the proxy's
address with "Edit" next to the server. While copying a film, apitorrent measures the addresses and uses
the fastest one. If one stops working, it switches to another. To prefer one address over the others,
give it a lower priority number (for example, 1 before 2). Addresses without a number come last. Each
address can also be set to use only TCP or only UDP for large files. To give TCP and UDP different
priorities, list the address once for each. The server's API token is sent to every address you add, so
only add addresses you trust. If you entered a pairing code, every address must use the same
certificate key.

**Through a proxy.** Each address can have a proxy, for a network that needs one or to try another route
to the other server. List the same address once with the proxy and once without. Give the one you prefer
a lower priority number, or leave both without one to use the faster. A proxy is never used unless you
choose it.
- **Custom** takes an address that starts with `socks5h://`, `socks5://`, or `http://`, such as
  `socks5h://name:password@proxy.example.com:1080`. With `socks5h://`, the proxy looks up the server's
  host name. With `socks5://`, it is looked up on your side. For an SSH tunnel, run
  `ssh -D 1080 seedbox.example.com`, and enter `socks5h://127.0.0.1:1080`.
- **System** uses the proxy set on the computer that connects (not your browser): the environment
  variables `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY`, or else the HTTP proxy in the settings of Windows
  or macOS. A background service only sees the variables that are set for that service, not those in your
  shell. Automatic configuration scripts (PAC) aren't read. If no proxy is set, it connects directly.

An address with a proxy uses only TCP. The certificate is checked as usual, so the proxy can't read your
files or your API token.

**Shared media access.** On the server that has the files, Settings → Media lists every computer and
server that can access its shared media: the current speed, the address it connects from (or the relay's, if
it uses one), and how much data was sent to it in the last 24 hours, in the last 30 days, and in total. If a
device is lost or stolen, select "Revoke access" next to it. That stops any active stream or download from
this server without affecting other devices. Files already saved on the device stay on its disk. "New
secret" replaces a device's token: the old one stops working at once, and the name and totals stay. Put
the new one in the device's config file, or under "Edit" next to the server in "Media from other servers".

**Faster transfers over UDP.** On a long-distance connection that loses packets, UDP can be much faster
than HTTPS. It is off by default. To let your server at home try it, turn on "Faster transfers to other
servers (UDP)" in Settings → Media on the server that has the files. Allow its UDP port (8744 by default)
in the firewall, publish it if the server runs in Docker (`-p 8744:8744/udp`), and forward it on the router
if there is one. There is nothing to set up at home. While copying a film, apitorrent measures UDP and
HTTPS and uses the faster one. If UDP can't connect, it stays on HTTPS. If you also use an extra address
through a reverse proxy (a relay), forward the same UDP port from that machine to the server. The relay
can't read the UDP packets it forwards, but its HTTPS reverse proxy can read what passes through it, so use
a relay you trust.

The connection between the servers is always encrypted, and the server's HTTPS certificate is always
checked. Over UDP, the server at home accepts only the key that the other server gave it over HTTPS.
Backups include these servers and their tokens, except backups made without passwords.

**When the connection is slow or drops.** Turn on "Keep a copy of what plays" in Settings → Media at
home. When a film or song starts playing, the server at home downloads all of it as fast as it can,
with any subtitles and cover, while the TV plays the copy. It uses several connections at once, and
changes how many as the speed changes. Once the file finishes downloading, it plays
to the end even if the other server is unreachable. Before that, it plays only the part already
downloaded. You can also start it again: while the other server is unreachable, its folder on the TV
lists only complete copies.

- Copies stay until apitorrent needs the space. It deletes the copies played longest ago first, and
  never deletes one that is playing. The size limit is 50 GiB by default. Leave it blank to use the
  whole disk, keeping at least 5 GiB free (or "Keep free on each disk" in Settings → Files, if
  higher). If something else fills the disk, apitorrent deletes copies to free space.
- Browsing doesn't start a full download. A file counts as playing only after the TV has read enough
  of it, over a few seconds.
- apitorrent deletes a copy when the other server stops sharing the file, or when you remove that
  server at home. Turning the setting off or changing the folder deletes all copies. The originals on
  your other servers always stay.

**A small server that is always on.** TVs can only find a server that is running. If your computer
isn't always on, run apitorrent on something that is, such as a home server or a Raspberry Pi 4 or
newer. It needs no torrents of its own: add your other servers to it as above, and turn on the media
server for TVs there. In Docker:

```sh
docker run -d --name apitorrent-tv --restart unless-stopped \
  --network host -e APITORRENT_API=127.0.0.1:8742 \
  -v apitorrent-tv:/config \
  ghcr.io/cinderblock/apitorrent:latest
```

`docker logs apitorrent-tv` shows the setup link. From another computer, open it through
`ssh -L 8742:localhost:8742 your-server`, or set up [built-in HTTPS](#built-in-https). You can also
[set it up from the command line over SSH](#signing-in), without a browser.

**Only the part for TVs.** `apitorrent-dlnad` is a small program for a machine at home. It shows the
shared media of one apitorrent server elsewhere to the TVs on the home network, and does nothing else: no
torrents, no web UI, and no accounts. It suits a machine whose only job is to play from your seedbox. To
set one up on Linux:

1. On the seedbox, open Settings → Media, choose what to share, and save.
2. Under "Shared media access", press "Create token", and name the machine it is for. The token can only
   read shared media.
3. Where the new token is shown, press "Download config with this token…". Check the settings, and download
   `apitorrent-dlnad.yml`. It has the token, the seedbox's addresses, and the name your TVs show.
4. Put that file in a folder with
   [`install-dlnad.sh`](https://github.com/cinderblock/apitorrent/releases/latest/download/install-dlnad.sh),
   such as on a USB stick.
5. In that folder on the machine at home, run `sudo sh install-dlnad.sh`. It downloads the program for that
   machine to `/opt/apitorrent-dlnad`, and systemd starts it from then on. Run it again to upgrade, or with
   `--uninstall` to remove it. With `--download`, the script only downloads the program, into its own folder.

On Windows and macOS, download the program from the
[latest release](https://github.com/cinderblock/apitorrent/releases/latest) (`apitorrent-dlnad-*`), make it
executable on macOS, and start it with the config file in the same folder.

You can also write the config file yourself:

```yaml
upstream:
  urls:
    - https://torrents.example.com
  token: …

tv:
  interfaces: [auto]

cache:
  max-size: 100 GB
  min-free-space: 20 GB
```

- **`token`** is an API token of the apitorrent server for shared media: "Create token" under "Shared media
  access", or `apitorrent tokens create "Living room PC" --for media`. If that server uses a self-signed
  certificate, also set `pairing-code`.
- **`urls`** are all the addresses of that server, such as its own and a [relay](#on-your-tv-dlna) closer to
  home. The API token is sent to each, so only add addresses you trust. If one fails, another is used. The log
  shows at startup which ones work. An entry can say more:

  ```yaml
  urls:
    - https://torrents.example.com
    - url: https://relay.example.com
      priority: 1
      transport: udp
  ```

  - `priority`: lower numbers are tried first (for example, 1 before 2). Addresses without one come last.
    If several share the same priority, large files use the fastest.
  - `transport`: large files from this address use only `udp` or only `tcp`. Without it, they use
    whichever is faster. Lists and covers always use HTTPS over TCP. To give UDP and TCP different priorities,
    list the address once for each.
  - `proxy`: reach this address [through a proxy](#on-your-tv-dlna), such as `socks5h://127.0.0.1:1080`, or `system`
    for the proxy set on this machine (connects directly if none is set). An address with a proxy uses only TCP.
- **`interfaces`** are the network interfaces your TVs are on, such as `eth0`. `auto` is the one that
  connects the machine to its router. It never picks one with a public address.
- **`mp4`** under `tv` offers each MKV film as MP4 too, for TVs and set-top boxes that can't play MKV. The
  player picks one. Nothing is re-encoded: the MP4 has the same video and sound, and is made while it plays.
  The default, `also`, lists the MP4 after the MKV. If a player still doesn't play MKV films, set
  `mp4: first`, since some only try the first format. `off` lists only the MKV. The MP4 needs H.264,
  HEVC, or AV1 video, and leaves out subtitles inside the MKV, and TrueHD, PCM, and Vorbis sound.
- **`players`** under `tv` sets `mp4` for specific players that need a different setting from the rest:

  ```yaml
  tv:
    players:
      - name: SomeBox
        mp4: first
      - address: 192.0.2.40
        mp4: off
  ```

  Each entry needs `mp4`, and a `name`, an `address`, or both (then both must match). The first entry that
  matches a player counts. Players without one use the `mp4` setting directly under `tv`.

  The first time a player browses, the log has a line such as
  `a player browses the media player=192.0.2.40 name="SomeBox/1.0" mp4="first"`. Use any part of that `name`,
  ignoring case. It isn't the name you gave the TV. `player` is its address: give it a fixed one in your
  router, or it may change. `mp4` is only there if an entry matches, so you can check that yours works.

  If you pick films in a phone app and play them on a TV, the app does the browsing, so match the app
  instead of the TV.
- **`subtitles: false`** under `tv` leaves out the subtitle files that come with films.
- **`cache`** keeps copies of what plays, as above. `max-size` limits what all copies take,
  `min-free-space` is how much stays free on the disk, and you can set either or both. Without them, it
  keeps no copies, and deletes those it had.

`apitorrent-dlnad --example` prints an example config file with every setting explained, and `--config` loads one from
another path. Versions before 0.6.8 used TOML. Existing `apitorrent-dlnad.toml` files still work for now. You can also
set everything except `players` with environment variables, and everything except `players` and the token
with options (see `--help`), so it runs without a file too. `--mp4` replaces only the `mp4` setting directly
under `tv`, not those of `players`. For example:

```sh
APITORRENT_DLNA_TOKEN=… apitorrent-dlnad --upstream https://torrents.example.com \
  --interface auto --max-size '100 GB'
```

It reads its settings only when it starts, so restart it after a change. Its log shows which players
connected and which formats they asked for. Its copies, and the ID that TVs know it by, are in the folder
`apitorrent-dlnad-data` next to the config file, or next to the program without one. To use another
folder, set `data-dir`. In the [firewall](#on-your-tv-dlna) of the machine at home, let in TCP port 8743
(or the port you chose) and UDP port 1900 from your network.

#### From a web server you already run

If a web server already lists the download folder, such as nginx with `autoindex`, the web UI
can use it instead. A server admin adds the folder's address in Settings → Files → Storage roots,
next to any `\\nas\…` or `smb://` entries:

```text
https://my-files.server.tld/path/to/downloads/
```

A finished file's **Download** link then goes there, and the save path gets a **Browse** link to
its folder's listing. The first web address of a folder is the one used. The web server sends
the files, with its own access rules:

```nginx
location /path/to/downloads/ {
    alias /srv/torrents/;   # the daemon's download folder
    autoindex on;
    auth_basic "Downloads"; # optional; never put the password in the address
    auth_basic_user_file /etc/nginx/downloads.htpasswd;
}
```

Saving the address (or **Check web address**) has the daemon fetch the folder's
`.apitorrent-root` marker through it, to confirm it is the right folder. The check is only
advice: links show either way, since the daemon may not reach an address your browser can, or
be let past a sign-in. nginx's listing hides dotfiles but serves them; a rule that denies
`/\.` paths makes the check fail with HTTP 403.

## From the command line

`apitorrent` controls a server, on the same computer or another. The Linux installer and the
container image include it. For any other computer, download it from the
[latest release](https://github.com/cinderblock/apitorrent/releases/latest) (the files that
start with `apitorrent-cli`) and name it `apitorrent` (`apitorrent.exe` on Windows). On Linux and
macOS, make it executable.

```sh
apitorrent login https://torrents.example.com   # approve this computer in your browser
apitorrent list --state downloading
apitorrent add some.torrent --to /srv/films --label films --tag new
apitorrent add https://files.example.com/disc.iso   # any other file works too
apitorrent show 3fa9                            # the first 4 characters of its id, or more
apitorrent link 3fa9 --file episode.02          # a link to one file, for a player
apitorrent limits 3fa9 --down 2M --up none
apitorrent remove 3fa9 --trash
apitorrent tokens create backup-script --days 90   # an API token; `tokens roll` replaces it
```

`apitorrent --help` lists the commands: `list`, `show`, `add`, `start`, `stop`, `recheck`,
`announce`, `remove`, `move`, `label`, `tag`, `limits`, `stats`, and `tokens`. `apitorrent
<command> --help` has each one's options. `tokens` lists, creates, rolls, and revokes API tokens.
For that, allow this computer to manage your account when you approve `apitorrent login`.

- **Signing in.** `login` shows a page to open in a browser where you are signed in. Without a
  browser, `login --token` asks for an API token, or for a one-use token from `apitorrentd
  register-device`. No token is ever an option of a command, so none ends up in your shell's
  history. Sign-ins are kept in a file that only you can read. `apitorrent logout` removes this
  computer from the server too. An API token stays valid until you revoke it (Account → API
  tokens).
- **Several servers.** Sign in to each, then choose with `--server NAME` or
  `apitorrent servers --default NAME`. `--space` works in another space.
- **A link with a passkey** in it is best piped in, so that it stays out of the history:
  `apitorrent add -` reads links or a `.torrent` file from standard input.
- **Scripts.** `--json` answers with the same JSON as the API. `list --ids` prints ids for another
  command to read:

  ```sh
  apitorrent list --label iso --ids | apitorrent stop -
  ```

  A script that never signed in takes an API token from a file: `--token-file FILE` (or
  `APITORRENT_TOKEN_FILE`), with the address in `--server` (or `APITORRENT_SERVER`).
- **Exit codes**: 0 done, 1 something failed, 2 wrong usage, 3 no match or several
  matches, 4 not signed in or not allowed, 5 the server can't be reached or its certificate isn't
  trusted.
- **Your language.** It speaks your terminal's or your system's, if apitorrent has it. `LC_ALL=C`
  gives English. `--json` and the exit codes are the same in every language.
- **Completion** for bash, zsh, fish, elvish, and PowerShell: `apitorrent completions --help`
  says where each shell's goes.
- **In the container**: `docker exec -it apitorrent apitorrent login --token`, then for example
  `docker exec apitorrent apitorrent list`.

## AI assistants

An AI assistant, such as Claude Code, Claude Desktop, or VS Code, can list your torrents, find out
why one is stuck, add new ones, and control them. It connects over MCP (Model Context Protocol),
which is off until a server admin turns it on in Settings → Network → AI assistants.

Make an AI assistant token on your Account page. It works only for MCP, can be read only, and
never gives the assistant more rights than you have. Removing torrents takes two calls, so the
assistant can show you what would go before it confirms, and files go to the trash by default.
[Connecting an AI assistant](docs/mcp.md) has the steps.

## Prometheus

`/metrics` has the server's figures in Prometheus' text format: torrents by state, speeds, bytes
transferred, peers, connections, whether the peer port is open, and memory.

It needs an API token (Account → API tokens), like the rest of the API; a read-only one is
enough. A token shows the space it was made in. A server admin's token also shows the figures of
the whole server.

```yaml
scrape_configs:
  - job_name: apitorrent
    scheme: https
    authorization:
      credentials_file: /etc/prometheus/apitorrent-token
    static_configs:
      - targets: ["torrents.example.com"]
```

- **Several spaces**: a job for each, with a token from each. Every series of a space has its
  short name in the label `space`.
- **Under a path**: add `metrics_path: /torrents/metrics`.
- **Each torrent**: add `params: { torrents: ["true"] }` for every torrent's progress, speeds,
  peers, and bytes transferred. Each series has the labels `space` and `id`, and
  `apitorrent_torrent_info` adds the torrent's name, label, and state. That is nine series a
  torrent, so many torrents make a lot of them.
- No label holds a tracker's address or a passkey.

## Updates

The daemon looks for a new published release once a day and tells admins in the web UI
(a button in the toolbar, and Settings → Updates). Install it from there, or on the
command line:

```sh
apitorrentd update --check   # is there a newer release?
apitorrentd update           # install it; restart the daemon afterwards
```

An update installs only if it is signed with apitorrent's update key, is newer than the
running version, and matches the SHA-256 in the signed manifest. The daemon replaces its
own executable, so it needs write access to the executable's directory. A daemon that a package
manager installed (in `/usr/bin`, or by Homebrew) is updated that way instead, and doesn't check. After an install from the
web UI it restarts by itself: under systemd it exits and lets the unit restart it (use
`Restart=on-failure`), otherwise it starts itself again. Settings → Updates can turn the
daily check off, or install new releases automatically.

The restart waits until nobody has watched or downloaded a file from the server for 10 minutes, so it doesn't cut
off a film. Torrents' peers don't count, because they reconnect by themselves. After 24 hours it takes the next moment when
no file is being sent. **Restart now**, in the same places, doesn't wait, and neither does a release that is signed as an
urgent security fix.

A script of your own that replaces the program can ask the same question. Run this as the daemon's user (or root), with the
daemon's settings:

```sh
apitorrentd ready-to-restart   # exit code 0: now is fine, 3: not yet, 1: it can't tell
```

With `--waited <seconds>`, how long the script has been waiting, the 24 hours apply there too.

Packages that keep apitorrent up to date themselves run it with `--no-update-check` (or
`APITORRENT_NO_UPDATE_CHECK=true`): no daily check, no update endpoints and no update
buttons. `apitorrentd update --check` still says what's new; `apitorrentd update` refuses
to install.

The desktop app checks too, and offers "Install and restart". In "This computer" mode
that also updates the engine running inside it.

Builds without `release/update-signing.pub` (forks, or before the key is made) say when
a new release exists but never install it. See `release/README.md`.

## The desktop app

The desktop app keeps a list of **servers**. Switch between them from the menu at the top
left, and add or edit them on the Servers page (Settings → Servers). Each is one of two
kinds:

- **A server**: a thin client to a daemon (a seedbox, a NAS). The server's certificate is
  trusted in one of three ways, and never skipped:
  - it's from a public CA, or one this computer already trusts;
  - it's from your own CA (import its certificate on the Servers page);
  - **pairing**: enter the code the server shows (the SHA-256 of its public key), and the
    app pins that key.

  Then **pair this device**: the app shows a short code and opens the server's pairing
  page in your browser, where you're signed in with your passkey; check the code and
  approve. The app is then a device on your Account page, removable on its own, and with
  a pinned key it works only while the server keeps that key. Passkeys can't sign in the
  app's own window (they belong to the server's web address), which is why it pairs. An
  **API token** pasted there still works instead. Either way the credential
  is kept in the system keychain.
- **This computer**: the engine runs inside the app. It can also serve the web UI to your
  network, with the same rules as the daemon (sign-in required; plain HTTP only behind a
  trusted proxy or if you accept the risk).

**Path mappings** let the app open a server's downloads in your file manager: map a
folder on the server (`/srv/torrents`) to where this computer sees it (`\\nas\torrents`,
`/mnt/torrents`). A mapping is used only after the app reads the server's
`.apitorrent-root` marker through it, so "Show in folder" never opens the wrong place.
"Suggest from the server" fills them in from the **share locators** a server admin sets in
Settings → Files → Storage roots (`\\nas\torrents`, `smb://nas/torrents`,
`nfs://nas/srv/torrents`): on Windows the share is opened by its UNC path, and on macOS and
Linux the app finds where it is mounted. Folders on this computer (mappings, and the
folders of a "This computer" server) can be picked with the system's folder picker.

Closing the window keeps apitorrent in the tray (downloads go on, and a notification says
when one finishes); quit from the tray menu. Clicking a `magnet:` link or opening a
`.torrent` file brings up the Add dialog; installers register both.

## Licence

MIT. See [LICENSE](LICENSE).
