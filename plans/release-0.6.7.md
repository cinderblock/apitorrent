# Release 0.6.7

The user, 2026-12-30: "Yes, publish.", to apitorrent 0.6.7 with everything on `master` since 0.6.6. It brings the original file names and the subtitles ([dlna.md](dlna.md)) and the films as MP4 to a server that runs released versions.

## Decisions

- The tag is on the version commit on `master`.
- It is published once CI on that commit is green. Every job passed on `08a2bd4c`, the commit before ([run 52776345470](https://github.com/cinderblock/apitorrent/actions/runs/52776345470)).
- The main database's format doesn't change since 0.6.2. `auth.db` gets a table (migration 10), and 0.6.6 and earlier refuse to open it after that. The notes say so.
- Restart times and idle CPU in the notes are from [restart-and-idle.md](restart-and-idle.md), against 0.6.5.

## Steps

- [x] Version 0.6.7 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.7.md`, with Gemini's review in them
- [x] CI on the version commit ([run 52802613236](https://github.com/cinderblock/apitorrent/actions/runs/52802613236))
- [x] The draft, and `smoke.yml` on it ([run 52809399068](https://github.com/cinderblock/apitorrent/actions/runs/52809399068))
- [x] Published 2026-12-30 12:18 PM PST (20:18Z), with `packages.yml`, Homebrew, and `smoke.yml` ([run 52832531056](https://github.com/cinderblock/apitorrent/actions/runs/52832531056))
- [ ] The image's `latest` tag. It still points to 0.6.6 on purpose: a server that follows it updates by itself, and needs a backup of its data folder first, because of `auth.db`. `0.6` and `0.6.7` are moved. How it was held: published with `--latest=false`, and marked as the latest release once `image-tags.yml` was done. To move it, after the user's yes to that server's backup and update: `gh run rerun 52832061162`, which asks again which release is the latest
