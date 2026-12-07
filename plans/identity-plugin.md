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
  on those trackers: the upgrade stops those torrents with an error instead.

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

1. [ ] Engine and tracker: drop profiles; apitorrent's announce only.
2. [ ] Types and core: remove the settings and import types; schema migration (below);
   regenerate TS types.
3. [ ] Import: remove the identity options and version probe; keep the tracker check.
4. [ ] Web UI: remove the section and the import box.
5. [ ] Docs: README, `plans/deluge-coexistence.md`, `ISSUES.md`.
6. [ ] Land as a single commit.

## Migration

A schema step reads the stored `identity` before the field is dropped (`Settings` has no
`deny_unknown_fields`, so without this it would vanish silently). If it had rules or a
default other than apitorrent, each torrent with a tracker on one of those hosts (every
torrent, for a non-apitorrent default) is stopped with: "Client identity was removed in
<version>. Check that <host> lists apitorrent, then resume." Resuming clears it.

## Verification

- `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, web tests and
  typecheck.
- `git grep -i -E "Deluge/|qBittorrent/|Transmission/|-DE2|-qB4|-TR4"` over `crates/` and
  `web/src` finds no client strings outside the Deluge import's own reading of Deluge.
- Migration test: a database with a rule for a host loads; a torrent on that host is
  stopped with the error and never announces; the saved settings have no `identity`.
