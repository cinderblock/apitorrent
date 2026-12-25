// The texts of the bundled plugins: what their manifests call them, say about them, and call their
// settings, and every `text("…")` in their source. The translations are in plugins/<plugin>/locales/<tag>.json, by the English text; the
// plugin's build puts them in the bundle, and the server gives each reader theirs.

import { Glob } from "bun";
import { mkdir } from "node:fs/promises";

import type { Catalog } from "./catalog";
import { hasWords, literal } from "./server";

const PLUGINS = `${import.meta.dir}/../../plugins`;

/** Their ids start with this. */
export const PLUGIN = "plugin:";

interface Schema {
  title?: string;
  description?: string;
  items?: Schema;
  properties?: Record<string, Schema>;
}

export interface Manifest {
  name: string;
  description?: string;
  settings?: Schema;
}

function schemaTexts(s: Schema): string[] {
  return [
    ...[s.title, s.description].filter(t => typeof t === "string"),
    ...(s.items ? schemaTexts(s.items) : []),
    ...Object.values(s.properties ?? {}).flatMap(schemaTexts),
  ];
}

/** The texts the server translates (`PluginManifest::localized`), once each. */
export function manifestTexts(m: Manifest): string[] {
  return [...new Set([m.name, m.description ?? "", ...(m.settings ? schemaTexts(m.settings) : [])].filter(t => t !== ""))];
}

/** The texts in a plugin's source: only where `text` is the SDK's. */
export function sourceTexts(source: string): string[] {
  const code = source.replaceAll("\r\n", "\n");
  const imported = /import\s*\{[^}]*\btext\b[^}]*\}\s*from "@apitorrent\/plugin-sdk"/.test(code);
  if (!imported) return [];
  const live = code.replace(/^\s*(?:\/\/|\/?\*).*$/gm, "");
  const calls = [...live.matchAll(/(?<![.\w])text\(\s*(?=(.))/g)].map((m) => {
    if (m[1] !== '"') throw new Error(`text() needs a string in double quotes: ${live.slice(m.index, m.index + 60)}`);
    return literal(live, m.index + m[0].length).text;
  });
  return calls.filter(hasWords);
}

/** All of a plugin's texts, with the files they are in. */
async function textsOf(plugin: string): Promise<Map<string, string[]>> {
  const found = new Map<string, string[]>();
  const add = (texts: string[], file: string) => {
    for (const t of new Set(texts)) found.set(t, [...(found.get(t) ?? []), `plugins/${plugin}/${file}`]);
  };
  add(manifestTexts(await Bun.file(`${PLUGINS}/${plugin}/manifest.json`).json()), "manifest.json");
  for (const file of [...new Glob("src/**/*.ts").scanSync(`${PLUGINS}/${plugin}`)].map(f => f.replaceAll("\\", "/")).sort()) {
    add(sourceTexts(await Bun.file(`${PLUGINS}/${plugin}/${file}`).text()), file);
  }
  return found;
}

const plugins = () => [...new Glob("*/manifest.json").scanSync(PLUGINS)].map(f => f.split(/[\\/]/)[0]!).sort();

const path = (plugin: string, tag: string) => `${PLUGINS}/${plugin}/locales/${tag}.json`;

function id(plugin: string, message: string): string {
  return `${PLUGIN}${plugin}:${new Bun.CryptoHasher("sha256").update(message).digest("base64url").slice(0, 8)}`;
}

export async function readPluginCatalog(tag: string): Promise<Catalog> {
  const catalog: Catalog = {};
  for (const plugin of plugins()) {
    const said = Bun.file(path(plugin, tag));
    const translations: Record<string, string> = (await said.exists()) ? await said.json() : {};
    for (const [message, files] of await textsOf(plugin)) {
      catalog[id(plugin, message)] = { message, translation: translations[message] ?? "", files, comments: [] };
    }
  }
  return catalog;
}

/** Write a language's files. What the plugins no longer say goes. */
export async function writePluginCatalog(tag: string, catalog: Catalog): Promise<void> {
  for (const plugin of plugins()) {
    const said = Object.entries(catalog)
      .filter(([key, m]) => key.startsWith(`${PLUGIN}${plugin}:`) && m.translation !== "")
      .map(([, m]) => [m.message, m.translation]);
    await mkdir(`${PLUGINS}/${plugin}/locales`, { recursive: true });
    await Bun.write(path(plugin, tag), `${JSON.stringify(Object.fromEntries(said), null, 2)}\n`);
  }
}
