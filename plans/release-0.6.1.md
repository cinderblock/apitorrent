# Release 0.6.1

The user, 2026-12-25: yes to publishing 0.6.1 with everything on `master` since 0.6.0, once its CI run is green. A small server that is always on gets the new TV folders and search only from a release.

## Decisions

- The number 0.6.1 is the user's yes. It has new features and new database migrations (Usenet), so 0.6.0 can't open the database afterwards, and the notes say so at the top and under Upgrading.
- The tag goes on a commit on `master` whose CI is green, with the notes in it (`release.yml` reads them from the tag).

## Steps

- [x] Version 0.6.1 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.1.md`
- [x] Gemini's review of the notes
- [x] CI green on the tag: run 51836895796
- [x] Tag `v0.6.1` on `e054a762`, at 11:01 AM PST, before CI was done, to save time. Publishing still waits for CI on the tag (run 51836895796)
- [x] `release.yml` (run 51833258799, third try) made the draft. Its body is the notes on `master`, which are newer than the tag's
- [x] `smoke.yml` on the draft: 51840740401
- [x] Published 2026-12-25 12:17 PM PST (20:17Z). `image-tags.yml`, `packages.yml`, Homebrew (`78e55e7c`), and `smoke.yml` on the published release (51842566431) all passed
- [x] The always-on server at home runs 0.6.1 since 11:22 AM PST, from the tag's image before the release is published (the user, 2026-12-25: yes). Searching from the top there finds things on the other server

## Findings

- **The Linux desktop bundle failed twice on `http status: 503`** (2026-12-25): the Tauri bundler downloads small tools from GitHub while it builds the AppImage, and gives up on the first error. The release workflow now tries again, up to three times. The tag has the old workflow, so for 0.6.1 the job is run again.
