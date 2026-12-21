# Notifications, and running a program

Step 3 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/notifications`.

## Goal

apitorrent tells people when a torrent is added, finishes, or has an error (webhook, ntfy,
Discord, email), and can run a program when one is added or finishes.

## Decisions

- **`plugins/notifications`**, space-aware: each space has its own settings. One webhook, one
  ntfy topic, and one Discord webhook per space.
- **Addresses that carry a key are secrets** (`writeOnly`): the webhook's URL and its
  `Authorization` header, Discord's webhook URL, and ntfy's topic and token. ntfy's topic is
  its password, so the form offers to generate one.
- **Nothing a plugin logs or answers names a secret**: an error names the service and the
  host, never the URL. `fetch` puts the whole URL in its errors.
- **"Send a test"** is a button in the plugin's settings. It shows for a plugin that serves
  `POST /test`, and sends with the saved settings.
- **Many at once become one message** on ntfy and Discord. A webhook gets every event.
- **The program is set on the daemon only**: `--on-added` and `--on-finished`
  (`APITORRENT_ON_ADDED`, `APITORRENT_ON_FINISHED`). No route or setting can change it; the
  API and the UI show its path to server admins.
- **The value is a full path, or a JSON list** of the program and its arguments, like a
  Dockerfile's `ENTRYPOINT`. No splitting and no quoting rules.
- **Torrent values go in environment variables only**, so nothing a stranger chose is on a
  command line, where a name like `--help` would be read as an option. Batch files and
  `cmd.exe` are refused: `cmd` reads what `%NAME%` expands to as code.
- **Imported torrents** run no "added" program and send no "added" message.
- **Email needed a wider plugin API**, and the user said yes on 2026-12-19: the
  `smtpFromSettings` permission and `api.email.send`. A plugin may only use the mail server
  in its settings. The host connects, always over TLS, signs in, and writes the message.
- **The plugin is now 1.1.0**, and asks to be approved again for the new permission.
- **The mail server's errors have codes** (`sign_in_refused`, `refused`, `try_later`,
  `unreachable`, `invalid_request`), so a plugin knows whether to try again.

## Steps

1. [x] Events: "finished" is right after a restart, and "added" knows about imports
2. [x] Run a program: core, daemon flags, `GET /programs`, a card in Settings → Files
3. [x] The plugin, with tests against local servers
4. [x] "Send a test" in the plugin's settings
5. [x] Docs, `features.md`, tick step 3
6. [x] Push and CI (green on `360af2d`), local builds, clean up
7. [x] Email: built, tested, and pushed (CI green on `49d12d9`)
8. [x] Gemini's review of the texts (README, the plugin's form, the UI), 2026-12-20. The plugin
   is 1.1.1 for it, since a daemon is offered each version once; it asks for nothing more

## Findings

- After a restart every torrent first reads "downloading, 0 %", until its task has looked at
  its pieces. `torrent.finished` came from progress reaching 1, so a finished torrent could
  finish again on every start. It now comes from the stored completion date.
- An import adds a magnet link first and records that it was imported afterwards, so the
  first summary doesn't say so. "Added" is held back a moment for that.
- `fetch` in the plugin host refuses names that resolve to a local address. A server on the
  local network has to be given by IP address.

- The plugin runtime's `Response` has no `body` stream, and a route has 30 s to answer.
- Five wrong values for `--on-finished` were tried on the daemon: each stops it at start, with
  the reason.

- CI run 50490559481 hung on Ubuntu in a uTP test from step 2,
  `a_closed_socket_frees_its_port`, about 1 run in 300. Nothing ran away: every thread was
  asleep. It was a bug in `apitorrent-utp`, not in the test. A peer that restarts on the same
  port can pick connection ids the other side still holds:
  - Its SYN was taken for a repeat of the old connection's and ignored, so `connect` timed out
    and `accept` waited for ever. A SYN with another sequence number now replaces the old
    connection.
  - A reset may carry either of a connection's two ids, so one meant for the old connection
    could end its new neighbour. A reset now has to name a packet the connection sent, and
    ours name the packet they answer, as libutp's do.
- The same test took its port from the range the system hands out from, so another process could
  get it while it was closed (`AddrInUse`, seen once). It now uses one below that range.
  That failed once more in 51,000 repeats, with four copies of the test running at once, which
  can pick each other's port. With a port range each, 2.4 million closes never found the port
  taken, so `close` is not suspected.
- The macOS job of that run lost its runner after an hour in the same step. GitHub kept no log,
  so that it was the same hang is likely, not proven. Every CI job now has a time limit.

- `lettre`'s own STARTTLS is tied to its own TLS set-up, so `smtp.rs` does that step itself and
  gives `lettre` the encrypted connection. `lettre` waits for a greeting, which a server
  doesn't repeat after STARTTLS, so it is given one.
- `Message-ID` and `EHLO` would hold the machine's name. Both are set to say nothing about it.

## Things not to do

- Don't send anything to a real service from a test.
- Branch `plugin-blocklists` changes the approval screen and the plugin API too: leave its
  parts alone.
- Don't touch the import code: `import-biglybt` and `import-one-click` change it.
