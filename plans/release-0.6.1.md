# Release 0.6.1

The user, 2026-12-25: yes to publishing 0.6.1 with everything on `master` since 0.6.0, once its CI run is green. A small server that is always on gets the new TV folders and search only from a release.

## Decisions

- The number 0.6.1 is the user's yes. It has new features and new database migrations (Usenet), so 0.6.0 can't open the database afterwards, and the notes say so at the top and under Upgrading.
- The tag goes on a commit on `master` whose CI is green, with the notes in it (`release.yml` reads them from the tag).

## Steps

- [x] Version 0.6.1 (`Cargo.toml`, both lock files, `web/package.json`)
- [x] Notes: `release/notes/v0.6.1.md`
- [ ] Gemini's review of the notes
- [ ] CI green on the commit to tag
- [ ] Tag `v0.6.1`: `release.yml` makes the draft
- [ ] `smoke.yml` on the draft
- [ ] Publish. Then `image-tags.yml`, `packages.yml`, the Homebrew commit, and `smoke.yml` again
- [ ] Start the always-on server's update by hand once 0.6.1 is published, instead of waiting for its schedule (the user, 2026-12-25: yes)
- [ ] The always-on server at home runs 0.6.1, and a search on a player there finds things on the other server
