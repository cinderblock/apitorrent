# UI translation

## Goal

Every word apitorrent shows a person can be translated: the web UI, the desktop app, what the server says, the bundled
plugins' texts, and the command line. Asked 2026-12-19; the server, the plugins, and the command line 2026-12-25.

## Decisions already made (don't re-ask)

- **Core layer, not a plugin** (approved 2026-12-19). Sign-in, enrollment and the desktop
  connection screens need text before any plugin is available, and a language is data, not
  code. The bundled plugins' own texts are step 6. The "language pack" plugin type is dropped (the user, 2026-12-25).
- **Lingui.** English stays in the source; messages are extracted to `.po` catalogs in
  `web/src/locales`, with ICU plurals. Catalogs compile in Vite, so nothing compiled is
  committed.
- **English is in the main bundle**; every other language is its own chunk.
- **Follows the browser's language**, with a stored override (`apitorrent.locale`). The
  override is per device, like the theme, because it applies before sign-in.
- **The server writes its messages in the reader's language** (2026-12-25; replaces "server errors translate by `code`").
  The request says which: `Accept-Language`, or `lang` for the WebSocket. Why not in the UI: a code covers many problems,
  the values are inside the sentence, a newer server would send messages that an older app can't translate, and the
  command line would need them all again. Without a language, as for scripts and the MCP server, it is English. The API's
  shape and its codes are unchanged.
- **The words of the system, a tracker, or another program stay as they are**, and the UI shows them smaller below the
  sentence (the user, 2026-12-25: "except for debug references").
- **The command line** speaks the terminal's language, or else the system's. `--json`, `apitorrent mcp`, and exit codes are
  the same in every language. clap has only English, so `help.rs` puts its help and its complaints in the reader's.
- **The language is active before the app's modules load.** `main.tsx` starts i18n, then imports
  `root.tsx`. So `t` works everywhere, label tables at module level included, and one way of
  marking text covers everything. The cost: changing the language reloads the page.

## Plan / steps

1. The layer, the sign-in page, the pseudo-language, the lint rule and the CI check. ✅
2. The rest of the UI: about 1,970 messages, with the lint rule on all of `src`. ✅
3. German, Spanish, French, Brazilian Portuguese, and Simplified Chinese, with the language choice in Settings →
   Appearance, on the sign-in page, and "Automatic" for the browser's. Numbers, dates, and sizes follow it. ✅
4. Russian and Arabic, with the interface mirrored in Arabic, and names in either direction safe in every language
   (asked 2026-12-24). ✅ Wording reviewed by Gemini 4 Neon and corrected the same day; no native speaker has read it yet.
5. What the server and the desktop app's own dialogs, menus, and notifications say: `crates/apitorrent-text`, about 1,630
   messages. ✅
6. The bundled plugins' names, descriptions, and settings, and what a plugin asks to be allowed to do. ✅
7. The command line: its help, its output, and its errors, about 290 texts more. ✅
8. What the bundled plugins say while they run, about 110 texts, through the plugin SDK so that anyone's plugin can do it,
   and a language for what Notifications sends (asked 2026-12-25). ✅ Reviewed by Gemini 4 Neon, one review a language.

## How to mark text

- JSX text: `<Trans>` from `@lingui/react/macro`. Any other string: `` t`…` `` from
  `@lingui/core/macro`, at module level too. Where `t` is already a torrent, import `t as tr`.
- Whole sentences, with links and values inside. Never join fragments; commas and spaces
  between parts belong in the message too.
- Name the values for translators: `` t`Ban ${{ address: ipOf(p) }}` ``, and
  `{ph({ address: ipOf(p) })}` inside `<Trans>`. A plain variable names itself.
- Plurals: `plural({ count: n }, { one: "# file", other: "# files" })`, the whole sentence in
  each form. It can sit inside `` t`…` ``. In `<Trans>` use `<Plural>`: a `plural()` there
  becomes a nameless `{0}`.
- Lists: `listAnd` and `listOr` (`web/src/i18n/list.ts`).
- Code must never read a message back: no `err.includes("storage roots")`, no comparing or
  lowercasing translated text. Decide on the data.
- Translate what you add or change, in the same commit: `bun run i18n:todo <tag>` lists it, `bun run i18n:fill` checks it
  and puts it in the catalog. [`docs/translating.md`](../docs/translating.md) has the steps, and `docs/glossaries/` the
  terms. `bun test` fails while a language lacks a message.
