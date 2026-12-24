# Remove per-tracker client identity

## Goal

apitorrent announces as itself, always: one peer id prefix (`-AT…-`), its own User-Agent
and its own announce format. Private trackers decide whether to list apitorrent by what it
is, so it should only ever present as what it is. The per-tracker client identity feature
(present as Deluge, qBittorrent or Transmission) is removed.

## Decisions already made (don't re-ask)

- 2026-12-06, the user: remove it entirely. Not a plugin, and not a hidden setting.
- Options weighed: (a) remove; (b) a `client-identity` plugin role returning a declarative
  profile before the first announce, presets in a plugin outside this repo; (c) keep it
  built in behind an off-by-default flag. (a) was chosen.
- No history rewrite.
- An instance that had identity rules must never silently start announcing as apitorrent
  on those trackers: the upgrade pauses those torrents and logs an error instead.

## What goes

- Engine: `crates/apitorrent-engine/src/identity.rs` (`ClientProfile` presets, `PeerIdSuffix`,
  `WireStyle`, `IdentityRules`, `ActiveIdentity`) and its uses in `torrent.rs`
  (`refresh_identity`, handshakes, extension handshake `v`) and `metadata.rs`. One session
  peer id and key again.
- Tracker: `AnnounceStyle::{Libtorrent, Transmission}` and the `User-Agent` override in
  `crates/apitorrent-tracker/src/http.rs` and `udp.rs`.
- Types and core: `IdentitySettings`, `TrackerIdentityRule`, `ClientIdentity`, `PeerWire`,
  `DhtBit`, `ImportIdentity` (`apitorrent-types/src/lib.rs`); `settings.rs`
  `client_profile`/`identity_rules`/`ensure_tracker_identities`; `lib.rs`
  `ensure_tracker_identity(ies)` and rule application.
- Deluge import: `--identity`, `--no-identity-for`, `takeover::deluge_identity`,
  `deluge_import.rs` `identity_hosts`/`import_identity`/`add_identity_rules`, the report's
  identity lines.
- Web UI: `ClientIdentitySection.tsx`, `clientIdentity.ts` and its test, the "Present as
  another client" box in `ImportDelugeOptions.tsx`, generated types.
- Docs: README "Client identity per tracker" and the identity sentences in the networking
  and Deluge import sections; `plans/deluge-coexistence.md` step 3 marked removed;
  `ISSUES.md` magnet ghost-peer entry reworded without profiles.

## What stays

- Switch hygiene that stands alone (`plans/identity-switch-hygiene.md`): stats per tracker
  session, `stopped` answered before a new `started`, no reused `trackerid` or connections.
- The import's check that each private tracker lists apitorrent before its torrents start.

## Steps

1. [x] Engine and tracker: drop profiles; apitorrent's announce only. Also gone, since
   they only served identity switches: the UDP connection id per announce key (back to
   one per tracker address), and the tracker HTTP client's disabled TLS resumption.
   Keep-alive stays off (see Findings).
2. [x] Types and core: remove the settings and import types; the upgrade step (below);
   TS types (hand-edited, checked identical to ts-rs output).
3. [x] Import: remove the identity options and version probe; the wizard and the CLI
   report list the private trackers' hosts.
4. [x] Web UI: remove the section and the import box.
5. [x] Docs: README, `docs/architecture.md`, `plans/deluge-coexistence.md`,
   `plans/identity-switch-hygiene.md`, `ISSUES.md`. Public copy reviewed by Gemini 4 Neon
   ("allows apitorrent" wording).
6. [x] Land as a single commit.

## Migration

Not a schema migration (settings are JSON in `meta`): `apitorrent_core::identity_removed`
runs at each start, before the settings load, and does nothing once `identity` is gone.
`Settings` has no `deny_unknown_fields`, so without it the rules would vanish silently.
If the stored rules presented as another client, every torrent with a tracker a rule for
another client matches (every torrent no apitorrent rule matches, for a non-apitorrent
default) is paused, once, and an error log names the trackers to check. Rule order is
ignored, so it errs toward pausing. Then `identity` is dropped from the stored settings.

## Verification

- `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, web tests and
  typecheck.
- `git grep -i -E "Deluge/|qBittorrent/|Transmission/|-DE2|-qB4|-TR4"` over `crates/` and
  `web/src` finds no client strings outside the Deluge import's own reading of Deluge.
- Migration tests: `identity_removed` unit tests, and `lifecycle.rs`
  `identity_rules_from_an_older_build_pause_their_torrents` (a covered torrent comes up
  paused, another doesn't, and the stored settings lose `identity`).

Run 2026-12-06 on the build host: `cargo clippy --all-targets -D warnings` and `cargo test`
(default members) pass; `web/`: typecheck, `bun test` (151 pass), build. Rerun after
rebasing onto the magnet tracker-session commit (`4280616`), whose fetch-to-torrent
session lost its identity parts here: `plans/magnet-tracker-session.md` has a note.

## Findings

- HTTP keep-alive must stay off. With reqwest's pooling back on,
  `tests/tracker.rs` `peers_meet_through_a_tracker` failed about 1 run in 10 on the build host:
  `error: Some("network error: error sending request")`, a reused idle connection the
  test tracker had closed. `origin/master` (pooling off) passed 8 of 8.
