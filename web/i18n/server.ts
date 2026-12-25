// The texts of the server, the desktop app, and the command line: every `text!("…")` and `say!("…")`
// in the Rust source, and the command line's help, which is in the comments of its options. Their catalogs are in crates/apitorrent-text/locales, in the same format as the UI's.

import { Glob } from "bun";

import type { Catalog } from "./catalog";

const ROOT = `${import.meta.dir}/../..`;
const LOCALES = `${ROOT}/crates/apitorrent-text/locales`;

/** Their ids start with this; the UI's don't. */
export const SERVER = "server:";

const SOURCES = ["crates/*/src/**/*.rs", "apps/desktop/src-tauri/src/**/*.rs"];
const TESTS = /(?:^|\/)(?:tests|testing)(?:\.rs$|\/)|^crates\/apitorrent-text\/src\/(?!lib\.rs)/;

/** What a Rust string literal at `at` (its first quote) says, and where it ends. */
export function literal(source: string, at: number): { text: string; end: number } {
  let text = "";
  let i = at + 1;
  for (; source[i] !== '"'; i++) {
    if (i >= source.length) throw new Error("a string that doesn't end");
    if (source[i] !== "\\") {
      text += source[i];
      continue;
    }
    const c = source[++i]!;
    if (c === "\n") {
      // A line that goes on after its indentation.
      while (/\s/.test(source[i + 1]!)) i++;
    } else if (c === "u") {
      const end = source.indexOf("}", i);
      text += String.fromCodePoint(Number.parseInt(source.slice(i + 2, end), 16));
      i = end;
    } else {
      const simple: Record<string, string> = { n: "\n", t: "\t", '"': '"', "'": "'", "\\": "\\" };
      if (!(c in simple)) throw new Error(`the escape \\${c}`);
      text += simple[c];
    }
  }
  return { text, end: i + 1 };
}

/** Whether there is something to translate: more than placeholders and punctuation. */
export function hasWords(template: string): boolean {
  return /\p{L}/u.test(template.replace(/\{\w+\}/g, ""));
}

/** The templates in a Rust source file, without those of its tests. */
export function templates(source: string): string[] {
  const text = source
    .replaceAll("\r\n", "\n")
    .replace(/\n(?:pub(?:\([a-z]+\))? )?mod tests \{[\s\S]*/, "\n")
    .replace(/^\s*\/\/.*$/gm, "");
  return [...text.matchAll(/\b(?:text|say)!\s*[({]\s*(?=")/g)].map((m) => literal(text, m.index + m[0].length).text).filter(hasWords);
}

/** Where the command line's options are, with their help in `///` comments. */
const HELP = "crates/apitorrent-cli/src/args.rs";

/** The paragraphs of the command line's help, as clap makes them. */
export function helpParagraphs(source: string): string[] {
  const text = source.replaceAll("\r\n", "\n").replace(/\n#\[cfg\(test\)\][\s\S]*/, "\n");
  const comments = [...text.matchAll(/(?:^[ ]*\/\/\/.*\n)+/gm)].flatMap(m =>
    m[0]
      .split("\n")
      .map(line => line.replace(/^\s*\/\/\/ ?/, "").trim())
      .join("\n")
      .split(/\n{2,}/)
      .map(p => p.trim().replaceAll("\n", " ")),
  );
  const after = [...text.matchAll(/AFTER_HELP: &str = (?=")/g)].flatMap(m => literal(text, m.index + m[0].length).text.split("\n\n"));
  // A line to type is the same in every language.
  return [...comments, ...after].filter(p => p !== "" && !p.startsWith("  "));
}

/** Every text in the source, with the files it is in. */
export async function scan(): Promise<Map<string, string[]>> {
  const found = new Map<string, Set<string>>();
  for (const pattern of SOURCES) {
    for (const raw of new Glob(pattern).scanSync(ROOT)) {
      const file = raw.replaceAll("\\", "/");
      if (TESTS.test(file)) continue;
      const source = await Bun.file(`${ROOT}/${file}`).text();
      for (const t of [...templates(source), ...(file === HELP ? helpParagraphs(source) : [])]) {
        if (!found.has(t)) found.set(t, new Set());
        found.get(t)!.add(file);
      }
    }
  }
  const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  return new Map(
    [...found]
      .sort(([a], [b]) => order(a.toLowerCase(), b.toLowerCase()) || order(a, b))
      .map(([t, files]) => [t, [...files].sort()]),
  );
}

const quote = (s: string) => `"${s.replace(/["\\]/g, "\\$&").replaceAll("\n", "\\n").replaceAll("\t", "\\t")}"`;
const unquote = (s: string) => s.slice(1, -1).replace(/\\(.)/g, (_, c: string) => (c === "n" ? "\n" : c === "t" ? "\t" : c));

export function parse(po: string): Catalog {
  const catalog: Catalog = {};
  for (const block of po.replaceAll("\r\n", "\n").split(/\n{2,}/)) {
    const files: string[] = [];
    const said = { msgid: "", msgstr: "" };
    let into: keyof typeof said = "msgid";
    for (const line of block.split("\n")) {
      if (line.startsWith("#: ")) files.push(line.slice(3));
      const m = /^(?:(msgid|msgstr) )?(".*")$/.exec(line.trim());
      if (!m) continue;
      if (m[1]) into = m[1] as keyof typeof said;
      said[into] += unquote(m[2]!);
    }
    if (said.msgid) catalog[id(said.msgid)] = { message: said.msgid, translation: said.msgstr, files, comments: [] };
  }
  return catalog;
}

export function serialize(tag: string, catalog: Catalog): string {
  const blocks = Object.values(catalog).map((m) =>
    [...m.files.map((f) => `#: ${f}`), `msgid ${quote(m.message)}`, `msgstr ${quote(m.translation)}`].join("\n"),
  );
  return `${[`msgid ""\nmsgstr ""\n"Language: ${tag}\\n"`, ...blocks].join("\n\n")}\n`;
}

function id(message: string): string {
  return SERVER + new Bun.CryptoHasher("sha256").update(message).digest("base64url").slice(0, 8);
}

const path = (tag: string) => `${LOCALES}/${tag}.po`;

export async function readServerCatalog(tag: string): Promise<Catalog> {
  return parse(await Bun.file(path(tag)).text());
}

export async function writeServerCatalog(tag: string, catalog: Catalog): Promise<void> {
  await Bun.write(path(tag), serialize(tag, catalog));
}

/** Bring a language's catalog in line with the source, with the translations it has. */
export async function updateServerCatalog(tag: string, found: Map<string, string[]>): Promise<{ all: number; missing: number }> {
  const file = Bun.file(path(tag));
  const old = (await file.exists()) ? parse(await file.text()) : {};
  const next: Catalog = {};
  for (const [message, files] of found) {
    next[id(message)] = { message, files, comments: [], translation: old[id(message)]?.translation ?? "" };
  }
  await writeServerCatalog(tag, next);
  return { all: found.size, missing: Object.values(next).filter((m) => m.translation === "").length };
}
