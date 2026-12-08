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
2. [ ] ← current Peer listener on IPv4 and IPv6 by default (TCP and uTP), tests, docs,
   `ISSUES.md` entry removed in the fix commit. Code written; `cargo check` running.
   Pre-release fixes found by the upgrade review: qBittorrent plugin 1.1.0 → 1.1.1 (its
   `moving` state never reached upgraders: the daemon offers a bundled plugin only when its
   version changes); desktop profiles refused an automatic (0) peer port.
3. [ ] Docker image (delegated child, own worktree): multi-stage, small runtime, non-root, volumes, ports, `/health`
   healthcheck; GHCR from `release.yml` (amd64, arm64); compose example in the README.
4. [ ] Version v0.2.0; notes in `release/notes/v0.2.0.md`, which `release.yml` now
   requires for a tag and puts above the generated changelog link. Neon review running.
5. [ ] Stop: show the user the version and the notes; tag on their yes.
6. [ ] Watch the release workflow; check every asset and the image.
7. [ ] Clean-machine smoke tests: `install.sh` in a throwaway Linux container, the Docker
   image, the Windows installer.

## Findings

- Peer listener design: one socket per address and family, IPv6 ones IPv6-only on every OS
  (as the DHT already did), not one dual-stack socket: no `::ffff:` mapped addresses in uTP
  or the ban list, and identical behavior on Linux and Windows. `--peer-listen` is a list
  (`0.0.0.0:0,[::]:0`); an address that fails for a reason other than "in use" is left out
  with a warning (hosts without IPv6).
- Upgrade from 0.1.3: databases migrate one way; the daemon's ports move from 6881/6882 to
  random kept ones (old settings have no `peerPort`); UPnP/NAT-PMP default on; dedupe on
  where settings were never saved. All in the notes.

## Open questions

## Things not to do

- Don't follow `CLAUDE.md`'s desktop rebuild steps (another thread's job).
- Don't post anything outside the repo.
- No force-push. Children at effort high at most.
