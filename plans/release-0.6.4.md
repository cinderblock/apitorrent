# Release 0.6.4

The user, 2026-12-27: yes to publishing 0.6.4, to putting it on the server at home that TVs connect to when nothing is playing, to adding the relay's address there, and to no size limit for the copies there.

## Decisions

- The database format doesn't change, so 0.6.3 can still open the data folder afterwards.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.

## Steps

- [x] Version 0.6.4 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.4.md`, with Gemini's review in them
- [x] CI green on the tag ([run 52090330644](https://github.com/cinderblock/apitorrent/actions/runs/52090330644), second attempt: a lock test failed once on Linux, see `ISSUES.md`), `release.yml` made the draft
- [x] Published 2026-12-27 8:03 AM PST, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52134816887](https://github.com/cinderblock/apitorrent/actions/runs/52134816887)). The image tags `0.6.4`, `0.6`, and `latest` are the same image
- [x] The server at home runs it since 2026-12-27 2:09 PM PST, with the relay's address and no size limit (5 GiB stay free). Three films played: one already copied, and two that measured the addresses, see `adaptive-transfers.md`
