# Release 0.6.6

The user, 2026-12-29: "release. I want to try it tonight", about `apitorrent-dlnad` and `install-dlnad.sh` ([dlna-headless.md](dlna-headless.md)). The script can only download from a release that has the program.

## Decisions

- The database format doesn't change since 0.6.2.
- The tag goes on the version commit on `master`. It is published once CI on it is green, apart from the fuzz job: the nightly Rust of 2026-12-29 doesn't compile `asn1-rs` (rust-lang/rust#168350, fixed the same day). No fuzzed crate changed since that job last passed, on `0358488e`.
- `release.yml` builds `apitorrent-dlnad` for the first time, so it was tried on `master` before the tag.

## Steps

- [ ] `release.yml` tried on `master` ([run 52616938418](https://github.com/cinderblock/apitorrent/actions/runs/52616938418))
- [x] Version 0.6.6 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.6.md`, with Gemini's review in them
- [x] `smoke.yml` also tries `install-dlnad.sh`
- [ ] CI on the version commit, the draft, and `smoke.yml` on it
- [ ] Published, with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml`
- [ ] The latest `install-dlnad.sh` downloads the program
