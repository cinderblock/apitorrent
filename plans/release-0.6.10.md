# Release 0.6.10

The user, 2026-12-31: "release", to "Release this as 0.6.10?", about `mp4` for each player ([mp4-for-tvs.md](mp4-for-tvs.md)) and the fix for connections that come as an address opens.

## Decisions

- The tag is on the version commit on `master`. It is published once CI on that commit is green.
- Nothing changes its format. A config file of `apitorrent-dlnad` with `players` needs 0.6.10, and the notes say so.

## Steps

- [x] Version 0.6.10 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.10.md`, with Gemini's review in them
- [x] CI on the version commit, `5582d3a5` ([run 52937341652](https://github.com/cinderblock/apitorrent/actions/runs/52937341652))
- [x] The draft ([run 52937364366](https://github.com/cinderblock/apitorrent/actions/runs/52937364366)), and `smoke.yml` on it ([run 52942546740](https://github.com/cinderblock/apitorrent/actions/runs/52942546740))
- [x] Published 2026-12-31 2:03 AM PST (10:03Z), with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52944862705](https://github.com/cinderblock/apitorrent/actions/runs/52944862705))
