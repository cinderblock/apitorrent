// Reads and checks the catalogs of the UI (src/locales) of the server (server.ts), and of the plugins (plugins.ts), for `bun run i18n:…` and the test that keeps the
// translations complete. Not part of the UI.

import { formatter } from "@lingui/format-po";
import { compileMessage, type CompiledMessage } from "@lingui/message-utils/compileMessage";

import { SOURCE_LOCALE } from "../src/i18n/languages";
import { PLUGIN, readPluginCatalog, writePluginCatalog } from "./plugins";
import { readServerCatalog, SERVER, writeServerCatalog } from "./server";

const po = formatter({ lineNumbers: false });

export interface Message {
  message: string;
  translation: string;
  /** Where the text is used. */
  files: string[];
  /** What the numbered placeholders stand for. */
  comments: string[];
  /** Which meaning of the English this is, where it has several. */
  context?: string;
}

/** By message id, the way Lingui names them. */
export type Catalog = Record<string, Message>;

type Parsed = Awaited<ReturnType<typeof po.parse>>;

function file(tag: string) {
  return Bun.file(new URL(`../src/locales/${tag}.po`, import.meta.url));
}

function context(tag: string) {
  return { locale: tag, sourceLocale: SOURCE_LOCALE, filename: `${tag}.po` };
}

async function parse(tag: string): Promise<Parsed> {
  return po.parse(await file(tag).text(), context(tag));
}

export async function readCatalog(tag: string): Promise<Catalog> {
  const ui = Object.fromEntries(
    Object.entries(await parse(tag)).map(([id, m]) => [
      id,
      { message: m.message ?? id, translation: m.translation ?? "", files: (m.origin ?? []).map(([f]) => f), comments: m.comments ?? [], context: m.context },
    ]),
  );
  return { ...ui, ...(await readServerCatalog(tag)), ...(await readPluginCatalog(tag)) };
}

/** Put translations in a language's catalog, by message id. */
export async function writeTranslations(tag: string, translations: Record<string, string>): Promise<void> {
  const catalog = await parse(tag);
  const server = await readServerCatalog(tag);
  const plugins = await readPluginCatalog(tag);
  for (const [id, translation] of Object.entries(translations)) {
    const entry = id.startsWith(SERVER) ? server[id] : id.startsWith(PLUGIN) ? plugins[id] : catalog[id];
    if (!entry) throw new Error(`${tag}: no message ${id}`);
    entry.translation = translation;
  }
  const existing = await file(tag).text();
  await Bun.write(file(tag), await po.serialize(catalog, { ...context(tag), existing }));
  await writeServerCatalog(tag, server);
  await writePluginCatalog(tag, plugins);
}

interface Shape {
  /** Placeholders; one inside a plural counts when every form has it. Sorted. */
  names: string[];
  /** `<0>`, `</0>`, `<1/>`, … sorted. */
  tags: string[];
  /** All of them, whichever form they're in. The forms of a plural number theirs differently. */
  allTags: Set<string>;
  /** The plural and select placeholders, each with its forms. */
  choices: Map<string, string[]>;
  problems: string[];
}

function nesting(text: string): string | null {
  const open: string[] = [];
  for (const [, close, name, single] of text.matchAll(/<(\/?)(\d+)(\/?)>/g)) {
    if (single) continue;
    if (!close) open.push(name!);
    else if (open.pop() !== name) return `</${name}> closes something else`;
  }
  return open.length ? `<${open.pop()}> isn't closed` : null;
}

/** Tags without their numbers. */
function kinds(tags: string[]): string {
  return tags.map(t => t.replace(/\d+/, "")).sort().join();
}

function shape(message: CompiledMessage): Shape {
  const s: Shape = { names: [], tags: [], allTags: new Set(), choices: new Map(), problems: [] };
  let text = "";
  for (const token of typeof message === "string" ? [message] : message) {
    if (typeof token === "string") {
      text += token;
      s.tags.push(...(token.match(/<\/?\d+\/?>/g) ?? []));
      continue;
    }
    const [name, kind, forms] = token;
    s.names.push(name);
    if (kind !== "plural" && kind !== "select" && kind !== "selectordinal") continue;
    const branches = Object.entries(forms as Record<string, CompiledMessage>).filter(([k]) => k !== "offset");
    s.choices.set(name, branches.map(([k]) => k));
    const shapes = branches.map(([k, m]) => [k, shape(m)] as const);
    const other = shapes.find(([k]) => k === "other")?.[1];
    if (!other) {
      s.problems.push(`{${name}} has no "other" form`);
      continue;
    }
    for (const [k, b] of shapes) {
      s.problems.push(...b.problems);
      for (const t of b.allTags) s.allTags.add(t);
      if (String(b.names) !== String(other.names) || kinds(b.tags) !== kinds(other.tags)) {
        s.problems.push(`the "${k}" form of {${name}} differs from "other" in its placeholders or tags`);
      }
    }
    s.names.push(...other.names);
    s.tags.push(...other.tags);
  }
  for (const t of s.tags) s.allTags.add(t);
  const nested = nesting(text);
  if (nested) s.problems.push(nested);
  s.names.sort();
  s.tags.sort();
  return s;
}

/** What is wrong with a translation; empty when nothing is. */
export function problems(tag: string, message: string, translation: string): string[] {
  if (translation.trim() === "") return ["not translated"];
  const a = shape(compileMessage(message));
  // One that can't be read comes back as plain text, without its placeholders.
  const b = shape(compileMessage(translation));
  const out = [...b.problems];
  if (String(a.names) !== String(b.names)) out.push(`placeholders: ${b.names.join(", ") || "none"} instead of ${a.names.join(", ") || "none"}`);
  if (kinds(a.tags) !== kinds(b.tags) || b.tags.some(t => !a.allTags.has(t))) out.push(`tags: ${b.tags.join(" ") || "none"} instead of ${a.tags.join(" ") || "none"}`);
  const needed = new Intl.PluralRules(tag).resolvedOptions().pluralCategories;
  for (const [name, forms] of b.choices) {
    const source = a.choices.get(name);
    if (!source) {
      out.push(`{${name}} isn't a plural in English`);
      continue;
    }
    const missing = (source.includes("one") ? needed : source).filter(f => !forms.includes(f));
    if (missing.length) out.push(`{${name}} has no form for ${missing.join(", ")}`);
  }
  if (/^\s/.test(message) !== /^\s/.test(translation) || /\s$/.test(message) !== /\s$/.test(translation)) {
    out.push("a space at the start or end that the English doesn't have, or the other way around");
  }
  return out;
}
