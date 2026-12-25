// Translating without editing the catalogs by hand (docs/translating.md):
//
//   bun run i18n:extract             put new texts in every catalog, the server's and the plugins' included
//   bun run i18n:todo fr             what isn't translated yet, as JSON on stdout
//   bun run i18n:fill fr new.json…   put `{ "<id>": "<translation>" }` files in the catalog

import { LANGUAGES, SOURCE_LOCALE } from "../src/i18n/languages";
import { problems, readCatalog, writeTranslations } from "./catalog";
import { readPluginCatalog, writePluginCatalog } from "./plugins";
import { scan, updateServerCatalog } from "./server";

const [command, tag, ...files] = process.argv.slice(2);
if (command === "extract-rest") {
  const found = await scan();
  for (const l of LANGUAGES.filter((l) => l.tag !== SOURCE_LOCALE)) {
    const { all, missing } = await updateServerCatalog(l.tag, found);
    console.log(`${l.tag}: ${all} texts of the server, ${missing} not translated`);
    await writePluginCatalog(l.tag, await readPluginCatalog(l.tag));
  }
  process.exit(0);
}
if ((command !== "todo" && command !== "fill") || !tag || (command === "fill" && files.length === 0)) {
  throw new Error("usage: i18n:todo <language>, or i18n:fill <language> <file>…");
}
const catalog = await readCatalog(tag);

if (command === "todo") {
  const todo = Object.entries(catalog)
    .filter(([, m]) => m.translation === "")
    .map(([id, m]) => [id, { message: m.message, files: m.files, context: m.context, ...(m.comments.length ? { comments: m.comments } : {}) }]);
  console.log(JSON.stringify(Object.fromEntries(todo), null, 2));
} else {
  const found: Record<string, string> = {};
  for (const f of files) Object.assign(found, await Bun.file(f).json());
  const wrong = Object.entries(found).flatMap(([id, translation]) => {
    const m = catalog[id];
    if (!m) return [`${id}: no such message`];
    return problems(tag, m.message, translation).map(p => `${id}: ${p}\n  ${JSON.stringify(m.message)}\n  ${JSON.stringify(translation)}`);
  });
  if (wrong.length) {
    console.error(wrong.join("\n"));
    console.error(`${wrong.length} problems, so nothing was written.`);
    process.exit(1);
  }
  await writeTranslations(tag, found);
  console.log(`${tag}: ${Object.keys(found).length} translations written.`);
}
