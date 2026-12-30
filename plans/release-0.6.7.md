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
- [ ] CI on the version commit
- [ ] The draft, and `smoke.yml` on it
- [ ] Published, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml`
