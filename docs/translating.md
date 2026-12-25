# Translations

apitorrent's web interface and desktop app come in English, German, Spanish, French, Brazilian Portuguese, Russian,
Arabic, and Simplified Chinese, including what the server says when something fails, and the plugins that come with it. By
default, they match your browser's or device's language. To pick another, open **Settings → Appearance → Language**, or use
the language menu on the sign-in page. Each browser or app keeps its own choice.

The `apitorrent` command speaks them too: your terminal's language (`LC_ALL`, `LC_MESSAGES`, or `LANG`), or else your
system's. For English, run it with `LC_ALL=C`. Its `--json` output is the same in every language.

Notifications go out when nobody is looking, so they have a language of their own: **Message language**
in the settings of the `notifications` plugin.

What the system, a tracker, or another program said stays in its own words, in smaller type below the message.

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
  as it is, change the `msgstr` below it, and propose your changes. Two kinds of text are elsewhere: the server's messages
  and the `apitorrent` command's are in [`crates/apitorrent-text/locales`](../crates/apitorrent-text/locales), in the same format, and a plugin's name,
  description, settings, and messages are in its `locales` folder in [`plugins`](../plugins), as `"English": "translation"`.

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
changing any text of the interface, the server, or a plugin's manifest:

```sh
cd web
bun run i18n:extract               # put new messages in every catalog
bun run i18n:todo de > todo.json   # what German still needs, by message ID
bun run i18n:fill de done.json     # check { "<id>": "<translation>" } and put it in the catalog
```

Changing an English text makes it new in every language. Follow the glossaries. When one English word has two meanings,
give each its own `context` in the source, so that they can be translated separately.

### The server's messages

The server writes each message in the language of whoever asked: the one in the request's `Accept-Language`, which the UI
sends, or English without one, as for scripts. An error's `code` is the same in every language. In Rust, a text for people
is a `Text` from [`apitorrent-text`](../crates/apitorrent-text/src/lib.rs), written where it happens:

```rust
text!("can't read {path}", path; e)
text!("{count, plural, one {# file is} other {# files are}} missing", count = missing.len())
```

- Write whole sentences, and never build one from parts. Name the values for translators.
- What follows the `;` is the detail: the words of the system, a tracker, or another program. It isn't translated, and the
  UI shows it smaller, below the message.
- An error of ours has a `text()`, and `told!(TheError)` lets other texts use it. Turn one into a `Text` with
  `Text::from(e)`, an error of a library that wraps one with `Text::of(&e)`, and only someone else's words with
  `Text::raw(…)`. `format!` and `to_string()` give the English: fine for a log, lost for a reader.
- To keep a message, let the database take the `Text` itself, or put it in JSON inside `storing(|| …)`. Then it can be read
  in any language later.
- `{why}`, `{what}`, `{problem}`, `{advice}`, `{note}`, and `{remote}` hold another message, already translated. `{remote}`
  is what an import calls the other client's connection; in Arabic, its values are feminine.

### The command line

What `apitorrent` prints for people is written with `say!`, which takes what `text!` takes and gives a string. Its help is
in the `///` comments in [`args.rs`](../crates/apitorrent-cli/src/args.rs), where each paragraph is a text of its own;
`i18n:extract` finds both. Use `//` there for a comment that isn't help. `--json` and `apitorrent mcp` are for programs, and
stay in English. `y` and `yes` answer a question in every language, beside the letter in the translation of `[y/N]`.

### A plugin's texts

A plugin's translations are in `locales/<language>.json` beside its `manifest.json`: `{ "<the English>": "<the
translation>" }`, for its name, its description, the `title` and `description` of its settings, and the messages it writes while it runs.
`apitorrent-plugin-build` puts them in the bundle, and the server gives each reader theirs. A text without a translation
stays in English. For the plugins in this repository, the commands above write the files; give the plugin a
new version when its texts change, or servers that have it won't take them.

A message is a `text` from the plugin SDK, with its values, and with someone else's words as the detail:

```ts
import { text, TextError, textOf } from "@apitorrent/plugin-sdk";

throw new TextError(text("the feed answered {status}", { status }));
const problem = text("{n, plural, one {# file is} other {# files are}} missing", { n }, String(e));
```

- The English is a literal in double quotes, so that `i18n:extract` finds it.
- An error thrown this way, or returned with `Response.json` after `api.translate`, reaches each reader in their language.
  When the server keeps it, it can be read in another language later. As a string, a `Text` is English: right for a log.
- A route gets the reader's `language`, or `null` for a program that names none: `api.translate(problem, language)`.
- An event's handler gets `{ inLanguage }` as its second argument: `inLanguage("de")` is the same event with the server's
  messages in it, such as a torrent's error, in German.
- `textOf(e)` turns whatever was caught into a `Text`, and `rawText` is for words that aren't ours.
- In tests, `readTranslations` from `@apitorrent/plugin-sdk/build` reads the `locales` folder for `createTestHost`, and
  `host.translate(e, "de")` says what a German reader sees of an error.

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
