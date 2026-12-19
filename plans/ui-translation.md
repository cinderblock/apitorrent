# UI translation

## Goal

Every word the web UI (browser and desktop app) shows can be translated, and adding a
language takes one file. Asked 2026-12-19.

## Decisions already made (don't re-ask)

- **Core layer, not a plugin** (approved 2026-12-19). Sign-in, enrollment and the desktop
  connection screens need text before any plugin is available, and a language is data, not
  code. Plugins come in on top, in step 4.
- **Lingui.** English stays in the source; messages are extracted to `.po` catalogs in
  `web/src/locales`, with ICU plurals. Catalogs compile in Vite, so nothing compiled is
  committed.
- **English is in the main bundle**; every other language is its own chunk.
- **Follows the browser's language**, with a stored override (`apitorrent.locale`). The
  override is per device, like the theme, because it applies before sign-in.
- **Server errors translate by `code`**, only where the code says everything. Codes that
  cover several problems keep the server's English message until they get finer codes.
- **The language is active before the app's modules load.** `main.tsx` starts i18n, then imports
  `root.tsx`. So `t` works everywhere, label tables at module level included, and one way of
  marking text covers everything. The cost: changing the language reloads the page.

## Plan / steps

1. The layer, the sign-in page, the pseudo-language, the lint rule and the CI check. ✅
2. The rest of the UI: about 1,970 messages, with the lint rule on all of `src`. ✅
3. **Next.** Language choice in the UI, once there is a second language. It reloads the page. Numbers, dates and sizes in
   `format.ts` follow the same setting.
4. Plugins: translations of a plugin's own name, description and settings form in its
   manifest, then a data-only "language pack" plugin type.
5. Finer error codes where the server's messages still show through.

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
- A merge conflict in a catalog: take either side, then run `bun run i18n:extract`.
- Merging a branch from before the conversion: keep the branch's change, mark its text, then let
  `bun run lint` and the extraction find what's left.

## Things not to do

- Don't translate "apitorrent", plugin ids, tracker messages or torrent names.
- Don't edit `en.po` or `en-XA.po` by hand: both are generated.
