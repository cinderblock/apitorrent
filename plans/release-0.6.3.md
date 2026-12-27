# Release 0.6.3

The user, 2026-12-26: yes to publishing 0.6.3 and to putting it on the server at home that TVs connect to, when nothing is playing. It has everything on `master` since 0.6.2.

## Decisions

- The database format doesn't change, so 0.6.2 can still open the data folder afterwards.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.

## Steps

- [x] Version 0.6.3 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.3.md`, with Gemini's review in them
- [x] CI green on the tag (run 52024958283, second try), `release.yml` (run 52024986317) made the draft, and `smoke.yml` passed on it (52028796169)
- [x] Published 2026-12-26 4:51 PM PST (00:51Z): `image-tags.yml`, `packages.yml`, Homebrew (`50de7342`), and `smoke.yml` on the published release (52034257346) all passed
- [ ] The server at home runs 0.6.3, and copies a film over several connections. The version is set and its data is backed up, but its deploys are paused for now

## Findings

- **CI on the tag failed once on Windows** (run 52024958283, first try): `a_renamed_or_moved_file_is_found`, "assertion failed: send(&s.app, s.get(&id, 1)).await.body == files[1].1". It wasn't new: it failed the same way on 2026-12-24, before 0.6.2. While a torrent's files move, there is a moment when a read is refused with `409 file_leads_outside`. With constant reads during moves, 2 of 20 runs got that answer, and never wrong data. So the job was run again for the release, and the fix, with which 40 of 40 runs passed, is on `master` for the next version.
