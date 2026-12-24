# Memory in the status bar

## Goal

The status bar shows the memory all of apitorrent uses. With several spaces, a click
switches it to the page's space and back. Hovering breaks it down by the spaces the user
may see.

## Decisions

- **One segment, in place of "Piece memory X of Y"**: that number and its limit moved into
  the hover.
- **The whole process** is its physical memory (`memory-stats`: resident set, or working set
  on Windows), with `always_use_statm` on Linux: reading `smaps` walks every mapping, too
  slow to poll on a big seedbox.
- **A space is charged what can be counted**: its torrents' pieces being downloaded (each
  torrent's share of the session's memory budget) and their metadata (`Torrent::memory_size`,
  taken once when the torrent is added). The allocator can't say whose the rest is, so
  connections, the DHT, the database, plugins and the program stay in "everything else".
- **Privacy:** `GET /api/v1/memory` names only the spaces the caller may use (a token: its
  own). What other spaces hold is in "everything else", and the response doesn't say they
  exist.
- **A torrent in several spaces** counts in each, and once in "everything else"'s sum; the
  hover says so when it happens.
- The click's choice is kept in localStorage. With one space a click pins the hover.
- Polled every 5 s. A daemon without the route shows no segment.

## Progress

- [x] Engine: a torrent's own share of the memory budget, on its handle
- [x] Types, core (`memory.rs`), route, docs
- [x] Web: segment, hover, tests; rendered in light and dark
- [x] Checks: clippy, the Rust tests (Linux), web typecheck and tests; a real daemon's figure
      matches the kernel's RSS
- [x] Pushed (`ae57d2e`), CI green on Linux, Windows, and macOS
- [x] Copy review by Gemini 4 Neon (2026-12-19). Taken: "Memory 50.0 MiB (TV)", an open-ended
      "everything else" (a closed list misleads when hidden spaces are in it), and that a
      shared torrent is in memory once. Not taken: new screen reader labels (the disk
      segment has the same pattern) and another title than "All of apitorrent"
- [x] A second Gemini pass (arrived 2026-12-23) on copy since reworked: still applied "Click
      to show memory for TV." (plain "show only TV" read like filtering the list) and "256 MiB
      memory limit" (the tooltip never said memory); translations refilled in every language
