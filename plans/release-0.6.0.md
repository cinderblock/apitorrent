# Release 0.6.0

The user, 2026-12-23: yes to preparing a release with the copies of what TVs play (`plans/media-cache.md`), because a small server that is always on gets it only from a release.

## Decisions

- 0.6.0, not 0.5.1: new features, and the database format changes (migration 38, files from links).
- The version commit and the notes go to `master` first. **Tag and publish only on the user's yes** to the version and the notes, as for the releases before it.
- Work that is still being built (Usenet downloads) stays out. The tag goes on a commit of `master` whose CI is green.

## Steps

- [x] Version 0.6.0 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.0.md`
- [x] Gemini's review of the notes, and of the README's tip on setting up without a browser
- [x] The fix below: the new test fails on the code before it (27 connections for one film) and passes with it
- [ ] CI green on `master`
- [ ] The user's yes, then tag, `release.yml`, `smoke.yml` on the draft, publish, `smoke.yml` again, packages and Homebrew
- [ ] The always-on server at home takes the new image: turn on the copies there, with the folder left empty

## Findings

- **A copy was fetched partly twice on a slow connection.** `a_film_goes_on_without_the_connection` failed once on CI ("45,757,876 bytes carried for a film of 40 MB"). When a part arrives, the player that waited for it still counts as waiting until it wakes. If the fetch looked in that moment, it took the player for one that waits elsewhere, broke off its request, and asked again. That could happen once per MiB, and each time what was on its way was lost. Now a player whose part is here doesn't count as waiting (`State::waiting` in `media/cache/film.rs`).
- Setting up a server without a browser works from the command line alone, checked with the 0.5.0 image: `login --token --first-admin` with the setup token, and `register-device` piped into `login --token`. The README said so only for the desktop app.

## Later, if the user wants it

- The command line has no command for settings or media servers, so a script has to call the API itself. `apitorrent api GET /settings` would close that.
