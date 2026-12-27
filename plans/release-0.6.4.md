# Release 0.6.4

The user, 2026-12-27: yes to publishing 0.6.4, to putting it on the server at home that TVs connect to when nothing is playing, to adding the relay's address there, and to no size limit for the copies there.

## Decisions

- The database format doesn't change, so 0.6.3 can still open the data folder afterwards.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.

## Steps

- [x] Version 0.6.4 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.4.md`, with Gemini's review in them
- [ ] CI green on the tag, `release.yml` made the draft
- [ ] Published, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml`
- [ ] The server at home runs it, with the relay's address and no size limit
