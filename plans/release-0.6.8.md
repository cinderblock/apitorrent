# Release 0.6.8

The user, 2026-12-30: "release 0.6.8 please", about the branch `dlna-headless` ([dlna-headless.md](dlna-headless.md)): the token first, new secrets for tokens, `apitorrent tokens`, one flat list of addresses, and YAML.

## Decisions

- The tag is on the version commit on `master`. The four commits of the branch come to `master` together with it, since 0.6.7 can't read the YAML file that the web UI makes.
- It is published once CI on that commit is green. Every job passed on the same content before the version ([run 52856775403](https://github.com/cinderblock/apitorrent/actions/runs/52856775403)).
- No database changes its format. The list of other servers does (one JSON value in the main database): 0.6.7 can't read it once 0.6.8 has written it, which it does when a server there is added, changed, or removed. The notes say so.

## Steps

- [x] Version 0.6.8 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.8.md`, with Gemini's review in them
- [x] CI on the version commit, `4ef4478c` ([run 52874783550](https://github.com/cinderblock/apitorrent/actions/runs/52874783550))
- [x] The draft ([run 52874823099](https://github.com/cinderblock/apitorrent/actions/runs/52874823099)), and `smoke.yml` on it ([run 52881680517](https://github.com/cinderblock/apitorrent/actions/runs/52881680517))
- [x] Published 2026-12-30 5:52 PM PST (2026-12-31 01:52Z), with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52882255820](https://github.com/cinderblock/apitorrent/actions/runs/52882255820)). The image's `latest` tag moved at once: nothing had to be backed up first this time
