# Launch copy (drafts)

Drafts for the launch posts. Not final until Gemini 4 Neon has reviewed them and the user
has said yes to the exact text for each venue. Venue rules are in
[`publish-and-adoption.md`](publish-and-adoption.md).

Sentences about the user (their role in the AI disclosure, "the part I use most") need
the user's confirmation or rewrite.

## 1. r/selfhosted New Project Megathread comment — draft 3 (after Neon review 2)

**apitorrent**: https://github.com/cinderblock/apitorrent (MIT)

I'm building a BitTorrent client for my own headless seedbox: a daemon, a web UI
(passkeys by default, passwords optional), a desktop app, and one REST API under all of
them.

**AI disclosure:** it's a month old. Claude wrote most of the code; I directed the
design, specs, and review (almost every commit is co-authored in git). It's an early
preview: try it on Linux ISOs, not anything you care about.

- Its own Rust engine (v1, v2, and hybrid torrents; uTP, DHT, PEX, and SOCKS/HTTP
  proxies), with simulation tests and fuzzers
- A content library: new torrents reuse files you already have, by hard link
- Sandboxed TypeScript plugins (RSS, add-from-link, and a qBittorrent Web API layer for
  Sonarr, Radarr, Prowlarr, autobrr, and cross-seed)
- Spaces: separate setups in one daemon, each with its own storage and members

To try it: pull the Docker image `ghcr.io/cinderblock/apitorrent` (Compose example in the
README), or get the systemd install script and desktop installers for Windows, macOS, and
Linux from the releases page.

## 2. Long form (Rust users forum, r/seedboxes, r/homelab) — draft 3

**Title:** apitorrent: a new BitTorrent daemon in Rust with a hard-linked content library
and sandboxed plugins (early preview)

**Body:**

I'm building apitorrent for my own seedbox and would like early testers to break it.

https://github.com/cinderblock/apitorrent (MIT)

Up front: it's a month old. Claude wrote most of the code; I directed the design, specs,
and review (almost every commit is co-authored in git). Try it on Linux ISOs, not
anything you care about.

It runs as a daemon on the server, with a web UI (passkeys by default, passwords
optional) and a desktop app that connects to it or runs the engine itself. The UI, the
desktop app, the CLI, and plugins all use the same REST API. I've enjoyed Deluge and
other clients for years, and apitorrent borrows ideas from them along with some of its
own.

The part I use most is the content library: a new torrent reuses files you already
have, by hard link, so a season pack picks up the episodes already on disk instead of
downloading them again.

The engine is its own, in Rust: v1, v2, and hybrid torrents, uTP, DHT, PEX, local
discovery, encryption, web seeds, and SOCKS/HTTP proxies. Private torrents stay off DHT,
PEX, and local discovery.

Plugins are TypeScript, each in its own V8 isolate with only the permissions you
approve. Included: RSS, add-from-link, and a qBittorrent Web API layer so Sonarr, Radarr,
Prowlarr, autobrr, and cross-seed can connect (the README lists where it differs).

Also: spaces (separate setups in one daemon, each with its own storage, limits, and
members), and a Deluge import with a preview, which can bring torrents in paused, with
their progress, labels, and limits, without a recheck.

To try it, there's a Docker image at `ghcr.io/cinderblock/apitorrent` (amd64 and arm64;
the README has a Compose example). Desktop installers (Windows, macOS, and Linux), daemon
binaries, and a systemd install script are on the
[releases page](https://github.com/cinderblock/apitorrent/releases/latest).

Issues and feedback welcome, here or on GitHub.

## 3. r/rust — outline, draft after 1 and 2 settle

Lead with the deterministic protocol core (simulation tests), the cargo-fuzz targets
(bencode, `.torrent`, peer wire, DHT, tracker responses, Deluge's pickle), and plugins on
embedded V8 with capability checks. Two or three paragraphs, no feature list. *arr
compatibility and Deluge import in one sentence. Same blunt AI disclosure, pointing at
the commits and tests.

## 4. Show HN — needs the user's own words

HN's guidelines say "Don't post generated text or AI-edited text", so the first comment
must be written by the user. Title (68 characters, limit 80):

**Title:** Show HN: apitorrent – Rust BitTorrent daemon, web UI, and V8 plugins

**URL:** https://github.com/cinderblock/apitorrent
