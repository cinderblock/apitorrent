# Plugin-supplied blocklists

## Goal

Let a plugin supply an IP blocklist, in force beside the one from the settings. The setting
itself (file or URL, gzip and zip, refresh) was step 1 of [`feature-gaps.md`](feature-gaps.md);
this is step 9.

## Environment

- Branch `plugin-blocklists`, worktree `~/.t3/worktrees/apitorrent/blocklist-settings`,
  rebased onto master (`a611ab58`) on 2026-12-20.

## Decisions

- Capability `blocklist:write`; `api.blocklist.set(text or bytes)` and `clear()`. Bytes may be
  plain, gzipped, or zipped, so a plugin can pass a download on as it is.
- One list per plugin (`BlocklistSource::Plugin(id)`). Lists never replace each other.
- A `spaceAware` plugin can't have the capability: a space's admin sets up such a plugin, but a
  blocklist applies to every space.
- The list is cached in `<data dir>/blocklist-<id>.cache` and in force before the first torrent
  starts. A plugin that fails keeps its list. Disabling or uninstalling it, or approving a
  version without the capability, drops it. So does `--no-plugins`.
- A list without a readable address is refused, and the last one stays.

## Progress

- [x] Engine, core, plugin API, host, SDK and its test harness, settings card, docs
- [x] Checks on Linux: lint, all Rust tests, SDK, plugins, web
- [x] Gemini review of the UI text and docs, applied (2026-12-20)
- [x] Rebased onto master, fitted to its plugin permissions, wording, and translations
- [x] On master (`938b4361`), CI green on Linux, Windows, and macOS (2026-12-20)

## Findings

- `rbuild … | tail` hides a failure: the pipe's exit code is `tail`'s. Use `set -o pipefail`.
- The host says who may have a list (`AppApi::keep_blocklists`) before it starts any plugin. A
  `set` still under way when its plugin is disabled is settled under the same lock, so it
  can't bring the list back.
