# Release 0.6.10

The user, 2026-12-31: "release", to "Release this as 0.6.10?", about `mp4` for each player ([mp4-for-tvs.md](mp4-for-tvs.md)) and the fix for connections that come as an address opens.

## Decisions

- The tag is on the version commit on `master`. It is published once CI on that commit is green.
- Nothing changes its format. A config file of `apitorrent-dlnad` with `players` needs 0.6.10, and the notes say so.

## Steps

- [x] Version 0.6.10 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.10.md`, with Gemini's review in them
- [ ] CI on the version commit
- [ ] The draft, and `smoke.yml` on it
- [ ] Published, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml`