- One English word with two meanings needs a `context` for each: "Download" is an amount in one place and a button in
  another, and most languages have two words.
- Then `bun run i18n:extract`, `bun run lint`, and look at the page in `en-XA`. Lint doesn't
  see a single lowercase word (`unit="hours"`) or the text of an `Error`; in `en-XA` they stand
  out, unaccented.

## Findings / gotchas

- `@lingui/vite-plugin` has a built-in macro transform (`macroTransform: true`), so Babel
  isn't needed. `bun test` doesn't go through Vite: `web/test/lingui.ts` is its equivalent.
- Anything rendered in a test that uses `Trans` or `useLingui` needs an `I18nProvider`:
  `web/test/render.tsx` has a `renderToStaticMarkup` with one.
- A placeholder can't be named after an `Object.prototype` member: `{toLocaleString}` fails the
  extraction with `res[key].includes is not a function`.
- `eslint-plugin-lingui` runs under oxlint's JS plugin support. It declares TypeScript 5 or 6
  as a peer, and works with 7 installed because oxlint does the parsing.
- A merge conflict in a catalog: take either side, then run `bun run i18n:extract`. In a translated one, `i18n:todo` then
  shows what the other side had translated.
- `<Plural>` can't have a fragment as a form, only text or one element: wrap it in `<Trans>`.
- The number format isn't always the language's: `setFormatLocale` takes the browser's region (`de-CH`, `en-GB`) when its
  language is the one shown.
- Checked on 2026-12-21 with a headless Chromium: 36 views at 1280 px, and most of them at 390 px, in each language. A
  script compared what overflows with English. Column headings and states are the tight spots: keep them short.
- Right to left (`docs/translating.md`, "Right to left"): the direction of a cut-off name has to be on the element that
  cuts it (`dir="auto"`), with `text-align: match-parent`. With a `<bdi>` inside instead, an English name in the Arabic
  list loses its start, not its end.
- "1.5 GiB" turns into "GiB 1.5" in Arabic text: the space after a number takes the direction of the paragraph. So the
  functions in `format.ts` return amounts isolated (`ltr`).
- Arabic uses the digits 0 to 9 (`chooseFormat`): some variants would mix two kinds with ports and versions.
- Texts used in several places that Arabic or Russian would inflect differently, and that need a `context` each if a
  speaker finds them wrong: "# torrents" and "# trackers" (alone, and in a sentence), "Default", "none", and "# sets".
- For an Arabic speaker to decide: whether "و" before a Latin word takes a space, and "جارٍ" or "تجري" for work in
  progress. The review wanted changes to both; they were left as they are.
- A `›` turns around by itself in right-to-left text, in CSS `content` too. Mirroring it as well turns it back.
- A `Text` in the server is a template and its values until it is serialized. `Text::raw(e)`, `format!`, and `to_string()`
  of one of our own errors lose that: the reader gets English. An audit on 2026-12-25 corrected about 200 places.
  `Text::of(&e)` keeps it, also for an error type that only prints one.
- `text!` in code for some systems only: write `apitorrent_text::text!`. An import is unused on the others, and only CI
  lints for macOS.
- What is kept in the database or a file goes through `storing` (`apitorrent-text`), or it stays in the language of
  whoever happened to cause it. `ToSql` does it for a column.
- A bundled plugin whose texts change needs a new version: servers take each version once.
- Plugins' own messages while they run go through `text()` in the plugin SDK, and their translations travel in the
  manifest (`docs/translating.md`, "A plugin's texts"). The server attaches them to the stored text, so an error kept in
  the database outlives the plugin. Notifications go out in the language of the plugin's own setting, English by default.
- `apitorrentd`'s own messages (its log, and its command line) stay in English: the user's decision, 2026-12-25.
- Extraction reads `text()` only in files that import it from the SDK: other packages have a `text()` of their own.
- Merging a branch from before the conversion: keep the branch's change, mark its text, then let
  `bun run lint` and the extraction find what's left.

## Things not to do

- Don't translate "apitorrent", plugin ids, tracker messages or torrent names.
- Don't edit `en.po` or `en-XA.po` by hand: both are generated. In the others, only the translations are yours.
