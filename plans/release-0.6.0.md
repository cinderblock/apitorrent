# Release 0.6.0

The user, 2026-12-23: yes to preparing a release with the copies of what TVs play (`plans/media-cache.md`), because a small server that is always on gets it only from a release.

## Decisions

- 0.6.0, not 0.5.1: new features, and the database format changes (migration 38, files from links).
- The version commit and the notes go to `master` first. **Tag and publish only on the user's yes** to the version and the notes, as for the releases before it.
- Usenet downloads stay out: they landed on `master` during the preparation (`90547c29`), and the notes don't have them. So the tag goes on the branch `release-0.6.0`, on the commit whose CI is green (`12c5a635`, run 51497184351), as 0.3.1's did. The branch is merged into `master`, which moves on; **don't merge `master` into the branch**.

## Steps

- [x] Version 0.6.0 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.0.md`
- [x] Gemini's review of the notes, and of the README's tip on setting up without a browser
- [x] The fix below: the new test fails on the code before it (27 connections for one film) and passes with it
- [x] CI green on `release-0.6.0`: `12c5a635`, run 51497184351
- [x] The user's yes, given on the condition that the tag sits on the rewritten history. It does: `12c5a635` has none of the old commits, and a scan of its history and files found no private names
- [x] Published 2026-12-24 1:50 AM PST (09:50Z): `release.yml` 51554790878, `smoke.yml` on the draft 51559229283 and on the published release 51559749191, image tags, apt and dnf repositories, and Homebrew (`73f4e9b0`) all passed
- [x] The always-on server at home runs 0.6.0, with the copies on and the folder left empty (2026-12-25). Checked over DLNA: once a player had 15 MiB of a 61 MiB video, all of it was there, and a replay came from the copy with the same bytes

## Findings

- **A copy was fetched partly twice on a slow connection.** `a_film_goes_on_without_the_connection` failed once on CI ("45,757,876 bytes carried for a film of 40 MB"). When a part arrives, the player that waited for it still counts as waiting until it wakes. If the fetch looked in that moment, it took the player for one that waits elsewhere, broke off its request, and asked again. That could happen once per MiB, and each time what was on its way was lost. Now a player whose part is here doesn't count as waiting (`State::waiting` in `media/cache/film.rs`).
- Setting up a server without a browser works from the command line alone, checked with the 0.5.0 image: `login --token --first-admin` with the setup token, and `register-device` piped into `login --token`. The README said so only for the desktop app.

- `a_torrent_on_i2p_is_nowhere_else` failed once on CI (macOS): the random I2P address had `-AT` in it, which the test took for our client's peer id. The peer id was random, as it should be; the test looks only there now.

## Later, if the user wants it

- The command line has no command for settings or media servers, so a script has to call the API itself. `apitorrent api GET /settings` would close that.
