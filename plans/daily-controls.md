# Daily controls

Step 1 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/daily-controls`.

## Goal

1. Blocklist as a setting: a file or a URL, a refresh interval, and "refresh now".
2. Announce now, for one torrent or a selection.
3. Alternative speed limits, with a switch and a weekly schedule.

All of it works from the web UI of a headless server. One commit each.

## Decisions

- **No database migration.** The settings are JSON in `meta`; so is the switch's state. The
  last good blocklist is a file in the data directory.
- **Blocklist**
  - `Settings.blocklist`: `enabled`, `source` (an http(s) URL or a full path on the server),
    `refreshHours` (0: only by hand).
  - Plain text, gzip, or zip. A list with no readable range counts as a failure, so a sign-in
    page or an empty file never replaces a good list.
  - The last good list is cached (`blocklist.cache`) and in force before the first torrent
    starts. A failed refresh keeps it and retries after 5 minutes, doubling up to an hour.
  - `--blocklist` is a second list, always in force beside the setting's.
  - The URL may carry a subscription's credentials: only server admins see its query, and the
    log leaves it out. Errors never quote lines of the file.
  - Goes through the proxy when trackers do (`ProxySettings::for_trackers`). Step 2 (bind to
    an interface) has to cover `core::blocklist::fetch` too.
- **Announce now**
  - A tracker that asked for a minimum interval gets it. Without one: 5 minutes, or the
    regular interval if that's shorter; never under 60 s. Same rule as libtorrent.
  - Too soon: the next announce moves up to the first moment the tracker allows, and the UI
    says which tracker and when.
- **Alternative speeds**
  - They replace the server-wide limits only; group, space, and torrent limits still apply.
  - The switch acts at once. With a schedule, it holds until the schedule's next change.
  - A period is days, a start, and an end; an end at or before the start is the next day.
  - Time zone: the server's, from `jiff`, shown in the UI with the time there.

## Progress

- [x] Blocklist
- [x] Announce now
- [x] Alternative speeds
- [x] Tick step 1 in `feature-gaps.md`
- [x] Review of the new UI text

## Wording review (Gemini 4 Neon, 2026-12-19)

Taken, with two bugs it turned up: the blocklist card said "nothing is blocked" while a
`--blocklist` list was blocking, and the announce toast counted torrents that were only
waiting. "Turn alternative limits on" now asks to save typed limits first, since it uses
the saved ones.

Left as they are: the status bar's switch keeps its short text (its tip explains it), and
the empty refresh interval still reads "Never" beside "hours".

## Quick settings in the status bar (2026-12-20)

The user: "the status bar button needs a right click menu and/or a hover tooltip with quick
settings and with a link to the full settings".

- One panel for hover, keyboard focus, right-click (or the menu key), and a tap, so there is
  one thing to learn and maintain. A click with a mouse still switches; a tap opens the panel
  instead, since touch has no hover.
- `HoverPanel` is the button and panel; `Tip` stays for explanations without controls. The
  panel stays open while the focus is in it, so moving the mouse away doesn't drop an edit.
- In it: the switch, both limits (saved with Save), whether the schedule is followed (when
  there is one), and a link to Settings, Transfers. The schedule's times stay there.
- Saving reads the settings first and writes them back whole, like the settings page: there's
  no route for these alone, and older daemons work.
- Rate units are two buttons instead of a dropdown, everywhere rates are typed.

Gemini 4 Neon's review (2026-12-20): taken nearly whole. The label is part of the button, the
panel stays clear of a phone's keyboard, a second tap closes it, junk and failed saves say why
beside Save, and a panel opened by hovering closes again after a switch or a save unless
something in it isn't saved. Not taken: dropping `aria-expanded` from the switch, which the
role inherits from checkbox.

## Findings

- An edit made while a save is on its way was dropped when the save finished. The panel now
  only clears the edit it sent.

- P2P lists often have commas in the description (`Example, Inc.:1.2.3.0-1.2.3.255`). The
  parser took those for DAT lines and skipped them.
- An announce doesn't change a torrent's summary, so an open Trackers tab went on showing
  the old time. It now reads its statuses when it opens and every 3 seconds.
