# Landing seven local UI commits

## Goal

Seven finished UI commits sat on two local branches with the old history. Bring each onto
`master` as one complete commit, keeping everything `master` gained since. Approved 2026-12-21.

## Steps

- [ ] `83dd026e` right-click menu on the activity chart
- [ ] `652c0a6e` server switcher and Servers page
- [ ] `71c490e3` Plugins page redesign
- [ ] `c4fb70d0` space badge icon and color, `PATCH /spaces/{slug}` (no migration: the settings are JSON)
- [ ] `07380361` right-click menu and quick-edit dialog for spaces
- [ ] `b5f8cc7b` toolbar tooltips
- [ ] `03045aff` toolbar queue buttons, queue moves, and file priority
- [ ] Every commit: texts marked and translated into the five languages, no native `title=`, `<select>`, or `confirm()`
- [ ] Look at each page and menu: desktop and phone width, light and dark
- [ ] README, docs, `docs/features.json`, `ISSUES.md`; a wording review of the new English text
- [ ] Clippy for Linux and Windows, tests, push, CI, deploy
- [ ] Delete this file in the last commit

## Things not to do

- Don't merge or push the old branches: cherry-pick these seven only.
