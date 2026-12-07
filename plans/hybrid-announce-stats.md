# Hybrid torrents: each byte reported once per tracker

## Goal

A v1+v2 hybrid announces under two hashes (two lanes in
`crates/apitorrent-engine/src/announce.rs`). Both lanes reported the entry's whole
uploaded/downloaded, so a tracker that registers both hashes and credits them to one account
counted every byte twice. Fix it so the sum of what any tracker is told equals the real
transfer, on every kind of tracker. Spaces keep reporting per space.

## Reference behaviour (sources)

- **libtorrent 2.0 (RC_2_0, `src/torrent.cpp` at blob `1f5dc9ef`, branch head `1a1b952c`)**,
  `torrent::announce_with_tracker`
  (<https://github.com/arvidn/libtorrent/blob/RC_2_0/src/torrent.cpp>): `req.uploaded` /
  `req.downloaded` are set once from `m_stat.total_payload_upload()` /
  `total_payload_download()`, then the loop `for (protocol_version const ih : all_versions)`
  sends that same request with `req.info_hash = m_torrent_file->info_hashes().get(ih)` for
  v1 and v2 alike, on every listen-socket endpoint. No special case for hybrids or for
  private torrents (the only `priv()` checks there are DHT/LSD and sending our IPs).
  Master (`src/torrent.cpp` ~L3590–3688) is the same. ChangeLog has no entry changing it.
  So libtorrent reports identical cumulative totals under both hashes.
- **BEP 52** (<https://www.bittorrent.org/beps/bep_0052.html>), "Upgrade Path":
  "Implementations supporting both formats can join both swarms by calculating the new and
  old infohashes". Its tracker section defines `uploaded` as "the total amount uploaded so
  far". Nothing on how to split stats between the two swarms.
- **How a ratio tracker credits** (UNIT3D, `app/Jobs/ProcessAnnounce.php` at `8b88f4c8`,
  <https://github.com/HDInnovations/UNIT3D/blob/master/app/Jobs/ProcessAnnounce.php> L82–83):
  `uploadedDelta = max(uploaded - peer.uploaded, 0)` per (torrent, peer) record, and the
  torrent is looked up by one `info_hash` column (`AnnounceController::checkTorrent`); an
  unknown hash goes to `UnregisteredInfoHash`. So:
  - libtorrent's identical totals are harmless where only one hash is registered (today's
    private trackers) and where both hashes alias one torrent (same peer record, delta 0).
  - They double-count where both hashes are registered as **separate** torrents on one
    account: two peer records, each credited the full delta.
  - Zero stats on the second hash fix the separate case, but on an **aliasing** tracker the
    record alternates real→0→real, and `max(real - 0, 0)` re-credits the whole total. No
    per-lane numbering is safe on both kinds of tracker at once.

## Decisions

1. The **v1 lane carries the stats** (first lane; a v2-only torrent has just the one lane).
   Every ratio tracker keys torrents on the SHA-1 info hash, and it is the hash libtorrent's
   v1 API and every older client report under.
2. The **v2 lane of a public hybrid reports 0 uploaded / 0 downloaded** on every announce
   (started, regular, completed, stopped). It still joins the v2 swarm, as BEP 52 suggests.
   Public trackers don't credit accounts; where one registers both hashes separately, the
   sum is now the real transfer.
3. **A tracker that credits accounts gets only the v1 hash**: every tracker of a private
   torrent, and any tracker whose URL carries a passkey (`apitorrent_tracker::passkey::find`).
   Two sessions on one ratio tracker can't be made safe (see above), so we diverge from
   libtorrent here on purpose. Cost: a private tracker that registered only the v2 hash of a
   hybrid wouldn't see us; none is known, and every known ratio tracker keys on SHA-1.
4. Spaces: unchanged. Each entry (space) has its own `Announcer`; the covered-URL rule in
   `TorrentActor::announce` still gives a shared tracker to one entry.

## Steps

- [x] Research libtorrent, BEP 52, a ratio tracker's crediting.
- [x] `announce.rs`: lanes know if they are primary; secondary lanes report zero and skip
      account trackers (also on `retarget`). `Announcer::new` takes `private`.
- [x] Unit test: fake ratio tracker registering both hashes, crediting one account; summed
      credit equals real transfer through start/regular/complete/stop/resume/retarget.
- [x] Unit tests: private hybrid announces only v1; passkey URL skipped on v2 lane.
- [x] Integration test (`tests/tracker.rs`): real sessions, HTTP fake tracker, hybrid; per
      hash, per peer id, summed reported totals equal the sessions' real transfer.
- [x] Repo checks, commit (remove ISSUES.md entry), merge to master, push, desktop rebuild.
      Fix `0bbcf0e` pushed to origin/master (CI run 47763437126 green). Merged into local
      master as `1faf9c6`, which also holds 5 unpushed commits of the publish thread, left
      for that thread to push. Desktop app rebuilt at `1faf9c6` and running
      (2026-12-06 11:12 PM PST).

## Findings / gotchas

- Verified the tests catch the bug: with `lane_report` returning the totals on every lane and
  `credits_accounts` returning false (the old behaviour), 3 unit tests and both new
  integration tests fail; with the fix, `cargo clippy --all-targets -D warnings` and
  `cargo test` pass on the build host.
- Residual assumption: a tracker that credits accounts either belongs to a private torrent
  or has a passkey in its URL. A public torrent on an account tracker with neither, which
  also aliases both hashes to one torrent, could still re-credit after a v2 announce.

- Tracker errors reach the announcer as strings (`e.to_string()`), so "tracker said no" vs
  "network" can't be told apart there without a wider change; not needed for this design.

## Things not to do

- Don't touch the magnet metadata-fetch tracker session code (another thread owns it).
