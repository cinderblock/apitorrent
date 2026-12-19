# One-click import

## Goal

Step 1 of "Next: make switching trivial and seamless" in `plans/client-imports.md`, approved
by the user 2026-12-19: when apitorrent finds another torrent client on the server, bring
everything over with the default choices in one click, with the options one click away.
"I want it to be trivial and seamless to switch to this." The usual switch is on the same
machine, with the data already there, so nothing is copied.

## Environment

- Branch `import-one-click`, in its own worktree. Rust and web checks run on the build host.
- **Blocked** until the three take-over fixes are on `origin/master` (branch
  `import-takeover-fixes`): stopped torrents stay stopped, progress made after the import is
  synced, magnets are listed. Landed means their `ISSUES.md` entries are gone and they are
  ticked in `plans/client-imports.md`. Design only until then.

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
3. **The click is today's import with `paused: false`** and `DEFAULT_OPTIONS`, with the ids of
   the torrents that can come. The server already stops the running ones in the client first,
   then starts them here. None of the client's own settings are taken, as in the wizard.
   (The wizard itself still starts from "everything paused".)
4. **Which space**:
   - From the new-space form: the new space, with what the form has.
   - An installation already partly imported into the page's space: that space again.
   - The only installation that has torrents, and the page's space is empty: the page's space.
   - Otherwise a space of its own, as two installations become two spaces today. An
     existing empty space with the suggested slug is reused (an earlier try may have made it);
     a slug that is taken gets `-2`, `-3`.
   - Someone who can't create spaces: the page's space.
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
8. **Partly done**: the card turns into the job's progress, then its report: what moved, and
   what didn't with each reason.
   - Imported but not stopped there: they are paused here. "Try again" is the take-over
     job, with the login if one is asked for.
   - Not imported: "Try again" is the import again. What the space has is skipped, so it is
     safe to repeat.
   - After a reload, the card is rebuilt from `/import/found` and `/import/waiting`, so it
     doesn't depend on the tab or on the job still being in the daemon's memory.

## Steps

1. [ ] ← Wait for the take-over fixes, then merge `origin/master`. Re-read what they changed.
2. [ ] Server: the preview says when a torrent has progress but its files aren't there or are
   too short, checked off the async runtime. Tests.
3. [ ] Web: the pure decisions, with tests; then `FoundClients`; then the three places.
4. [ ] Wording: check whether the import UI's review (thread `7b8ccffe`) has landed. Then the
   public-facing review (quota back about 2026-12-19 2:00 PM PST (22:00Z)).
5. [ ] Try it in a headless browser against a daemon: one client, two clients, a login,
   must be closed, partly failed and tried again, missing files, private trackers.
6. [ ] README, `docs/architecture.md`, `docs/features.md`; tick it in
   `plans/client-imports.md`.
7. [ ] Checks on the build host, push, watch CI, then the `apitorrent-local-builds` skill.

## Findings

- **Missing files would be downloaded again.** The preview looks only at paths against the
  storage roots, never at the disk. `validate_resume` (`apitorrent-engine/src/torrent.rs`)
  drops the pieces of files that aren't there, and a started torrent then downloads them.
  So a client that saw its downloads under another path (a container, another mount) would
  have everything fetched again by one click. Read in the code, not reproduced.
- `take_over_running` (`client_import.rs`) imports everything paused with a warning when the
  client can't be made to stop its torrents, so a failed stop loses nothing.
- `/import/found` counts what is imported into the page's space and into others, but doesn't
  name the others.
- `SpaceView.stats.torrents` says whether a space is empty.
- The translation layer is on master (`plans/ui-translation.md`). New files can use it from
  the start and go in `web/.oxlintrc.json`; `clients.ts` and the wizard aren't converted yet.

## Open questions

None.

## Things not to do

- Don't start a torrent that was stopped in the other client.
- Don't skip anything silently, or hide the private trackers behind the options.
- Don't name particular clients in the new code, or say what one can't do.
- Moving from another machine is a separate step; leave it.
