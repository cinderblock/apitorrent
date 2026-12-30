# A small DLNA server for another apitorrent's media

Branch `dlna-headless`. The user asked for it (2026-12-28): "a mini headless app that is just the DLNA server that connects to some configured apitorrent upstream … simple cli or a config.yml (or whatever) next to the binary … cache size max and/or free space control".

## Goal

`apitorrent-dlnad`: one program for the home network. It shows one apitorrent server's shared media to TVs, as the daemon does with "Media from other servers", without the torrent client, database, API, or web UI.

## Decisions

- **The daemon's own code, taken out, not copied.** The TV listener, the other servers, and the copies move to crates of their own, and the daemon uses them from there. Starting a whole `Core` with everything switched off was the short way; it would still open peer ports and keep its settings in a database beside the config file.
- **TOML, not YAML:** `apitorrent-dlnad.toml` next to the program, or `--config`. `serde_yaml` is no longer maintained. Unknown keys are errors.
- **Every setting is also an option and an `APITORRENT_DLNA_*` variable.** They win over the file. The token has no option, because other users of the machine can read a program's arguments: a variable, a file, or the config.
- **One upstream**, with extra addresses. The daemon is there for several.
- **The network interface has to be chosen**, as in the daemon. Without one, the error lists those there are. `auto` is a choice too (2026-12-29): the interface with a router and a private address. The web UI and the installer need it, because nobody knows the new machine's names beforehand.
- **Copies are kept when `max-size` or `min-free-space` is set.** Both may be. Without `min-free-space`, 5 GiB stay free. Without either any more, or with another folder, the copies kept before are deleted.
- **State** (the id TVs know it by, the upstream's key, covers, copies) is in `data-dir`: `apitorrent-dlnad-data` next to the config file unless set.
- It starts while the upstream is off, and shows what it has copies of. It stops with an error when the upstream refuses the token.
- **No name for the upstream.** TVs would show it only while the upstream is off and nothing of it is kept. Its host stands there.
- Not asked for, so not there: a web page, updates of itself, a container image.

## Setting a machine up

Asked 2026-12-29: "can the desktop app/browser app give me a modal way to create the config file to connect to the server? mints a new read-only token and links things. is there a simple .sh we can include that downloads the latest apitorrent-dlnad for the current machine? so i can put the pair on a usb stick … also needs advanced configs to support setting up the connection through the proxy as well."

- **The dialog** is in Settings → Media, "TVs somewhere else" (`TvBoxDialog.tsx`, `tvBox.ts`). The token has the purpose `media`. The address is filled in when the page knows it. The pairing code is shown only when the server uses its own self-signed certificate: with a real one there's nothing to pair (the user, 2026-12-29). In the app, the device needs the permission to manage the account.
- **"The proxy" is the relay**: a reverse proxy near home, as an extra address (`other-urls`). UDP through it needs nothing in the file. (The user was told that it is taken this way, and to say so if not.)
- **`install-dlnad.sh`** is a file of each release, not a part of the web UI, so it is always the newest. It sets up a systemd service; `--download` only downloads. It checks the download against `apitorrent-dlnad-manifest.json`, so it works from the first release that has that.
- The installed config file is never replaced unasked, only with `--config`.
- Contract: `crates/apitorrent-dlnad/tests/from-the-web-ui.toml` is what the web's test writes and the program's test reads.

## Who is connected

Asked 2026-12-29: "can I also "name" this deployment so that I see the name in some "active connections" list on the server? So i can revoke it? If someone steals my box, I want to be able to revoke their access. Also need to see usage stats/live bandwidth per-remote".

- **Two names** (the user, 2026-12-29). The "Computer name" says which computer it is: it names the token, so it's what "Shared media access" shows, and it's not in the file. The "Name on TVs" says which server the media comes from (`[tv] name`), and can be changed in the file later. In 0.6.6 one "Name" was both, and the token was called `apitorrent-dlnad: <name>`. Revoking the token ends its transfers at once, also those over UDP and through a relay.
- **The list** is a card of its own in Settings → Media, "Shared media access" (`MediaRemotes.tsx`, `GET /media/remotes`): one row for each token for playing media, so other apitorrent servers are in it too. It is there while anyone has access. Server admins see everyone's tokens, and can revoke only their own, as on the Account page.
- **Counted per token, on the server** (`apitorrent-auth`, `usage.rs`), so nothing on the other side has to be new. Only the bytes of files count, not lists or covers. They are written down by the hour in the auth database, each minute and when the server stops, and go when the token does. "24 hours" and "30 days" are the last ones, not calendar days: the server doesn't know the viewer's time zone.
- The address of a box behind a relay is the relay's. That also shows that it uses the relay.
- Not in backups: how much went out says nothing about who may have what.

**Asked, not decided:** should `apitorrent-dlnad` try every address with the token when it starts, and log which work? Now it asks only the main one, and a broken extra address is noticed only by its absence. Recommended.

## Crates

- `apitorrent-disk`: reading and writing at a place in a file, sparse files, free space. From the engine and the core.
- `apitorrent-media`: another server (`servers`), the copies (`cache`), covers on disk, and what TVs see of all of it (`Everything`, over the trait `Own` for what a program has itself). From `core::media`.
- `apitorrent-http`: listening sockets that come and go, and sending files in parts. From `server::{listen, handover, content_routes}`.
- `apitorrent-tv`: the listener for TVs, over the trait `Library`. From `server::tv`. The core is one `Library`; the small server is the other.
- `apitorrent-dlnad`: the program.

## Progress

- [x] Extract the crates; all tests of the daemon pass (one test calls `everything().search` in place of `tv_search`)
- [x] The program, with tests against a real daemon as upstream (`tests/program.rs`: plays, copies, restarts without the upstream, deletes the copies without a limit)
- [x] README, architecture, features, release build; Gemini reviewed the public text (2026-12-28)
- [x] The dialog, the installer, and `auto`; Gemini's review and the translations of the new texts (2026-12-29)
- [x] Compile and test the Rust code of `auto` and of the app's save command: it built the first time, and all tests pass on the build host
- [x] On `master` as `f231f89c` (2026-12-29). CI passes on all systems, and Linux installs it with `install-dlnad.sh` for real. Only the fuzz job fails, as it did before: that day's nightly Rust doesn't compile `asn1-rs` (rust-lang/rust#168350)
- [x] Released in 0.6.6 (2026-12-29, [release-0.6.6.md](release-0.6.6.md)), where the installer's download works
- [x] Who is connected: the list, live speeds, usage, and revoking. On `master` as `e9a0ae7f` and `831e8c7f`, after 0.6.6 (2026-12-29)
- [x] Two names, no pairing code with a real certificate, and links for a new tab open in the browser from the desktop app (they did nothing there, the installer's download among them). On `master` as `0c351ef9` and `aae68495`, after 0.6.6 (2026-12-29). Not clicked in the real app yet
- [ ] The user tries it at home with a real TV

## Things not to do

- No discovery traffic on the user's own network, and no Windows Firewall rules (see `dlna.md`).
