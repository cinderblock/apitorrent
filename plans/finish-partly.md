# Finish what is partly there

Step 18 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/partly`.

## Goal

Three rows of `docs/features.md` that say "partly" become a full "yes":

1. **Notifications**: the chat and push services that were missing.
2. **Cross-seed search**, built in.
3. **Phone apps**: tried on a phone, by the user.

## Decisions (made by the agent; the user can overrule)

### Notifications

- Telegram, Slack, Pushover, and Gotify, in the plugin that exists (1.2.0). It asks to be
  approved again, for `api.telegram.org` and `api.pushover.net`.
- Telegram and Slack get plain text, so a torrent's name can't format, link, or mention.
- **Web Push from the web UI isn't built.** Phones and computers get push through ntfy, Pushover,
  and Gotify, and the desktop app has its own notifications. What it would take is below.

### Cross-seed search

- **Built on what is there.** `search` plugins find candidates, and the content library
  (`library.rs`) finds and links their files. What is new is choosing what to search for,
  comparing, waiting between searches, and adding only what fits.
- **What is asked**: the title with its season and episode, or with its year; otherwise the name
  without the release group. Indexers want every word to match, and names differ between them.
- **What is downloaded**: only the `.torrent` files of results within 2% of the size whose title
  has every word asked for and no other resolution; at most 10 per torrent, 2 seconds apart. One
  that was compared isn't downloaded again.
- **What fits**: every file of the candidate matches one that is here, by its `pieces root` or by
  sampled pieces, and files too small for that by the pieces they share with their neighbours.
- **A match that fits is added stopped, checked in full, and started only if every piece is
  right.** Otherwise it stays stopped, and says so.
- **One that doesn't fit completely is only offered.** The person can add it, and the setting
  "Add these too" does it for all.
- **Files**: hard links, or clones where the drive has them; never a copy, except when a person
  adds one that needs it and the library may copy. The links go in a folder of their own,
  `cross-seeds/<indexer>` in the original's save folder, so nothing lands on a file that exists. The
  engine is copy-on-write on linked files, so a wrong piece can't change the original.
- **The added torrent** gets the tag `cross-seed` and no label: other programs look for their
  downloads by label. No skipped files, no top-folder change, no moving when complete, no
  unpacking: its files stay where they are.
- **Rate**: one torrent at a time, 60 seconds apart (30 at least). By itself: also at most 100
  searches a day on each indexer, and no repeat within 30 days. An indexer that failed rests for an
  hour, then longer each time. A search by hand isn't repeated within an hour.
- **Off by default.** By itself it goes through finished torrents, newest first, in every space
  that has indexers. Torrents it added aren't searched for.
- Only server admins change the setting. Anyone who can add torrents to a space can search for one
  of its torrents.

## Web Push: design and size (not built)

- A service worker in the web UI, a VAPID key pair on the server, a table of subscriptions per user
  and device, routes to add and remove one, and RFC 8291 encryption for each message. The plugin
  can't do it alone: subscriptions belong to users, and the service worker is the web UI's.
- It works only over HTTPS with a trusted certificate. On an iPhone, only after the site is added to
  the Home Screen.
- About as much work as one of the other parts of this step. Recommendation: leave it until
  someone asks, since ntfy does the same with less set-up.

## Steps

1. [x] Notifications: Telegram, Slack, Pushover, Gotify, tests, docs
2. [ ] Cross-seed: types, core, database, tests
3. [ ] Cross-seed: routes, OpenAPI
4. [ ] Cross-seed: menu, dialog, settings, translations
5. [ ] Cross-seed: docs, `features.json`
6. [ ] Phone apps: requests checked, instructions for the user
7. [ ] Gemini's review of new texts
8. [ ] Rebase, push, report to the coordinating thread

## Findings

- A stopped torrent is checked all the same, so "add stopped, check, then start" needs nothing new
  in the engine.
- The content library leaves files alone that are already at a target. If a cross-seed were put
  beside the original under the same name, it would take the original's files as its own and could
  download over them. Hence the folder of its own.
- A Torznab source's id is its place in the settings list, so what is remembered about an indexer
  goes by its name.

## Things not to do

- Never write to a real service or indexer from a test.
- Don't change the search plugin API without looking at `gaps/mcp` first.
