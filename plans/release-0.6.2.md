# Release 0.6.2

The user, 2026-12-25: yes to publishing 0.6.2 and to putting it on the server at home that TVs connect to, with DLNA on several networks in it if that is quick. It has everything on `master` since 0.6.1.

## Decisions

- The database format changes (continuous import), so 0.6.1 can't open it afterwards, and the notes say so at the top and under Upgrading.
- The tag goes on the version commit on `master`. It may be tagged before its CI is done, to save time, but **it is published only once CI on the tag is green**, as with 0.6.1.

## Steps

- [x] Version 0.6.2 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.2.md`
- [x] Gemini's review of the notes. The tag has the notes from before it; the release gets those on `master`
- [x] DLNA on several networks is on `master` (`70fb3727`)
- [x] CI green on the tag: run 51880998271
- [x] `release.yml` (run 51880999687, third try) made the draft, and `smoke.yml` passed on it (51885032115)
- [x] Published 2026-12-25 6:46 PM PST (02:46Z): `image-tags.yml`, `packages.yml`, Homebrew (`76ed319f`), and `smoke.yml` on the published release (51886186680) all passed
- [x] The server at home runs 0.6.2 since 6:49 PM PST, and the other server's Movies and Shows are at the top there

## Findings

- **The draft failed at first because GitHub answered an upload with an error page.** Running the failed job again was enough. The files are the same set as 0.6.1's.
