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

**1. Phone apps**
- [x] Read qBitController's and qBitControl's source; list what they need
- [x] Plugin API: file priorities, order, super seeding, trackers, speed limits, bans, pieces, stats,
  and export
- [x] Plugin 1.3.0, with replay tests of what the apps send
- [x] Docs, feature row, `ISSUES.md`
- [x] Wording review; qBitController's desktop build tried with a daemon
- [x] Checks, push, CI (green on `f78065cd`, all three parts)

**2. Languages**
- [x] Glossary for each language
- [x] Spanish, French, German, Brazilian Portuguese, Simplified Chinese
- [x] Language choice where the theme is chosen, and before sign-in; numbers, dates, and sizes follow it
- [x] Automatic checks: complete, placeholders and plurals, nothing overflows
- [x] Look at the main pages in each language
- [x] Docs: machine-made, and how to send a correction

**3. Packages**
- [x] Check what is done; fix the plan
- [x] Portable Linux binaries, `.deb`, `.rpm`
- [ ] apt and dnf repository on GitHub Pages: ready, waits for the user's yes to make the signing key, then for a release
- [x] Homebrew formula and cask, tapped from this repository
- [x] Synology, Unraid, TrueNAS, QNAP
- [x] Install, upgrade, and removal tested in containers (x86-64): Debian 12 and 13, Ubuntu 22.04 and 26.04, Rocky
  Linux 8 and 10, Fedora. The ARM64 program builds, and needs the same glibc 2.28; its packages weren't installed anywhere

**4. End** ← current
- [ ] Tick step 16 in `feature-gaps.md`: when the apt and dnf repository is live (questions 1 to 3). Steps 1 to 15 are
  ticked.
- Not tried yet: `release.yml` with the new build steps on GitHub's runners. A manual run makes a draft release, so it
  waits for question 3 too.

## Findings

- qBittorrent reports a disk it can't read as -1 free bytes, so that is the neutral value.
- qBitController 2.3.1's flatpak runs headless: its launcher crashes, but the same classes start with a normal
  Java 21 under Xvfb (`SKIKO_RENDER_API=SOFTWARE`), and `servers.json` sets the server up without clicking.
- The plugin showed every file at the normal priority as "high": 4 is normal here.

## Open questions for the user

1. **Make the package signing key:** `bun scripts/package-signing-key.ts` stores two Actions secrets and writes
   `release/package-signing.asc`. Recommended: yes. Without it there is no apt or dnf repository.
2. **Turn on GitHub Pages** for the repository (source: GitHub Actions), at `https://cinderblock.github.io/apitorrent/`.
   Recommended: yes, together with 1.
3. **Cut the next release.** It brings the first daemon packages, the portable Linux programs, and the `apitorrent`
   command to Homebrew.
4. **A repository `homebrew-apitorrent`** would shorten the tap to `brew tap cinderblock/apitorrent`. Recommended: no, the
   longer command works.

## Things not to do

- Don't land, merge, or push the unpushed UI commits in the main checkout.
- Don't merge or push a branch from before the history rewrite of 2026-12-20.
- Never put a private key in the repo, a log, or a chat, and don't reuse the update signing key.
