// Which way text runs: the interface's own, and that of the names, paths, and addresses in it.
//
// - Elements: `dir="auto"` on one that shows a name, which then runs the way the name reads.
//   `dir="ltr"` for a path, an address, or a hash (`<code>` has it from styles.css).
// - Text: values in a translated message are isolated by `isolateValues`. Text put together
//   without a message (`names.join(", ")`) needs `isolate` on each name.
// - Layout: CSS says start and end, never left and right. For a transform, a shadow, or a
//   gradient, multiply by `var(--dir)`, which is -1 from right to left.

import type { I18n, Messages } from "@lingui/core";

import { LANGUAGES } from "./languages";

const LRI = "\u2066";
const FSI = "\u2068";
const PDI = "\u2069";
/** Hebrew, Arabic, Syriac, Thaana, N'Ko, …, and the Arabic presentation forms. */
const RTL_LETTER = /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc\u{10800}-\u{10fff}\u{1e800}-\u{1efff}]/u;
/** `/srv/…`, `C:\…`, `\\server\…`, `https://…`: read from the left, whatever the folders are called. */
const PATH = /^(?:\/|[a-z]:[\\/]|\\\\|[a-z][a-z0-9+.-]*:\/\/)/i;

let rtl = false;

export function isRtlLanguage(tag: string): boolean {
  return LANGUAGES.find((l) => l.tag === tag)?.rtl === true;
}

/** Set once, before the app loads (see start.ts). */
export function setRtl(value: boolean): void {
  rtl = value;
}

/** Whether the interface runs from right to left. */
export function isRtl(): boolean {
  return rtl;
}

/**
 * `text` marked so that it doesn't reorder what's around it, nor the other way around: next to
 * a Hebrew name, " (3)" would jump to its other side. Unchanged where nothing could go wrong.
 */
export function isolate(text: string): string {
  if (text === "" || text.startsWith(FSI) || text.startsWith(LRI) || (!rtl && !RTL_LETTER.test(text))) return text;
  return `${PATH.test(text) ? LRI : FSI}${text}${PDI}`;
}

/** An amount with its unit, such as `1.5 GiB`, kept in that order in a right-to-left interface. */
export function ltr(text: string): string {
  return rtl && text !== "" && !RTL_LETTER.test(text) ? `${LRI}${text}${PDI}` : text;
}

/** The arrow for "to" or "then", between two things: it points the way one reads. */
export function forwardArrow(): string {
  return rtl ? "←" : "→";
}

export function backArrow(): string {
  return rtl ? "→" : "←";
}

/** Latin words and symbols with nothing but single spaces between them, as in `apitorrentd --version`. */
const LATIN_RUN = /[!-;=?-~\u00a0-\u024f…]+(?: [!-;=?-~\u00a0-\u024f…]+)*/g;

/** `.torrent`, `--flag`, `/srv/media`, `1-5`, and the like, which would come apart in Arabic text. */
function isolateLatin(text: string): string {
  return text
    .split(/(<\/?\d+\/?>)/)
    .map((part, i) => (i % 2 === 1 ? part : part.replace(LATIN_RUN, isolateRun)))
    .join("");
}

function isolateRun(run: string): string {
  // Punctuation around it belongs to the sentence, except the colon of a drive (`C:`).
  const start = /^(?:[.,:;!?…"'»”)\]]* )*["'«“([]*/.exec(run)![0].length;
  let end = run.length;
  while (end > start && /[ .,:;!?…"'«»“”()[\]]/.test(run[end - 1]!)) {
    const inside = run.slice(start, end);
    if (/(?:^| )[A-Z]:$/.test(inside) || (inside.endsWith(")") && inside.includes("("))) break;
    end--;
  }
  const inside = run.slice(start, end);
  const plain = !/[a-z\d]/i.test(inside) || /^[a-z\d]+(?: [a-z\d]+)*$/i.test(inside);
  return plain ? run : `${run.slice(0, start)}${LRI}${inside}${PDI}${run.slice(end)}`;
}

type Compiled = Messages[string];

function isolateMessage(message: Compiled): Compiled {
  if (typeof message === "string") return isolateLatin(message);
  return message.map((token) => {
    if (typeof token === "string") return isolateLatin(token);
    const [name, type, options] = token;
    if (!options || typeof options === "string" || (type !== "plural" && type !== "select" && type !== "selectordinal")) return token;
    return [name, type, Object.fromEntries(Object.entries(options).map(([k, v]) => [k, typeof v === "string" || Array.isArray(v) ? isolateMessage(v as Compiled) : v]))];
  }) as Compiled;
}

/** Whether a message is only Latin text and values, such as `{size}/s`. */
function isLatin(message: Compiled): message is Exclude<Compiled, string> {
  if (typeof message === "string" || !message.every((token) => typeof token === "string" || token.length === 1)) return false;
  const texts = message.filter((token) => typeof token === "string").join("");
  return /[a-z]/i.test(texts) && !RTL_LETTER.test(texts) && !texts.includes("<");
}

/** A right-to-left catalog with its technical terms isolated, so that translators needn't type marks. */
export function isolateTerms(messages: Messages): Messages {
  return Object.fromEntries(Object.entries(messages).map(([id, message]) => [id, isLatin(message) ? ([LRI, ...message, PDI] as Compiled) : isolateMessage(message)]));
}

type Values = Record<string, unknown>;

function isolated(values: Values | undefined): Values | undefined {
  if (!values) return values;
  return Object.fromEntries(Object.entries(values).map(([k, v]) => [k, typeof v === "string" ? isolate(v) : v]));
}

/** From here on, every message isolates the texts put in it. */
export function isolateValues(i18n: I18n): void {
  const translate = i18n._.bind(i18n) as (id: unknown, values?: Values, options?: unknown) => string;
  const isolating = (id: string | { values?: Values }, values?: Values, options?: unknown) =>
    typeof id === "string" ? translate(id, isolated(values), options) : translate({ ...id, values: isolated(id.values ?? values) }, undefined, options);
  i18n._ = i18n.t = isolating as I18n["_"];
}
