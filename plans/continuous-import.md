# Going on importing from another client

## Goal

Asked 2026-12-25: "I think we need a continuous import option/mode". After an import, torrents still get added to the other client. Bring those in as they appear, without running the wizard again.

## Decisions

The user, 2026-12-25: new torrents **wait** by default (paused here, still running there). Taking them over automatically is a choice on each followed client.

By the agent (the user can overrule):

1. Works for every client the import knows, on this machine only. No new page: a row in the wizard, and a card in Settings → Import.
2. The client's files are read every minute. A torrent comes in at the second look that finds it, and a leftover `.torrent` file waits until the client lists it.
3. What was left out, or removed here, stays out. Later changes there aren't copied, and nothing is removed because it was removed there.
4. No login is stored, so where a client asks for one, torrents to be taken over wait.
5. Not in backups: it is about a client on this machine.

How it works: `docs/architecture.md`, "Going on importing", and `crates/apitorrent-core/src/following.rs`.

## Steps

- [x] Server: `following`, migration 41, `/import/following`, tests.
- [x] Web: the wizard's row, the Settings card, tests.
- [x] Copy review (Gemini 4 Neon).
- [x] Translations.
- [x] All checks.
- [x] On `master`, and part of 0.6.2.

## Findings

- The readers leave out a torrent they can't read and only warn, so the card shows the last look's warnings too.
- An import with no ids in its filter takes every torrent. The wizard starts none when nothing is ticked.
- CI failed once with `timed out: moved over` in `an_import_can_move_everything_over`. The import was right: the list could miss a change that came right after it looked, and went on showing the torrent as paused. Older than this feature, and fixed in `2690d988`.
