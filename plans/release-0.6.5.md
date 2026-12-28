# Release 0.6.5

The user, 2026-12-28: turn on UDP on the seedbox (done), and let the usual morning update bring 0.6.5 to the server at home. So it has to be published before that update looks for new images, at 7:30 AM PST.

## Decisions

- The database format doesn't change since 0.6.2.
- The tag goes on the version commit on `master`, and is published only once CI on it is green.
- Nothing is restarted by hand at home.

## Steps

- [x] Version 0.6.5 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.5.md`, with Gemini's review in them
- [x] CI green on the version commit ([run 52273603894](https://github.com/cinderblock/apitorrent/actions/runs/52273603894)), `release.yml` made the draft ([run 52273616627](https://github.com/cinderblock/apitorrent/actions/runs/52273616627)), and `smoke.yml` passed on it
- [x] Published 2026-12-28 3:19 AM PST, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52284423207](https://github.com/cinderblock/apitorrent/actions/runs/52284423207)). The image tags `0.6.5`, `0.6`, and `latest` are the same image
- [x] The server at home runs it, since 2026-12-28 2:22 PM PST
