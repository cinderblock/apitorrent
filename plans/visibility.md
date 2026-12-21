# Seeing what's going on

Step 12 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/visibility`.

## Goal

Five things a person expects to be able to see, each landing as its own commit:

1. **Log viewer**: the server's own log, for server admins.
2. **Piece map**: which pieces of a torrent are here, on the way, or missing, and how
   available the missing ones are.
3. **All-time totals** and **speed history**, for the server and each space.
4. **Peer countries**, in the peer list.

## Decisions

### Log viewer
- One small crate, `apitorrent-log`, holds the bounded ring the plugins' logs also use, a
  `tracing` layer that fills one for the server, and the redaction.
- In memory only, at most about 1 MiB of text, and the UI says so. The console, journal, or
  container log stays the full record.
- Secrets are taken out as a line is recorded, so nothing downstream can leak them. Debug and
  trace lines are kept from apitorrent's own code only: a library's could hold raw requests.
- A section of Settings (server group, server admins), not a page of its own.

### Piece map
- One byte per piece: 2 bits of state, 6 bits of how many connected peers have it (63 = 63 or
  more). `GET /torrents/{id}/pieces?since=<revision>` answers with the pieces that changed, or
  with all of them. The server keeps the last map only while someone is looking.
- Told apart by fill height and marks, not only colour, with the counts in words.

### Totals and speed history
- Bytes are counted in the engine, per space, where they are counted for a torrent. Removing,
  moving, importing, or adding a torrent again therefore can't change a total.
- Written every 30 s and at shutdown to SQLite, into tiers: a minute (2 days), ten minutes
  (10 days), an hour (400 days), a day (for ever). Only spaces that moved data get a row.
- The server has rows of its own (space 0), so deleting a space doesn't lower its total.
- A server that already has torrents starts with what those torrents transferred here
  (not what an import brought along). The UI says since when, and what it started with.
- No history per torrent: at 900 torrents an hourly tier alone is up to 7.9 million rows a year.
- UI: opened from the sidebar's activity chart and the status bar's speeds. A plain click; the
  right-click there belongs to the chart options of another thread that hasn't landed yet.

### Peer countries
- DB-IP's IP to Country Lite: CC BY 4.0, a new file each month, no key, 4 MB packed.
  `https://download.db-ip.com/free/dbip-country-lite-YYYY-MM.mmdb.gz`. The licence asks for a
  link back on pages that show results, so the credit is under the peer list and in Settings.
- Looked up on the server, never by asking a service about an address. Fetched when someone
  first opens a peer list; can be switched off, or pointed at a file of one's own.

## Findings

- 2026-12-21: DB-IP's December file is there (4,166,653 bytes); next month's is a 404 until it
  is published. [Licence](https://db-ip.com/db/download/ip-to-country-lite).

## Progress

- [x] Log viewer
- [x] Piece map
- [ ] Totals and speed history
- [ ] Peer countries
- [ ] Memory measured
- [ ] Gemini review of the text
- [ ] Step 12 ticked, CI green, deployed

## Things not to do

- Never send a peer's address anywhere.
- No page of its own without asking the user.
