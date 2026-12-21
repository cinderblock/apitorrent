# Reach: phone apps, languages, and packages

Step 16 of [`feature-gaps.md`](feature-gaps.md), the last one. Branch `gaps/reach`. Its rules
apply here.

## Goal

apitorrent reaches people where they are: from the phone apps they have, in their language, and
through the package manager they use. Three parts, each pushed to `master` when its checks pass.

## Environment

- Heavy checks run on the build host through `rbuild` (shared checkout). It has no GTK, so the desktop
  app is checked there for Windows only (`cargo xwin clippy`).
- Package tests run in containers on the build host, in `~/ephemeral/apitorrent/`, and are removed after.

## Decisions already made (don't ask again)

- Part 1: [`qbittorrent-layer.md`](qbittorrent-layer.md), "Version 1.3.0".
- Part 2: [`ui-translation.md`](ui-translation.md). Its steps 4 and 5 are not in scope.
- Part 3: [`linux-distribution.md`](linux-distribution.md). The Pages site uses `github.io`.
- Need the user's yes, each one separately: anything posted to a project the user doesn't own, a
  new repository, a release or tag, DNS, and storing a signing key.

## Steps

**1. Phone apps** (in progress)
- [x] Read qBitController's and qBitControl's source; list what they need
- [x] Plugin API: file priorities, order, super seeding, trackers, speed limits, bans, pieces, stats,
  and export
- [x] Plugin 1.3.0, with replay tests of what the apps send
- [x] Docs, feature row, `ISSUES.md`
- [x] Wording review; qBitController's desktop build tried with a daemon
- [ ] Checks, push, CI

**2. Languages**
- [ ] Glossary for each language
- [ ] Spanish, French, German, Brazilian Portuguese, Simplified Chinese
- [ ] Language choice where the theme is chosen, and before sign-in; numbers, dates, and sizes follow it
- [ ] Automatic checks: complete, placeholders and plurals, nothing overflows
- [ ] Look at the main pages in each language
- [ ] Docs: machine-made, and how to send a correction

**3. Packages**
- [ ] Check what is done; fix the plan
- [ ] Portable Linux binaries, `.deb`, `.rpm`
- [ ] apt and dnf repository on GitHub Pages
- [ ] Homebrew formula and cask
- [ ] Synology, Unraid, TrueNAS, QNAP
- [ ] Install, upgrade, and removal tested in containers

**4. End**: tick step 16, check the deploy, check that all 16 are ticked, list the open rows.

## Findings

- qBittorrent reports a disk it can't read as -1 free bytes, so that is the neutral value.
- qBitController 2.3.1's flatpak runs headless: its launcher crashes, but the same classes start with a normal
  Java 21 under Xvfb (`SKIKO_RENDER_API=SOFTWARE`), and `servers.json` sets the server up without clicking.
- The plugin showed every file at the normal priority as "high": 4 is normal here.

## Things not to do

- Don't land, merge, or push the unpushed UI commits in the main checkout.
- Don't merge or push a branch from before the history rewrite of 2026-12-20.
- Never put a private key in the repo, a log, or a chat, and don't reuse the update signing key.
