# Restart for an update when nobody is watching

## Goal

An update doesn't interrupt someone who watches or downloads a file from the server. The new version starts at a quiet moment by itself.

## Approved by the user, 2026-12-25

1. **Know when it's busy.** The server knows whether anyone streams (a TV or a browser) or downloads a file from it. It is quiet only after 10 minutes without any, because a paused TV may drop its connection. BitTorrent peers don't count: they reconnect by themselves.
2. **Wait for quiet.** The built-in updater, and the script that deploys to the seedbox, start the new version only then. The page shows "Update ready, waiting for playback to finish", with a **Restart now** button.
3. **Longest wait: 24 hours.** After that it restarts at the next moment nothing is being sent, without the 10 minutes. An urgent security fix can skip the wait.

Not wanted: a restart without any gap (two versions side by side on one database and the same torrents). Too risky for 15 seconds.

## Decisions

- **One rule, in one place:** `InUse` in `apitorrent-core` (`in_use.rs`). Whatever sends a file to a person holds a `Use` while it does. The updater and the deploy script ask the same function.
- **What counts:** a torrent's files (also in archives, by link, and as a zip), shared media, what TVs play (from here, from a copy, or passed on from another server), and downloads of backups and of `.torrent` files. The limits on downloads (`Slots`) stay as they are; each slot now also holds a `Use`, so both sets of slots are covered.
- **What doesn't:** the read-only folder. A program can keep a file there open for good, and the server can't tell that from someone watching.
- **An open connection that sends nothing** (a film paused in a browser) counts as busy, as it is likely to go on. After the 24 hours, it counts only if it sent something in the last 10 minutes: a forgotten tab can't hold an update forever.
- **After a start** the 10 minutes count from the start: a server that has just started can't know who was paused before.
- **The new program is put in place at once, and only the restart waits.** If the server stops for another reason, it isn't started again by us, and the next start is the new version. A second install while one waits replaces the waiting one, and keeps its 24 hours.
- **A person who installs from the page waits too.** When it's quiet already, the restart follows at once. Otherwise **Restart now** is beside the message.
- **Urgent:** the signed manifest has `urgent: true` when `release/notes/<tag>.urgent` exists in the tag. Such an update restarts at once, wherever it installs. Only a signed manifest can say so.
- **How a script asks:** `apitorrentd ready-to-restart` (exit code 0: now is fine; 3: not yet; 1: can't tell, which is never "quiet"). It asks the running server at `GET /health/restart`, which answers only to a key that the server writes to its data directory at each start, readable by its own user. A check for loopback wouldn't do: behind a reverse proxy on the same machine, every request comes from there. The answer has no names, only whether something is being sent.
- **The deploy to the seedbox** asks before it stops the server, and again right before the stop. When it's not quiet, it changes nothing and says so, and a later run of the pipeline tries again with the build it kept. Nothing waits on the build host, nothing new runs on the seedbox, and the backup, health check, and rollback stay as they are. The pipeline passes on how long the deploy has waited, so the 24 hours hold there too.
- **A server from before this** can't answer. The script then refuses and says so. The first deploy is started by a person, with the option that skips the wait, when nobody is watching. The same option is for an urgent fix.
- **Texts:** reviewed by Gemini 4 Neon. Taken: the note says whether someone is watching right now, what the 24 hours mean, that torrents don't count, and that urgent fixes don't wait. Not taken: "Restart anyway" for the button while someone is watching. The user named it **Restart now**, and the note above it says whom it interrupts.
- **The desktop app** doesn't wait: it installs only when the person at that computer clicks.

## Steps

- [x] `InUse` in the core, held by every slot and by the other downloads
- [x] The updater waits: `waiting` phase, `POST /system/update/restart`, `urgent` in the manifest
- [x] `GET /health/restart` and `apitorrentd ready-to-restart`
- [x] The page: the message, **Restart now**, all eight languages, Gemini's review
- [x] Docs: README, `docs/architecture.md`, `docs/features.json`, `release/README.md`, OpenAPI, generated types
- [x] Tried with a throwaway server: the exit codes, the key, and a stop
- [x] The deploy script is written, and tried with stand-ins (not in this repository)
- [ ] The deploy script is installed on the seedbox. The user said yes (2026-12-25), for the moment the new deploy pipeline goes live, not before: the current pipeline can't use it, and every deploy would be refused. The seedbox already runs a version that can answer, so the first deploy needs no skip.

## Findings

- Zips and what is passed on from another server do hold a slot. Downloads of backups and of several `.torrent` files don't.
- `restart_if_installed` started the new version after any clean stop once one was installed. With a wait of hours in between, Ctrl-C would have started the server again, and under systemd a stop would have ended with exit code 75. It now starts the new version only when the update ended the server.
- A check while an install waits set the phase back to `idle`.
- On Windows, the program that runs is moved aside to `.old` at the first install, so a second one couldn't remove that file. The program in its place isn't running, and is replaced directly.
- A clean shutdown waited for every open connection without a limit, so with a film playing **Restart now** would have hung, and a stop took until systemd killed the server. Open requests now get 5 seconds, then they are closed.
- `apitorrentd` on its own didn't compile (`Response::json` needs a feature of reqwest that only other crates turn on), while clippy and tests of all crates did. Releases build it on its own.

## Things not to do

- Don't take "can't tell" for quiet.
- Don't restart the seedbox or start a deploy to test this.
