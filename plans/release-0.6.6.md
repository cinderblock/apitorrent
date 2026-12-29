# Release 0.6.6

The user, 2026-12-29: "release. I want to try it tonight", about `apitorrent-dlnad` and `install-dlnad.sh` ([dlna-headless.md](dlna-headless.md)). The script can only download from a release that has the program.

## Decisions

- The database format doesn't change since 0.6.2.
- **The tag is on a commit beside `master`** (its branch, `release-0.6.6`, is deleted; the tag keeps it): the version commit `0a536825` and one fix, `0184189b`. A change of the TV library came to `master` in between; it isn't in the notes and hasn't run on a real server, so it waits for the next release. The fix is on `master` too.
- It is published once CI on the tagged commit is green, apart from the fuzz job: the nightly Rust of 2026-12-29 doesn't compile `asn1-rs` (rust-lang/rust#168350, fixed the same day). No fuzzed crate changed since that job last passed, on `0358488e`.
- `release.yml` builds `apitorrent-dlnad` for the first time, so it was tried on `master` before the tag.

## Steps

- [x] `release.yml` tried on `master` ([run 52616938418](https://github.com/cinderblock/apitorrent/actions/runs/52616938418)): `apitorrent-dlnad` builds for Linux and Windows. Canceled before the Mac build ended
- [x] Version 0.6.6 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.6.md`, with Gemini's review in them
- [x] `smoke.yml` also tries `install-dlnad.sh`
- [x] Fix: on Windows, only Ctrl+C stopped `apitorrent-dlnad` properly. Closing its window lost the record of what it copied last (exit code 0xC000013A; now 0, after 0.2 s). Its test failed 3 of 3 times on Windows because of the same race, and passes 12 of 12 now
- [x] CI on `0184189b` ([run 52620628140](https://github.com/cinderblock/apitorrent/actions/runs/52620628140))
- [x] The draft ([run 52625315404](https://github.com/cinderblock/apitorrent/actions/runs/52625315404)), and `smoke.yml` on it ([run 52633876890](https://github.com/cinderblock/apitorrent/actions/runs/52633876890))
- [x] Published 2026-12-29 3:10 PM PST, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52634385607](https://github.com/cinderblock/apitorrent/actions/runs/52634385607))
- [x] The latest `install-dlnad.sh` downloads the program, on Linux (both architectures) and macOS
