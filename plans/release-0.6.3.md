# Release 0.6.3

The user, 2026-12-26: yes to publishing 0.6.3 and to putting it on the server at home that TVs connect to, when nothing is playing. It has everything on `master` since 0.6.2.

## Decisions

- The database format doesn't change, so 0.6.2 can still open the data folder afterwards.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.

## Steps

- [x] Version 0.6.3 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.3.md`, with Gemini's review in them
- [ ] CI green on the tag, `release.yml` made the draft, and `smoke.yml` passed on it
- [ ] Published, and `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` passed
- [ ] The server at home runs 0.6.3, and copies a film over several connections
