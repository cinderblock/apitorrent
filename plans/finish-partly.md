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

### Phone apps

- **The iPhone test uses [qRemote](https://apps.apple.com/us/app/qremote-for-qbittorrent/id6756276747)**, which is free
  in the App Store. qBitController and qBitControl aren't in the US App Store: they need AltStore or
  another way to sideload, which makes a long test. Neither changed since 1.3.0 was checked against its source.
- qRemote's source (`f3d35a1`, version 3.9.14) was read, and its calls are a third replay test. The plugin
  needed no change.

## iPhone test (for the user, one step at a time)

Needed: the address apitorrent has in Safari on the iPhone, with HTTPS. Each step waits for the answer
to the one before.

1. **On the iPhone, open apitorrent in Safari.** Under Plugins, "qBittorrent API" has to be enabled, at
   version 1.3.0. If it asks for approval, approve it. *Send back: the version it shows.*
2. **On the Account page, under API tokens, make a token** named `iPhone test` with full access, and copy
   it. *Send back: "copied". Not the token.*
3. **Install [qRemote for qBittorrent](https://apps.apple.com/us/app/qremote-for-qbittorrent/id6756276747)**, open
   it, and choose to add a server. Fill in the whole form:
   - Server Name: `apitorrent`
   - IP / Domain: the address from Safari without `https://`, then `/api/v1/plugins/qbittorrent-api`
   - Port: blank, or the number if the address has one (then leave it out of the line above)
   - Authentication Method: API Key, and paste the token
   - Use HTTPS: on

   Tap Test Connection, then Save. The note that a path was detected in the host is expected. *Send back:
   what Test Connection says.*
4. **Look at the list.** *Send back: whether it shows the same torrents as Safari, and a screenshot if
   anything looks wrong.*
5. **Open one torrent that is seeding.** Look at its files, trackers, and peers, then pause it and resume
   it. *Send back: anything empty, wrong, or with an error.*
6. **Clean up**: revoke the token `iPhone test` on the Account page, unless you keep the app.

If all of it works, the row "Phone apps" becomes "yes", and the README says which app was tried on an
iPhone. RSS, search, and qBittorrent's preferences are expected to stay empty or show an error there.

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
2. [x] Cross-seed: types, core, database, tests
3. [x] Cross-seed: routes, OpenAPI
4. [x] Cross-seed: menu, dialog, settings, translations
5. [x] Cross-seed: docs, `features.json`
6. [x] Phone apps: requests checked, instructions for the user
7. [x] Gemini's review of new texts
8. [x] Rebase, push, report to the coordinating thread
9. [x] The new screens in a headless browser: light and dark, 1280, 390, and 320 px, English and German

## Findings

- A stopped torrent is checked all the same, so "add stopped, check, then start" needs nothing new
  in the engine.
- The content library leaves files alone that are already at a target. If a cross-seed were put
  beside the original under the same name, it would take the original's files as its own and could
  download over them. Hence the folder of its own.
- A Torznab source's id is its place in the settings list, so what is remembered about an indexer
  goes by its name.

- Files being moved are in neither place for a moment. A result compared just then would be remembered
  as no match for 90 days, so nothing is compared while a move runs (`move_lock`).
- The engine gave `a.mkv` and `a.nfo` the same temporary name when each needed its own copy
  (`with_extension`), so pieces written at once could mix them up. Older than cross-seeding, but that
  meets it most. Each file has its own name now (`storage::beside`).
- `crates/apitorrentd/tests/notifications.rs` approves the notifications plugin by version, so it
  changes with the plugin's version.
- A peer that turns the engine away isn't tried again for 60 s (`RETRY_AFTER`): in a test, add the
  torrent first and start its peer after that.
- The setting that moves finished files also moves torrents that finished before it was turned on. A
  test that turns it on has to exempt the original.
- A match can have missing files and also fail to be added, or need a copy (when incomplete ones are
  added too). The text for those says what is missing as well.
- Gemini's review: 25 suggestions, nearly all taken, some reworded. Not taken as written: "hard-linked"
  (clones are used too), and dropping why there is a pause between searches.
- qRemote's switch for automatic torrent management gets an error: apitorrent has no such mode, and always
  says it is off.
- In the browser, with long names: the search status in the settings card and an indexer's error in the
  dialog went past the edge on phones. `.s-status` keeps to its card now, in every settings card.
- The dialog stayed stuck when its first request failed, and kept an old error after the server
  answered again. It asks again until it gets an answer now.
- `.s-card-body > :is(…)` in `settings.css` outranks two classes: a rule for one card needs three.
- A plugin's own texts (its description and settings) are English in every language: they come from its
  manifest, which has no translations.

## Things not to do

- Never write to a real service or indexer from a test.
- Don't change the search plugin API without looking at `gaps/mcp` first.
