# Agent notes

## Where it runs

Production apitorrent runs on a headless seedbox, not on the Windows development machine.
Design defaults (remote access, web UI settings, headless operation) around a headless
server.

On the development machine, short real-world interop tests are fine, but leave nothing
behind: no daemons still running, no firewall rules, no seeding. Anything long-running
belongs on the seedbox. If an interop test needs an inbound Windows Firewall rule, add it
in its own group (`apitorrent-testing`) and remove it when the test ends.

## This repo is public

Everything here can be read by anyone: plans, commit messages, branch names, test data, and
benchmark results. Never write the name, address, or domain of any of the user's machines or
servers, or the names of other people who use them. Say "the seedbox", "the build host", or "the
development machine", and use `example` domains (the user, 2026-12-23). Before you commit, read
your diff and message for them.

## How to describe it

apitorrent is something new, not a replacement for Deluge or any other client. It takes
the best features of Deluge, qBittorrent, Transmission and others, isn't held back by
their old decisions, and adds features for the communities that use them. Speak well of
other clients, and never say what another client "can't do". Deluge import is an
onboarding feature, not a pitch.

This applies to READMEs, docs, UI copy, release notes, commit messages, and briefs for
other agents.

## Feature coverage

`docs/features.md` (generated from `docs/features.json`) tracks which of the features people
expect from a client apitorrent has. When a change adds or finishes one, update its entry in
`docs/features.json` in the same commit and run `bun run features`. Omit another client's key
when the feature isn't confirmed there; never mark it as missing. A "partly" or "plugin" entry
needs one sentence on what the client does cover, and a link to its own docs, source, or plugin.
Only torrent and download programs, and add-ons made for them, count toward another client's
coverage: a general tool that happens to do the same job doesn't (the user, 2026-12-23).

## The interface's text

Text in `web/` goes through the translation layer, and every language is complete: translate what
you add or change in the same commit (`docs/translating.md`, "For developers").

## Pushing

Push finished work to `master` without asking, once the checks pass (the user,
2026-12-08). The repo is public, so CI costs nothing.

## The local desktop app

The user runs the desktop app on the development machine from
`target/desktop-app/run/apitorrent-desktop.exe`. After a change lands on master, always
rebuild it and restart it, without asking (the user, 2026-11-22: "yes. always").

When the user-level skill `apitorrent-local-builds` is listed, follow it instead of the
steps below: it holds the user's own build and deploy steps. Otherwise:

1. Build from a clean worktree at that commit, so other threads' uncommitted work stays
   out: `bun run build` in `web/`, then `cargo build --release -p apitorrent-desktop
   --features tauri/custom-protocol`. Without `custom-protocol` the window points at the
   Vite dev server and shows a black window.
2. Stop the running app by its PID (never by name), copy the new exe over the one in
   `target/desktop-app/run/` (copy, don't link), and start it again.
3. Check that it came up, and say which commit it now runs.
