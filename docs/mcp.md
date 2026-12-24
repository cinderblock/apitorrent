# Connecting an AI assistant

An AI assistant can use apitorrent through MCP, the [Model Context Protocol](https://modelcontextprotocol.io).
Ask it which torrents are stuck and why, have it tidy up labels, or let it add something for you.

It is off until you turn it on.

## Set it up

1. **Turn it on.** A server admin goes to Settings → Network → AI assistants and turns on **Let assistants
   connect**.
2. **Make a token.** On your Account page, under API tokens, choose **AI assistant** and what it may do: **Read
   only**, or **Read and control**. Copy the token: it is shown once.
3. **Connect the assistant**, as below. The address is your server's, with `/mcp` at the end, such as
   `https://torrents.example.com/mcp`.

To disconnect it, revoke its token on the Account page.

### Claude Code

```sh
claude mcp add --transport http apitorrent https://torrents.example.com/mcp \
  --header "Authorization: Bearer YOUR_TOKEN"
```

Add `--scope user` to have it in all your projects. `claude mcp list` says whether it connects.

`claude mcp add` leaves the token in your shell's history. To avoid that, set the token as the environment
variable `APITORRENT_TOKEN`, and add this to a project's `.mcp.json` instead:

```json
{
  "mcpServers": {
    "apitorrent": {
      "type": "http",
      "url": "https://torrents.example.com/mcp",
      "headers": { "Authorization": "Bearer ${APITORRENT_TOKEN}" }
    }
  }
}
```

### Claude Desktop

Claude Desktop starts a program on your computer that connects to the server. That program is the
[`apitorrent` command](../README.md#from-the-command-line).

1. Install the command, and sign in. It asks for the token, which keeps the token out of your shell's history:

   ```sh
   apitorrent login https://torrents.example.com --name assistant --token
   ```

2. In Claude Desktop, go to Settings → Developer → Edit Config, and add:

   ```json
   {
     "mcpServers": {
       "apitorrent": {
         "command": "apitorrent",
         "args": ["mcp", "--server", "assistant"]
       }
     }
   }
   ```

   If `apitorrent` isn't in your `PATH`, give its full path as `command`.
3. Restart Claude Desktop.

If the internet can reach your server over HTTPS on port 443, you can also add it as a
[custom connector](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp),
which works in Claude on the web and on phones too. Custom connectors connect from Anthropic's servers, not
from your computer. Enter your `/mcp` address, choose **API key** as the way to sign in, and paste the token.

### VS Code

Set the token as the environment variable `APITORRENT_TOKEN`, and add this to `.mcp.json` in your workspace,
or to `~/.copilot/mcp-config.json` for all workspaces:

```json
{
  "mcpServers": {
    "apitorrent": {
      "type": "http",
      "url": "https://torrents.example.com/mcp",
      "headers": { "Authorization": "Bearer ${APITORRENT_TOKEN}" },
      "tools": ["*"]
    }
  }
}
```

### Others

- **Over HTTP**, a client needs the address and the header `Authorization: Bearer YOUR_TOKEN`. apitorrent
  supports version 2026-07-28 of the protocol, and earlier ones.
- **A client that starts a program** runs `apitorrent mcp`, after `apitorrent login`, as Claude Desktop does
  above.

## What it can do

| Tool | What it does | Who can use it |
| --- | --- | --- |
| `list_torrents` | Find torrents by name, state, label, tag, or tracker | Everyone |
| `get_torrent` | One torrent's overview, files, peers, or trackers | Everyone |
| `list_files` | List files from links, and Usenet downloads, with their status | Everyone |
| `server_status` | Speeds, connections, and free space | Everyone |
| `get_settings` | Read the main settings | Everyone |
| `get_log` | The server's log | Server admins |
| `search_torrents` | Search with the search plugins | Read and control |
| `add_torrent` | Add a torrent (magnet link, `.torrent` file, or search result), or download a file from a link or what an `.nzb` file lists | Read and control |
| `control_torrents` | Pause, resume, recheck, or announce | Read and control |
| `control_files` | Pause or resume files from links, and Usenet downloads | Read and control |
| `edit_torrents` | Change labels, tags, and speed limits | Read and control |
| `remove_torrents` | Remove torrents, with their files or without | Read and control |

"Read and control" means a token with that access, made by someone who can change torrents in the space.

An assistant never gets more rights than you have, and its token works only in the space it was made in. An
**AI assistant** token works only for MCP, so it can use the tools above and nothing else: it can't change
settings, users, or tokens.

## Staying in control

- **Removing takes two calls.** The first removes nothing, and gives the assistant a list of what would go and a
  code. The second needs that code. apitorrent tells the assistant to show you the list and wait for your
  approval in between, but can't check that it did. Files go to the trash by default.
- **Your assistant may ask before it uses a tool.** Each tool says whether it only reads, changes something, or
  removes something. The assistant's program can use that to decide when to ask you.
- **Torrent text can mislead an assistant.** Names, comments, and tracker messages are written by strangers, and
  could be meant to trick an assistant. apitorrent takes out hidden characters, and tells the assistant that
  such text is data and not an instruction. That helps, but no assistant is immune. If you only want answers,
  make a **Read only** token.
- **Your assistant's provider sees what it reads**, such as the names of your torrents. apitorrent leaves out
  passwords, API tokens, and the passkeys in tracker addresses.
- **The server's log has each call that adds, changes, or removes something**: which tool, and whose token.
