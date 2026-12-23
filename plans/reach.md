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
- [x] apt and dnf repository on GitHub Pages, live with 0.4.0
- [x] Homebrew formula and cask, tapped from this repository
- [x] Synology, Unraid, TrueNAS, QNAP
- [x] Install, upgrade, and removal tested in containers (x86-64): Debian 12 and 13, Ubuntu 22.04 and 26.04, Rocky
  Linux 8 and 10, Fedora. The ARM64 program builds, and needs the same glibc 2.28; its packages weren't installed anywhere

**4. End**
- [x] Signing key, Pages, and release 0.4.0 (the user's yes, 2026-12-21; tagged on `4c6b4fdd`, published 11:49 PM PST)
- [x] Draft and published release smoke-tested (`smoke.yml`): packages on x86-64 and ARM64, Homebrew on a Mac and Linux
- [x] All 16 steps of `feature-gaps.md` ticked
- [x] Release 0.5.0, the same way (the user's yes, 2026-12-23; tagged on `f1a48a37`, published 11:56 AM PST): 52 files,
  all signatures and manifest hashes checked, draft and published release smoke-tested, 15 of 15 jobs each time. A
  0.4.0 server updates itself to it, and a 0.4.0 data folder opens in it. An apt or dnf upgrade from 0.4.0 wasn't tried

## Findings

- qBittorrent reports a disk it can't read as -1 free bytes, so that is the neutral value.
- qBitController 2.3.1's flatpak runs headless: its launcher crashes, but the same classes start with a normal
  Java 21 under Xvfb (`SKIKO_RENDER_API=SOFTWARE`), and `servers.json` sets the server up without clicking.
- GitHub lets only the default branch deploy to Pages. A release runs from its tag, so the `github-pages` environment
  also allows `v*` tags.
- The first Packages run failed with `mkdir: packages: File exists`: the checkout has a folder of that name.
- systemd mounts a new `/tmp` in Debian 13 and Fedora containers, over files copied there before.
- `gpg --export` writes the same key with other bytes, so the site publishes `release/package-signing.asc` itself.
- `install.sh` is signed but has no attestation, in 0.4.0 and 0.5.0: `release.yml` attests what it builds.
- The plugin showed every file at the normal priority as "high": 4 is normal here.

## Decided

- No `homebrew-apitorrent` repository, and nothing submitted to other projects (not approved, 2026-12-21).

## Things not to do

- Don't land, merge, or push the unpushed UI commits in the main checkout.
- Don't merge or push a branch from before the history rewrite of 2026-12-20.
- Never put a private key in the repo, a log, or a chat, and don't reuse the update signing key.
