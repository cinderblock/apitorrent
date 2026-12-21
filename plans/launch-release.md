# Launch release

## Goal

A public release ready for launch (`plans/publish-and-adoption.md`, step 4a): the launch
posts point readers at https://github.com/cinderblock/apitorrent/releases. The user said yes
on 2026-12-07.

## Environment

- Latest release v0.1.3 (2026-11-13), 164 commits behind master at the start.
- `.github/workflows/release.yml`: a `v*` tag builds signed daemon binaries, desktop
  installers, `latest.json`, `apitorrentd-manifest.json` and `install.sh` into a **draft**
  release; a person publishes it. The apps only update from published releases.
- Version bump commit touches `Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`, `bun.lock`,
  `packages/plugin-sdk/package.json`, `web/package.json` (see `02d587a`).
- Repo is public: standard GitHub runners are free.

## Decisions already made (don't re-ask)

- Release it (the user, 2026-12-07). Tag only on the user's yes to the version, the notes,
  and the updater check.
- IPv6 fix, a Docker image on GHCR (multi-arch, tags from the version), release notes with
  a Gemini 4 Neon review.

## Plan

1. [x] Start this plan.
2. [x] Peer listener on IPv4 and IPv6 by default (TCP and uTP), tests, docs, `ISSUES.md`
   entry removed (`61bcf58`). Pre-release fixes found by the upgrade review: qBittorrent
   plugin 1.1.0 → 1.1.1 (`f4d5f65`; its `moving` state never reached upgraders: the daemon
   offers a bundled plugin only when its version changes); desktop profiles refused an
   automatic (0) peer port (`2ba177f`).
3. [x] Docker image (`14c08a4`..`9f16ef3`): distroless `cc-debian13:nonroot`, UID 65532,
   `/config` and `/downloads`, API 8742 (published on host loopback in the docs), peer
   28742 TCP+UDP, DHT 28743/udp, `apitorrentd healthcheck` → `GET /health`. Tag pushes
   `:0.2.0`; `image-tags.yml` moves `0.2` and `latest` when the release is published. CI
   ran the image healthy on amd64 and arm64 (run 47987590188).
4. [x] Version v0.2.0 (`d90df36`); notes in `release/notes/v0.2.0.md` (`8c6aa34`, Neon
   reviewed), which `release.yml` requires for a tag.
5. [x] The user said yes to tag and publish (2026-12-08). Tagged with `fc693b7` (uTP
   selective ACKs, another thread's fix, CI green) included and a line in the notes.
6. [x] Release run 48173882663 green (14 jobs); draft has v0.1.3's asset set plus
   `install.sh`; image `ghcr.io/cinderblock/apitorrent:0.2.0` public, amd64 + arm64.
   Published 2026-12-08 2:32 PM PST (22:32Z); `latest.json` reports 0.2.0; image-tags run
   48177384511 moved `0.2` and `latest`.
7. [x] Smoke: draft run 48177189293 and published run 48177457713 all green (the
   published Linux run used the curl one-liner). Clean-machine smoke tests: `.github/workflows/smoke.yml` (manual, with the tag) on
   fresh GitHub-hosted VMs: `install.sh` as a systemd service on amd64 and arm64 (checks
   `/health`, the setup token, and the peer port on IPv4 and IPv6, TCP and UDP, then
   uninstalls), the Docker image on amd64 and arm64 (anonymous pull, healthy, `/health`,
   first-admin link), and the Windows installer (silent install, app stays up, uninstall)
   and daemon (`/health`). Run on the draft, and again once published.

## Findings

- Peer listener design: one socket per address and family, IPv6 ones IPv6-only on every OS
  (as the DHT already did), not one dual-stack socket: no `::ffff:` mapped addresses in uTP
  or the ban list, and identical behavior on Linux and Windows. `--peer-listen` is a list
  (`0.0.0.0:0,[::]:0`); an address that fails for a reason other than "in use" is left out
  with a warning (hosts without IPv6).
- Upgrade from 0.1.3: databases migrate one way; the daemon's ports move from 6881/6882 to
  random kept ones (old settings have no `peerPort`); UPnP/NAT-PMP default on; dedupe on
  where settings were never saved. All in the notes.
- Local uTP loopback tests flake on this machine at `e2e10c7` too (2 of 8 runs; 0 of 8
  with the IPv6 change): logged in `ISSUES.md`, not a regression. CI passes.

- A release from a branch (0.3.1, from `release/0.3`) needs its version commit on `master`
  too. Until then, builds of `master` call themselves the older version and announce the
  release as an update, though they already have all of it.

## Open questions

None. (`latest` moves on publish, kept; the GHCR package came up public.)

## Things not to do

- Don't follow `CLAUDE.md`'s desktop rebuild steps (another thread's job).
- Don't post anything outside the repo.
- No force-push. Children at effort high at most.
