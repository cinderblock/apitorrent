# Launch copy (drafts)

Drafts for the launch posts. Not final until Gemini 4 Neon has reviewed them and the user
has said yes to the exact text for each venue. Venue rules are in
[`publish-and-adoption.md`](publish-and-adoption.md).

## Core post (Reddit, long form) — draft 2 (after Neon review 1)

**Title:** I've been building apitorrent, a BitTorrent client in Rust with a headless
daemon, web UI, and plugins (early preview, looking for feedback)

**Body:**

I've been building a BitTorrent client called apitorrent, and it's at the point where
I'd like other people to try it and tell me what's wrong with it.

https://github.com/cinderblock/apitorrent (MIT)

Up front: it's a month old, and I built it with a lot of help from Claude, with me
steering the design and reviewing the work. The protocol core has simulation tests and
fuzzers, and every commit is public, but it's early: try it on things you can afford to
lose, like Linux ISOs. Private trackers won't have it on their allowed-client lists yet.

My torrents live on a headless seedbox, so it's built around a daemon on the server, a
web UI (passkey sign-in), and a desktop app that connects to it or runs the engine
itself. All of them, plus the CLI and plugins, use the same REST API. I've enjoyed
Deluge and other clients for years; apitorrent takes ideas from them and tries a few of
my own:

- **A content library.** A new torrent reuses files you already have, by hard link, so a
  season pack picks up the episodes you already have instead of downloading them again.
- **Its own engine, in Rust.** v1, v2, and hybrid torrents, uTP, DHT, PEX, local
  discovery, encryption, web seeds, and SOCKS/HTTP proxies. Private torrents stay off
  DHT, PEX, and local discovery.
- **Sandboxed TypeScript plugins.** Each runs in its own V8 isolate with only the
  permissions you approve. Included: RSS, add-from-link, and a qBittorrent Web API layer
  so Sonarr, Radarr, Prowlarr, autobrr, and cross-seed can connect (a few differences
  are listed in the README).
- **Spaces.** One daemon can hold several separate setups, each with its own storage,
  limits, and members, behind one peer port.
- **Try it alongside Deluge.** Import from a Deluge config, with a preview first:
  torrents keep their files, progress, labels, limits, and totals, without a recheck.
  Each one is paused in Deluge before it starts here.

Desktop installers (Windows, macOS, and Linux), standalone daemon binaries, and a
systemd install script you can read first are on the
[releases page](https://github.com/cinderblock/apitorrent/releases/latest). No Docker
image yet; it's next on the list.

Bug reports, feature requests, and "this is confusing" are all welcome, here or as
GitHub issues.

## Show HN — needs the user's own words

HN's guidelines say "Don't post generated text or AI-edited text", so the first comment
must be written by the user. Title (68 characters, limit 80):

**Title:** Show HN: apitorrent – Rust BitTorrent daemon, web UI, and V8 plugins

**URL:** https://github.com/cinderblock/apitorrent
