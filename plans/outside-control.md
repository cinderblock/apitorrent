# Control from outside

Step 13 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/outside-control`.

## Goal

Four things, each landing as its own commit:

1. **OpenAPI document** of the whole API, made from the Rust types and routes.
2. **Command line** to control a running daemon, here or on another machine.
3. **Prometheus metrics** at `/metrics`.
4. **A URL sub-path** (`https://example.com/torrents/`) for everything the server serves.

## Decisions

### OpenAPI
- `utoipa` 6: `ToSchema` beside ts-rs's `TS` on the same types, and `#[utoipa::path]` on the
  handlers. Routes are registered from those attributes (`routes!`), so a path or method can't
  differ from the document.
- `clippy.toml` refuses plain `.route` on that router, so a new route can't be left out.
- What requests and answers hold is checked by tests: the shared test helper compares every
  request that was accepted, and every answer, with the document.
- Served at `/api/v1/openapi.json`, signed in like the rest. A copy is in the repo as
  `docs/openapi.json`; a test fails when it is out of date.
- Not in it: plugins' own routes, which each plugin defines.

### Command line
- Its own crate, `crates/apitorrent-cli`, a client of the API through `apitorrent-client`. A
  library with a thin `apitorrent` binary, so a computer without a server needs only that.
- `apitorrentd` started under the name `apitorrent` is the same command (as rustup does it), so
  on a server the installer and the image only add a link, and a self-update brings it along.
- Signs in as a paired device (approved in the browser), or with a token that is typed without
  being shown, piped in, or in a file (`APITORRENT_TOKEN_FILE`). No option takes a secret.

### Prometheus metrics
- `/metrics`, behind the same sign-in as the API. A token shows its own space, as for
  `/api/v1/memory`; the server's own figures are for server admins and name no space. Several
  spaces are several scrape jobs.
- Each torrent's series only with `?torrents=true`: the scrape job decides, not a setting.
- No tracker, error, or path in a label.

### URL sub-path
- The setting is the path of `--public-url`. It belongs to that URL's host only, so
  `http://localhost:8742` on the server stays at the root.
- The path is taken off before routing, whether or not the proxy did. A path that begins like
  one of the server's own (`/api`, `/s`, …) is refused at startup, as those two couldn't be
  told apart.
- The cookie there is `__Secure-apitorrent-session; Path=/torrents`: `__Host-` needs `Path=/`.
- The web UI is built once. Its scripts and styles find each other by relative address, and the
  server puts the path into the page it serves there.
- Apps on one host are one origin to a browser: the README says to share only with trusted ones.

## Findings

- `utoipa` infers bodies and simple path parameters from a handler's arguments, but not
  `Query<T>` or a path of a type of ours: name those in `params(…)`. The tests refuse a query
  parameter that isn't described, and a path whose parameters don't match.
- `apitorrent show --json` is the API's `TorrentDetail`: the list's fields are in `summary`.
- `APITORRENT_SPACE`, which the daemon gives the programs it runs, is also the command's
  `--space`, so the command works in the right space in such a script.
- A `--token-file` isn't refused for being readable by others, because a container's secrets
  usually are. The command's own file of sign-ins is always the owner's alone.
- The sub-path was checked in a headless browser behind nginx and Caddy (keeping the path, and
  taking it off): setup and sign-in with a passkey, the live connection, spaces, links, an
  invitation, and the command line. No request left the path.
- Schemas used only in parameters aren't collected; `openapi::document` adds them.

## Progress

- [x] OpenAPI document
- [x] Command line
- [x] Prometheus metrics
- [x] URL sub-path
- [ ] Gemini review of help text and docs
- [ ] Step 13 ticked, CI green, own build output removed

## Things not to do

- Never open a route without sign-in, or loosen the Host and Origin checks.
- Never touch the user's real proxy or server config.
- No page of its own in the UI without asking the user.
