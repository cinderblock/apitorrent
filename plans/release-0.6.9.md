# Release 0.6.9

The user, 2026-12-30: "yes" to "Release this as 0.6.9?", about the proxies for each address ([dlna-headless.md](dlna-headless.md)).

## Decisions

- The tag is on the version commit on `master`. It is published once CI on that commit is green.
- No database changes its format. The list of other servers gets `proxy` for each address, which 0.6.8 ignores: it would connect directly. The notes say so.

## Steps

- [x] Version 0.6.9 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.9.md`, with Gemini's review in them
- [x] CI on the version commit, `c9948078` ([run 52906254697](https://github.com/cinderblock/apitorrent/actions/runs/52906254697))
- [x] The draft ([run 52906254656](https://github.com/cinderblock/apitorrent/actions/runs/52906254656)), and `smoke.yml` on it ([run 52910327037](https://github.com/cinderblock/apitorrent/actions/runs/52910327037))
- [x] Published 2026-12-30 9:53 PM PST (2026-12-31 05:53Z), with `image-tags.yml`, `packages.yml`, Homebrew, and `smoke.yml` ([run 52911962457](https://github.com/cinderblock/apitorrent/actions/runs/52911962457))
