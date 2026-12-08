# Publish apitorrent and get it adopted

## Goal

Announce apitorrent where its users are (Reddit and similar, plus an ArbitraryShit.com
post), so people try it, and so private trackers add it to their allowed-client lists.
Settled when the user's own private tracker lists apitorrent as a supported client.

## Environment

- Repo public: https://github.com/cinderblock/apitorrent. Latest release v0.1.3
  (2026-11-13), signed installers for Windows, macOS, and Linux, plus `install.sh`.
- First commit 2026-11-06; 363 of 366 commits co-authored by Claude. Venues with AI
  rules need that disclosed.
- Blog: `C:\Users\camer\git\Personal\arbitraryshit.com` (noook only). Post prose must be
  the user's own words (`arbitraryshit-post` skill); I scaffold and wire it up.
- Launch copy drafts: [`plans/launch-copy.md`](launch-copy.md).

## Decisions already made (don't re-ask)

- The user's tracker stays unnamed in the repo and in this thread (2026-12-06).
- The user wants: launch copy, where to post it (Reddit etc.), and a blog post on
  ArbitraryShit.com; Gemini 4 Neon reviews all public copy, often (2026-12-06).
- Nothing gets posted on any other site without the user's yes on the exact text.
- Launch posts leave out client identity, and say nothing about private trackers'
  allowed-client lists (the user, 2026-12-06).
- Launch posts don't mention passwords; the web UI is "passkey sign-in". The optional
  `--passwords` modes stay in the code, off by default (the user, 2026-12-08).

## Venues (researched 2026-12-06; Reddit rules from Wayback snapshots, reddit blocks fetchers)

Repo first public 2026-11-10; first release 2026-11-12.

- **r/selfhosted**: projects under 3 months old only in the current "New Project
  Megathread" (rule 6), with an AI-involvement disclosure. Standalone post from about
  2027-02-10. Best fit.
- **Rust users forum, Announcements** (users.rust-lang.org): authors announce their own
  projects; no AI rule found. Can post now.
- **r/rust**: allowed; "No slop", AI-looking content may be removed. Lead with the engine.
- **r/seedboxes**: rules text unverified; message the mods first.
- **Show HN**: allowed, but "Don't post generated text or AI-edited text": the first
  comment must be the user's own words. One shot; wait until install-and-run is smooth.
- **r/homelab**: "Project: Software" flair, AI use disclosed in flair and text.
- **lemmy.world c/selfhosted**: account 30+ days old, `[AIP]` tag plus per-stage AI
  disclosure (a linked AI-declaration file is accepted).
- **r/trackers**: on topic, no self-promo rule; expect whitelisting questions.
- **selfh.st**: submit at https://selfh.st/submit/ (criteria unverified).
- **awesome-selfhosted**: first release 4+ months old (about 2027-03-12); the PR must be
  hand-written ("Machine/LLM-generated contributions are not allowed").
- **This Week in Rust**: project updates no longer taken; only a hand-written blog post.
- **No:** r/DataHoarder (bans promotion and "vibe-coded projects"), r/opensource
  (reported ban on AI-assisted projects). Poor fit: Product Hunt, r/sonarr, r/radarr,
  r/linux, r/torrents, r/deluge, AlternativeTo. Lobsters needs an established account.

## Plan

1. [x] Venue research (above).
2. [ ] ← current Draft the core pitch and per-venue posts; Neon review; show the user.
   Neon review 1 done: install one-liner moved off the headline, AI disclosure and
   "early" up top, qBittorrent layer qualified, Deluge reframed, highlights reordered.
   Neon review 2 done: blunt AI disclosure, no uniform bold bullets, megathread version
   (under 150 words), r/rust outline. Waiting on the user's yes to the megathread text.
3. [ ] Blog: draft scaffolded at
   `C:\Users\camer\git\Personal\arbitraryshit.com\app\posts\apitorrent\index.mdx`
   (committed locally as `0f8fa0b`, not pushed; outline in an MDX comment); waiting on
   the user's prose.
3a. [ ] Benchmarks against other clients (the user, 2026-12-07): own thread, Neon designs
   the tests and writes the reports; `plans/client-benchmarks.md` on branch
   `t3/client-benchmarks`. Launch copy makes no speed claims until it reports.
4. [x] Pre-launch fixes (the user said yes, 2026-12-06), one thread each:
   - [x] Magnet metadata fetch ghost peer: `a37f80c` (one session from fetch to
     torrent; `plans/magnet-tracker-session.md`).
   - [x] Hybrid double-reporting: `0bbcf0e`.
   - [x] Client identity removed: `8d8f1c9` (`plans/identity-plugin.md`).
   - [x] Plans cleanup: 13 finished plans removed (`8b56cf0`, then
     `deluge-takeover-tracker-handoff.md`). `identity-switch-hygiene.md` stays: its
     pause/resume rules still apply. `settings-page-redesign.md` (search
     and save bar not in docs) and `ui-review.md` (stale line) need a touch first; 21
     plans are still open.
4a. [ ] Launch readiness (checked 2026-12-07; `plans/launch-release.md`):
   - [x] Release v0.2.0, published 2026-12-08:
     https://github.com/cinderblock/apitorrent/releases/tag/v0.2.0
   - [x] Clean-machine smoke tests (`install.sh` on amd64 and arm64, Docker, and the
     Windows installer) green on the draft and on the published release.
   - [x] Docker image `ghcr.io/cinderblock/apitorrent` (0.2.0, 0.2, and latest; amd64 and
     arm64). Launch copy updated to match.
   - [x] IPv6 peer listen by default.
   - [ ] AI-declaration file (open question 4).
   - [ ] Benchmarks (3a): optional; not a blocker.
5. [ ] Post, one venue at a time, each on the user's yes; answer comments only on a yes.
6. [ ] Tracker: once there's public traction, the user applies to their tracker.

## Findings

- Private torrents already skip DHT, PEX, and LSD (`torrent.rs:2449`, `:2657`, `:2677`;
  `session.rs:180`).
- Two open issues touch what private trackers see (`ISSUES.md`): magnet metadata fetch
  leaves a ghost peer (`started` under a second peer id, never `stopped`), and hybrid
  torrents may report the same bytes under both info hashes.
- The README's status line still says "Don't point it at anything you care about yet."

## Open questions

1. ~~Client identity in launch posts~~: left out, and the feature is to be removed (the
   user, 2026-12-06).
2. ~~Fix the two tracker-facing issues first~~: yes, threads started.
3. README status line: keep "Don't point it at anything you care about yet" (Neon:
   softening it hides the risk). Its plugin list is stale; fixed.
4. An AI-declaration file in the repo (what AI did at each stage): lemmy and r/homelab
   accept a link to it, r/selfhosted asks the same. Recommend yes; the user writes or
   approves it.
5. ~~Plans cleanup~~: delete plans that are fully implemented and documented (the
   user, 2026-12-06). The launch plan and copy stay public: no business content.

## Things not to do

- Don't post, comment, vote, or message anywhere without a yes on that exact text.
- Don't name the user's tracker in the repo.
- Don't say what another client can't do; don't pitch it as a replacement.
