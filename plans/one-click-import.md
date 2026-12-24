# One-click import

## Goal

Step 1 of "Next: make switching trivial and seamless" in `plans/client-imports.md`, approved
by the user 2026-12-19: when apitorrent finds another torrent client on the server, bring
everything over with the default choices in one click, with the options one click away.
"I want it to be trivial and seamless to switch to this." The usual switch is on the same
machine, with the data already there, so nothing is copied.

## Environment

- Branch `import-one-click`, in its own worktree. Rust and web checks run on the build host.
- The three take-over fixes it needed are on `origin/master` (`046a496`, `07dace0`,
  `352f078`), merged here in `6f0bf92`.
- Browser try-out: real qBittorrent and Transmission, and a made-up µTorrent folder with a
  stand-in process, in a container on the build host (`~/ephemeral/apitorrent/one-click-interop/`,
  no network; the daemon's web UI only through a socket file and ssh), driven by headless
  Chromium here.

## Decisions already made

By the user: no new page; the full wizard stays one click away; copy no data; private
trackers' hosts are shown before the click.

By the agent (the user can overrule):

1. **One component, `FoundClients`**, with a card per installation from `GET /import/found`,
   used in the empty torrent list, the new-space form, and Settings → Import. The decisions
   (where to, what blocks it, what it says) are pure functions in a file of their own with
   tests. It reads names and traits from `clients.ts` only, so a new client needs nothing here.
2. **Each card asks for a preview** for the space it would go into, and says from that what
   will happen: how many torrents, which space, that the files stay where they are, how many
   run there and move here, and how many are stopped and stay stopped.
3. **The click is one server job: import everything paused, then take over those torrents**
   (`takeOver: true`), with `DEFAULT_OPTIONS` and the ids of the torrents that can come. It
   was going to be an import with `paused: false`; the take-over also marks stopped torrents
   as taken over, catches up on progress, and leaves one whose files are gone waiting with a
   reason. It goes on if the tab closes. None of the client's own settings are taken, as in
   the wizard. (The wizard itself still starts from "everything paused".)
4. **Which space**:
   - From the new-space form: the new space, with what the form has.
   - An installation already partly imported into the page's space: that space again.
   - The only installation that has torrents, and the page's space is empty: the page's space.
   - Otherwise a space of its own, as two installations become two spaces today. An
     existing empty space with the suggested slug is reused (an earlier try may have made it);
     a slug that is taken gets `-2`, `-3`.
   - Someone who can't create spaces: the page's space.
   - Two clients whose installations have the same name (both in one home folder) get spaces
     named after the client.
   - The card always names the space, and "Options…" opens the wizard to choose another.
5. **It stops and asks only when it has to**:
   - Needs a login: the login fields are in the card, and the button waits for them.
   - Has to be closed first: the card says so, with "Check again". Only when some of its
     torrents run there.
   - Some can't come over: counted and listed with each reason before the click. The button
     then says how many do come.
   - Nothing running there: none of the first two matter.
6. **Files that aren't where the client says count as "can't come over"** here (see
   Findings). The card offers the wizard, whose path mapping is the fix.
7. **Private trackers**: their hosts are in the card, above the button, with the advice to
   check that each lists apitorrent.
8. **Partly done**: the click opens the import dialog on the job: its progress, then its
   report: what moved, and what didn't with each reason.
   - Imported but not stopped there: they are paused here. "Try again" is the take-over
     job, with the login if one is asked for.
   - Not imported: "Try again" is the import again. What the space has is skipped, so it is
     safe to repeat.
   - After a reload, the card is rebuilt from `/import/found` and `/import/waiting`, so it
     doesn't depend on the tab or on the job still being in the daemon's memory.

## Steps

1. [x] Wait for the take-over fixes, then merge `origin/master`. Re-read what they changed.
2. [x] Server: the preview says when a torrent has progress but its files aren't there or are
   too short, checked off the async runtime. Tests.
3. [x] Web: the pure decisions, with tests; then `FoundClients`; then the three places.
4. [x] Wording: reviewed by Gemini 4 Neon; all twelve suggestions taken, a few reworded. The
   import wizard's own review (thread `7b8ccffe`) lands separately.
5. [x] Try it in a headless browser against a daemon: one client, two clients, a login,
   must be closed, partly failed and tried again, missing files, private trackers.
6. [x] README, `docs/architecture.md`, `docs/features.md`; tick it in
   `plans/client-imports.md`.
7. [x] Checks, push, and CI: on master as `949e598`, every CI job green.
8. [x] 2026-12-20: shared pieces, read-only files, and a real µTorrent 3.6.0. Every CI job
   green (https://github.com/cinderblock/apitorrent/actions/runs/50720130089).

## Findings

- **Missing files would be downloaded again.** The preview looks only at paths against the
  storage roots, never at the disk. `validate_resume` (`apitorrent-engine/src/torrent.rs`)
  drops the pieces of files that aren't there, and a started torrent then downloads them.
  So a client that saw its downloads under another path (a container, another mount) would
  have everything fetched again by one click. Read in the code, not reproduced.
- The preview now reports them (`filesProblem`), and one click leaves them out.
- Moving to another space inside the page (`navigate`) changes the address but keeps the old
  space's context: the cards then spoke of the wrong space. `navigateIn` loads the page. The
  wizard's "Open space" had the same fault.
- A save path from another system (`D:\…` on Linux) isn't used by the planner, which puts the
  torrent in the default folder. The preview names the client's own path as the reason.
- Tried 2026-12-19: wrong login (nothing lost, all waiting), then the right one; must be
  closed, then closed; files missing; private trackers; two clients; the only client into the
  page's space; the new-space form; Settings → Import; 390 px wide; `en-XA`. In the other
  clients afterwards only the torrent left behind was still running.
- `take_over_running` (`client_import.rs`) imports everything paused with a warning when the
  client can't be made to stop its torrents, so a failed stop loses nothing.
- `/import/found` counts what is imported into the page's space and into others, but doesn't
  name the others.
- `SpaceView.stats.torrents` says whether a space is empty.
- The translation layer is on master (`plans/ui-translation.md`). New files can use it from
  the start and go in `web/.oxlintrc.json`; `clients.ts` and the wizard aren't converted yet.

- Checks on the merged code, 2026-12-19: clippy and all default-member tests on Linux (1,472)
  and Windows (1,459), 343 web tests, typecheck, and lint.
- A full debug build of the workspace with its tests takes about 50 GB, and filled the disk on
  both machines ("No space left on device", and `link.exe` exit codes 1318 and 1140). With
  `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0` it takes about 14 GB.
- µTorrent was first tried with a made-up folder and a stand-in process. Tried 2026-12-20
  with a real 3.6.0 in a Windows VM; see `plans/client-imports.md` for its part store and
  its read-only files, which couldn't be seeded until then.
- **Pieces shared by a wanted and a skipped file** were dropped on import and downloaded
  again, since the torrent's own part store starts out empty. The engine now fills it at the
  start from the skipped file or from the other client's part store
  (`foreign_parts.rs`, `Storage::recover_shared`), checked by hash, and only reads those.
- Skipping two files that share a piece, one after the other, with the delete policy, kept
  only the first one's part of it while the piece still counted as whole.

## Open questions

None.

## Things not to do

- Don't start a torrent that was stopped in the other client.
- Don't skip anything silently, or hide the private trackers behind the options.
- Don't name particular clients in the new code, or say what one can't do.
- Moving from another machine is a separate step; leave it.
