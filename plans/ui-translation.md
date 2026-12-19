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
- **Start with the layer, the sign-in page and a pseudo-language**, then convert the rest in
  small commits. Real languages come after that.

## Plan / steps

1. The layer, the sign-in page, the pseudo-language, the lint rule and the CI check. ✅
2. **Next.** Convert the rest, a page or two per commit, adding each file to `web/.oxlintrc.json`.
   Pages with uncommitted work in other threads go last.
   - `auth/` (account, setup, enrollment, reauth, devices), `desktop/`
   - `settings/`, `users/`, `spaces/`, `rules/`, `plugins/`
   - `components/`, `state/` (column names), `App.tsx`, `format.ts`, `windowTitle.ts`
   - Then apply the lint rule to all of `src` instead of a list.
3. Language choice in the UI, once there is a second language. Numbers, dates and sizes in
   `format.ts` follow the same setting.
4. Plugins: translations of a plugin's own name, description and settings form in its
   manifest, then a data-only "language pack" plugin type.
5. Finer error codes where the server's messages still show through.

## How to convert a file

- JSX text: `<Trans>` from `@lingui/react/macro`. Attributes and other strings in a
  component: `` t`…` `` from `useLingui()`, same import. Outside components: `t` and
  `plural` from `@lingui/core/macro`, called inside a function, never at module level.
- Label tables at module level (`STATE_LABEL`): `` msg`…` `` values, read with `i18n._()`.
- Whole sentences, with links and values inside the `<Trans>`. Never join fragments.
- Plurals: `plural()` or `<Plural>`, with the whole sentence in each form.
- Then `bun run i18n:extract`, `bun run lint`, and look at the page in `en-XA`.

## Findings / gotchas

- `@lingui/vite-plugin` has a built-in macro transform (`macroTransform: true`), so Babel
  isn't needed. `bun test` doesn't go through Vite: `web/test/lingui.ts` is its equivalent.
- Anything rendered in a test that uses `Trans` or `useLingui` needs an `I18nProvider`.
- `eslint-plugin-lingui` runs under oxlint's JS plugin support. It declares TypeScript 5 or 6
  as a peer, and works with 7 installed because oxlint does the parsing.
- A merge conflict in a catalog: take either side, then run `bun run i18n:extract`.

## Things not to do

- Don't translate "apitorrent", plugin ids, tracker messages or torrent names.
- Don't edit `en.po` or `en-XA.po` by hand: both are generated.
