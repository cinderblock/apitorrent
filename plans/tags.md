# Several tags per torrent

Step 4 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/tags`.

## Goal

A torrent can have any number of tags, next to the one label it has today: in the database,
the API, the filter sidebar, bulk edit, rules, and the importers.

## How labels, groups, spaces, and rules work today

- A torrent has at most one **label**. It is qBittorrent's category: it *decides* things.
  - It picks the torrent's **group** (`GroupSettings.labels`; a label is in one group at
    most), and with it shared limits, seed limits, file order, and move when complete.
  - It picks the folder a new torrent goes to (a space's `folderRules`).
  - A space suggests one when a torrent matches it (`matchRules.defaultLabel`).
- Labels have no list of their own: one exists while a torrent has it.
- The same torrent in two **spaces** is two entries, each with its own label.
- A **rule** looks at release candidates, not at torrents: their title and metadata. It
  labels what it adds. A **channel** publishes what a rule keeps, or every torrent with a
  label.

## Decisions

- **Tags only describe.** They never pick a group, a folder, or a limit: those need one
  answer, and a torrent has many tags. The label stays the one that decides.
- **Existing data keeps its meaning.** Every label stays a label; nobody starts with tags.
- **Like labels otherwise**: per space, compared exactly (`HD` isn't `hd`), and a tag exists
  while a torrent has it. The qBittorrent layer keeps its own list of tags made in advance,
  as it does for categories.
- **A tag** is trimmed text of 1 to 100 characters, without commas or control characters; at
  most 100 per torrent. Commas separate tags in qBittorrent's API, in its files, and in the
  variable a program gets. Allowing them later is easy; taking them back wouldn't be.
- **Stored** as a JSON list in `torrents.tags` (NULL: none), like trackers and file paths.
  Nothing asks the database for torrents by tag. One migration, which only adds the column.
- **API**
  - `tags` on `TorrentSummary`, `TorrentSettings`, and `AddTorrentRequest`.
  - `PUT /torrents/{id}/tags` replaces them. `PATCH /torrents` takes
    `tags: { set?, add?, remove? }`, so many torrents can change without losing their others.
  - Changes to one torrent's tags run one at a time, so two clients adding tags at once both
    get theirs in.
- **Rules**
  - Action: `tags`, put on each torrent the rule adds, like its label.
  - Condition: `keepTagged`. An older release whose torrent has one of these tags isn't
    paused or given seed limits. It stays kept until the tag goes. The dry run says so.
  - A candidate has no tags of its own; a source that sends a `tags` list in its metadata
    can already be matched with a metadata condition.
  - A channel can publish every torrent with a tag. Subscribers don't see anyone's tags.
- **Importers**: what was one of one stays the label; the rest become tags.
  - qBittorrent: the category is the label, tags are tags.
  - Transmission, rTorrent, µTorrent, BitTorrent: the first (or primary) label is the label,
    as decided in [`client-imports.md`](client-imports.md), and the others are tags.
  - A comma in a tag becomes a space. `--no-tags`, and a switch in the wizard, leave them out.
- **Plugin API**: `torrents.add({ tags })` and `torrents.editTags(id, { set, add, remove })`,
  under the permissions that cover labels. This is what step 7 needs for `addTags`,
  `removeTags`, `setTags`, and `deleteTags`; it then moves the tags the qBittorrent layer
  keeps in its own storage (`torrent-tags:<id>`) onto the torrents.
- **Sidebar**: clicking a tag shows the torrents with it; Ctrl+click adds another, and then
  a torrent needs them all. Excluding works as for labels.
- A newer version or a pack that replaces a torrent gets its tags, as it gets its label.

## Steps

- [x] Core, database, API, plugin API
- [x] Rules and channels
- [x] Importers
- [x] Web: list, sidebar, menus, details, bulk edit, add dialog
- [x] Web: rules, channels, import wizard
- [x] Wording review by Gemini 4 Neon (2026-12-19). Not taken: "Undo" for the Keep button in
  bulk edit (the app says Keep everywhere), other words for "Left behind: …" in the import
  wizard (the labels row says the same), and a period on the error toast (the others have none).
- [x] Trial merges with `import-biglybt`, `import-one-click`, and `plugin-blocklists`
- [x] On master, CI green, deployed; step 4 ticked

## Findings

- None of the three unmerged branches has a database migration (checked 2026-12-19).
- `import-biglybt` puts all but the first tag in "more labels: …" (`set_labels` in
  `biglybt/mod.rs`). Once both are on master, that line should fill `ClientTorrent::tags`.
- Trial merges (2026-12-19), all three on top of this branch. Together they compile
  (`cargo check --all-targets`) and the plugin tests pass:
  - `import-biglybt`: merges without conflicts.
  - `import-one-click`: merges without conflicts, but 4 of its tests fail until the torrent
    fixture in `web/src/components/oneClick.test.ts` gets `tags: []` ("undefined is not an
    object (evaluating 'tag of t.tags')"). With that line, every web test passes.
  - `plugin-blocklists`: conflicts in `web/src/plugins/settingsSchema.ts` and
    `web/src/settings/blocklist.ts`, the same as without this branch.
- For step 7: `Core::edit_tags`, `PATCH /torrents` (`tags: {set, remove, add}`), and the
  plugin API's `add({tags})` and `editTags` are there. A tag exists while a torrent has it,
  so the empty tags qBittorrent's `createTags` makes need a place in the qBittorrent layer.
