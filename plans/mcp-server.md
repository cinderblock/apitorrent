# MCP server

Step 19 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/mcp`.

## Goal

AI assistants look at and control torrents through the Model Context Protocol (MCP), with the
API's own sign-in and permissions. Off until a server admin turns it on.

## Decisions

### Protocol
- The current specification is [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28):
  no handshake, no sessions, every request on its own. Clients of the versions before it are served
  too, also without sessions.
- The official Rust SDK, `rmcp` 3.17 (Apache-2.0, several releases a month, both generations of the
  protocol). Only its server and Streamable HTTP parts, without default features.
- `POST /mcp`, in the daemon. Answers are plain JSON. Not in the OpenAPI document: MCP describes
  itself (`tools/list`).
- `apitorrent mcp` joins it to assistants that start a program and speak over standard input and
  output. It passes messages on, so the tools are defined in one place.

### Sign-in
- **A token, no OAuth for now.** The specification makes OAuth optional. Claude Code, VS Code, and
  Claude's own connectors ("API key") all send a fixed `Authorization: Bearer` header. OAuth would
  make the daemon an authorization server, with client registration, consent pages, and redirect
  addresses, for a server that usually has a handful of users. The stdio command covers clients that
  can't send a header. If OAuth comes later, it ends in the same kind of token.
- **API tokens have a `purpose`** next to their `scope`: `api` (everywhere, as before) or `assistant`
  (only `/mcp`). An assistant often can run commands: with a token that works only at `/mcp`, what
  it can do is what the tools do. The scope says read only, or read and control. It is made, listed,
  and revoked with the other tokens, on the Account page.
- `authn::purpose_allows` lists what a purpose allows, so a new route is refused to it by default. A
  purpose this version doesn't know authenticates nobody. Step 23 adds `media` there.
- Ordinary API tokens and paired devices work at `/mcp` too: they can do more elsewhere. Browser
  sessions don't: nothing in a page needs it.
- **An `Origin` header must be this server's own**, whatever else a request has. For the rest of the
  API a bearer token is enough, but the specification asks for this check on every request. The Host
  check is the one all routes have.

### Permissions
- **A tool calls the API, inside the process** (`mcp::Api`), as the caller. The request goes through the same
  authentication layer, handlers, and checks as one from outside, in the caller's space. There is no
  second set of permission checks to keep in step, and a URL to add follows the same fetch rules.
- Tools the caller can't use aren't listed.

### Tools
- Ten, named for what a person would ask, not one for each route.
- Reading: `list_torrents`, `get_torrent` (overview, files, peers, or trackers), `server_status`,
  `get_settings`, `get_log` (server admins), `search_torrents` (users of the space, as in the API).
- Changing: `add_torrent`, `control_torrents` (pause, resume, recheck, announce), `edit_torrents`
  (label, tags, limits), and `remove_torrents`.
- **Removing takes two calls.** The first removes nothing and says exactly what would go: names, sizes,
  folders, and what happens to the files. It gives a code that works only for that. The files go to
  the trash unless the call says `keep` or `delete_permanently`.
- Lists are pages of 25, at most 100, with `next_offset`.

### Text by strangers
- Torrent and file names, comments, tracker messages, peers' clients, log lines, and search results are
  returned as JSON values, and every answer that has them names those fields in a `notice`.
  The server's instructions say what that means.
- Control characters, invisible characters, and characters that change the reading direction are taken
  out, and long texts are cut.
- Trackers are shown as scheme and host: passkeys are in the rest. Magnet links, which hold announce
  addresses, aren't returned. Everything else goes through the log's `redact`.
- Settings are a chosen list of fields, so one added later isn't shown by accident.

## Findings

- `rmcp`'s Origin check is off by default, and its Host check allows loopback names only. Both are
  turned off there: `guard` does them, for the names this server has.
- The web UI answers unknown paths with its page. A client that looks for OAuth metadata below
  `/.well-known/` would get HTML, so those are a 404.
- Claude's connectors (claude.ai, mobile, and remote ones in Claude Desktop) connect from Anthropic's
  servers: they need a public address on port 443. `claude_desktop_config.json` takes only commands.

## Progress

- [x] Token purpose (shared with step 23): 5d0b2cdb
- [x] `/mcp`, its setting, and the tools
- [x] `apitorrent mcp`
- [x] Settings and Account page, in every language
- [x] Tests with the SDK's client
- [x] CI on Linux, Windows, and macOS: [run 51301558872](https://github.com/cinderblock/apitorrent/actions/runs/51301558872)
- [x] Docs: how to connect; README; `docs/features.json`
- [x] Tried with a real client: Claude Code 2.1.354 against a daemon on Linux, over HTTP and through
  `apitorrent mcp`; read-only and revoked tokens. Not tried: Claude Desktop, its custom connectors, and VS Code
- [x] Gemini review

## Open questions

None yet.

## Things not to do

- No route without sign-in. No tool that skips the API's checks.
- No page of its own in the UI without asking the user.
