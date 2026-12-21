# Torrent search, and unpacking archives

Step 15 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/plugins`.

## Goal

1. **Search**: ask the person's own Torznab endpoints all at once from the add dialog, see results
   as they arrive, and add one or several with the normal options.
2. **Unpack**: when a torrent finishes, unpack its RAR, ZIP, and 7z archives. The originals stay,
   so seeding goes on.

## Decisions (made by the agent; the user can overrule)

### Search

- A new plugin role, `search`, approved like the others. The plugin names its sources and answers a
  query for one of them; the core asks each on its own, so a slow or broken one holds up nothing.
- `plugins/torznab` is the first one. It ships without endpoints and names no site. Each space has
  its own endpoints and keys.
- A new capability, `localNetworkFromSettings`: like `networkFromSettings`, but the hosts named
  there may be on the local network, by name or address. Exactly the scheme, host, and port that was
  entered, checked again at every redirect. Only server admins can change the settings of a plugin
  that has it, also in a space: anyone else could use it to reach the server's network.
- API keys are secrets in a list of endpoints, so `writeOnly` now also works in the objects of a
  top-level list. A saved one is shown as a handle that says nothing about it; sending the handle
  back keeps the secret, wherever the entry is in the list by then.
- Links and magnets of results never reach the browser. A result has an id; adding or inspecting
  `{ kind: "search", search, result }` makes the server fetch it: from an endpoint with the
  plugin's grants, and from anywhere else as an add from a URL does (public addresses only).
- Results are merged when they have the same info hash, the same page on the indexer's site, or the
  same name and size on one indexer. Same name and size on two indexers isn't enough: those are
  often two torrents, and which one is added matters to the person.
- Searches live in memory for an hour, each in its space.
- Searching takes the right to add torrents.
- It is in the add dialog, not a page of its own.

### Unpacking

- A core feature with a setting, not a plugin: plugins can't read files, and progress, the trash,
  the free-space floor, and the leftover finder are the core's.
- RAR: the `rars` crate (Apache-2.0, pure Rust, maintained, reads volumes and passwords), built
  without its writer. The UnRAR library isn't open source, and an external program would have to be
  installed and would read strangers' archives in C. 7z: `sevenz-rust2` (Apache-2.0). ZIP: `zip`,
  which is here already.
- Three levels, as for moving completed files: the torrent's own setting, its label group's, the
  server's. Turning it on doesn't sweep torrents that finished before; "Unpack now" does one.
- A new folder per archive, always. That way an archive can go to a temporary folder and get its
  name in one step, and nothing is ever mixed with files that were there.
- Next to the archive, or `<chosen folder>/<the archive's path in the torrent>`.
- Removing a torrent with its files takes the unpacked files along (to the trash or for good), if
  they are unchanged and no other torrent has them. Keeping the files keeps these too.
- Files that were there already, from before, never become the torrent's.
- Archives in archives stay packed.
- A torrent's password for "Unpack now" is held in memory only.
- The minimum Rust version goes from 1.90 to 1.93, which `sevenz-rust2` needs.

## Steps

1. [x] Search: grants, secrets in lists, role, host, core, API
2. [x] Search: the Torznab plugin
3. [x] Search: the add dialog
4. [x] Unpack: core
5. [x] Unpack: settings, API, web
6. [x] Gemini review of new text; step 15 ticked

## Findings

- Request errors already leave URLs out (`RequestError`), but `fetch` still put the whole URL in the
  error for an invalid one and for a refused redirect, and the plugin's log had the URL of each
  file fetched for a rule. All three could hold a key, and now name the origin at most. An error
  thrown in a plugin's route also reached its caller as it was, and now loses the plugin's secrets.

- RAR 5 says that a password is wrong when the archive is opened, RAR 4 only when a file is read.
- On Windows a virus scanner can hold a file that was just written, so giving the finished folder
  its name is tried for a few seconds.

## Things not to do

- No list of indexers, no scrapers, no site named anywhere.
- Never run anything from an archive.
- No test against a real indexer or a real torrent.
