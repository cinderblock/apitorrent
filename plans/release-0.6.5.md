# Release 0.6.5

The user, 2026-12-28: turn on UDP on the seedbox (done), and let the usual morning update bring 0.6.5 to the server at home. So it has to be published before that update looks for new images, at 7:30 AM PST.

## Decisions

- The database format doesn't change since 0.6.2.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.
- Nothing is restarted by hand at home.

## Steps

- [x] Version 0.6.5 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.5.md`, with Gemini's review in them
- [ ] CI green on the tag, `release.yml` made the draft
- [ ] Published, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml`
- [ ] The server at home runs it
