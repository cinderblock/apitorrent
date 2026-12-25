# Translations

apitorrent's web interface and desktop app come in English, German, Spanish, French, Brazilian Portuguese, Russian,
Arabic, and Simplified Chinese. By default, they match your browser's or device's language. To pick another, open
**Settings → Appearance → Language**, or use the language menu on the sign-in page. Each browser or app keeps its own
choice.

**The translations are machine-made.** If you speak the language, you will likely spot awkward wording, and every
correction is welcome.

## Send a correction

- **Without touching code:** [open an issue](https://github.com/cinderblock/apitorrent/issues/new?title=Translation%3A%20&body=Language%3A%0AWhat%20it%20says%3A%0AWhat%20it%20should%20say%3A%0AWhere%20you%20saw%20it%3A%0A)
  with the language, what the text says now, what it should say, and where you saw it.
- **As a pull request:** open your language's file: [German](../web/src/locales/de.po),
  [Spanish](../web/src/locales/es.po), [French](../web/src/locales/fr.po),
  [Brazilian Portuguese](../web/src/locales/pt-BR.po), [Russian](../web/src/locales/ru.po),
  [Arabic](../web/src/locales/ar.po), or [Simplified Chinese](../web/src/locales/zh-Hans.po). Click the
  pencil icon on GitHub to edit it in your browser, or use a program such as Poedit. Leave each `msgid` (the English text)
  as it is, change the `msgstr` below it, and propose your changes.

If the same term is wrong everywhere, such as the word for "seed", mention it once in an issue and name it. Shared terms
are in each language's [glossary](#glossaries), and we update every use together.

## Editing rules

- Keep placeholders such as `{name}` and tags such as `<0>…</0>`. You can move them within the sentence.
- Keep every plural form your language uses. In `{count, plural, one {# file} other {# files}}`, leave `plural`, `one`,
  `other`, and `#` as they are, and translate only the words around `#`.
- Leave names untranslated: apitorrent, other clients' names, plugin IDs, and protocol names such as DHT, PEX, and UPnP.
- Use a curly apostrophe (`’`) instead of a straight one (`'`), which can break placeholders such as `{name}`.

## Glossaries

Each language has a glossary, so that torrent terms stay the same across the interface. They follow what people already
know from other torrent clients in that language: [German](glossaries/de.md), [Spanish](glossaries/es.md),
[French](glossaries/fr.md), [Brazilian Portuguese](glossaries/pt-BR.md), [Russian](glossaries/ru.md),
[Arabic](glossaries/ar.md), and [Simplified Chinese](glossaries/zh-Hans.md).

## For developers

A test (`bun test` in `web/`) fails when a language misses a message, a placeholder, a tag, or a plural form. After
changing the interface's text:

```sh
cd web
bun run i18n:extract               # put new messages in every catalog
bun run i18n:todo de > todo.json   # what German still needs, by message ID
bun run i18n:fill de done.json     # check { "<id>": "<translation>" } and put it in the catalog
```

Changing an English text makes it new in every language. Follow the glossaries. When one English word has two meanings,
give each its own `context` in the source, so that they can be translated separately.

### Right to left

In Arabic the whole interface is mirrored, and in every language a name in Arabic or Hebrew runs its own way without
reordering the text around it. To keep that working ([`web/src/i18n/direction.ts`](../web/src/i18n/direction.ts)):

- In CSS, say `start` and `end`, not `left` and `right`: `margin-inline-start`, `inset-inline-end`, `text-align: end`.
  Multiply a sideways `translateX`, shadow, or gradient angle by `var(--dir)`, which is 1 from left to right and -1 from
  right to left. A `›` in text or in `content` turns around by itself.
- Give an element that shows a name `dir="auto"`, or put the name in `<bdi>` when other text is beside it. Paths,
  addresses, and hashes get `dir="ltr"`; `<code>` has it already.
- Values in a translated message are taken care of, and so are terms such as `.torrent`, `--flag`, and `/srv/media` in an
  Arabic one: translators type no direction marks. In text put together without a translated message, such as
  `names.join(", ")`, use `isolate(name)` for each name and `ltr(text)` for an amount with its unit.
- Use `forwardArrow()` and `backArrow()` for arrows between things, and the `mirrored` class for an icon that points the way
  one reads: a chevron, or the arrow of a link that leads elsewhere. Play, fast-forward, and refresh stay as they are.
  An inline `<span>` can't be mirrored: make it `inline-block`.
- Charts and the piece map run from left to right in every language.

Then look at the page in Arabic. A test (`bun test`) fails on `left` and `right` in a stylesheet, unless the line says
`/* physical */`.

To add a language, add it to [`web/src/i18n/languages.ts`](../web/src/i18n/languages.ts), write its glossary, and run
`i18n:extract` and `i18n:fill`. [plans/ui-translation.md](../plans/ui-translation.md) says how to mark text in the source.
