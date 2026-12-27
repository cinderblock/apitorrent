/**
 * What a plugin tells people, in their language.
 *
 * ```ts
 * throw new TextError(text("{host} answered {status}", { host, status: String(res.status) }));
 * return { message: api.translate(text("{n, plural, one {# feed} other {# feeds}}", { n }), language) };
 * ```
 *
 * A text is written in English, where it happens. Its translations are in the plugin's
 * `locales/<tag>.json`, by the English. As a string it is English, for logs.
 */

/** A text as JSON: how it travels, and how `api.kv` keeps it. */
export interface StoredText {
  /** The English, with `{name}` and `{n, plural, one {…} other {…}}`. Empty with only a detail. */
  text: string;
  values?: Record<string, string | number | StoredText>;
  /** The words of a server or another program, which aren't translated. They come last. */
  detail?: string | StoredText;
}

/**
 * What can go in a placeholder. A whole number can choose a plural. An error stands for what it
 * says.
 */
export type TextValue = string | number | Text | StoredText | Error;

function isStored(v: unknown): v is StoredText {
  return typeof v === "object" && v !== null && typeof (v as StoredText).text === "string";
}

function store(v: TextValue): string | number | StoredText {
  if (typeof v === "number") return Number.isSafeInteger(v) && v >= 0 ? v : String(v);
  if (typeof v === "string") return v;
  if (v instanceof Text) return v.toJSON();
  if (v instanceof Error) return textOf(v).toJSON();
  return v;
}

/** Something to tell a person: make one with `text()`. */
export class Text {
  readonly #stored: StoredText;

  constructor(stored: StoredText) {
    this.#stored = stored;
  }

  toJSON(): StoredText {
    return this.#stored;
  }

  /** In English. */
  toString(): string {
    return writeText(this.#stored);
  }

  /** The same with every value and detail passed through `change`, such as to hide a secret. */
  mapWords(change: (words: string) => string): Text {
    const word = <T extends string | number | StoredText>(v: T) =>
      (typeof v === "string" ? change(v) : isStored(v) ? all(v) : v) as T;
    const all = (t: StoredText): StoredText => ({
      text: t.text,
      ...(t.values && { values: Object.fromEntries(Object.entries(t.values).map(([k, v]) => [k, word(v)])) }),
      ...(t.detail !== undefined && { detail: word(t.detail) }),
    });
    return new Text(all(this.#stored));
  }
}

/**
 * A text for people. Give `english` as a string literal in double quotes: whatever collects the
 * texts to translate reads the source. `detail` is someone else's words, such as an error's.
 */
export function text(english: string, values: Record<string, TextValue> = {}, detail?: TextValue): Text {
  const stored: StoredText = { text: english };
  const entries = Object.entries(values);
  if (entries.length > 0) stored.values = Object.fromEntries(entries.map(([k, v]) => [k, store(v)]));
  if (detail !== undefined && detail !== "") {
    const words = store(detail);
    stored.detail = typeof words === "number" ? String(words) : words;
  }
  return new Text(stored);
}

/** Someone else's words, which aren't translated. */
export function rawText(words: string): Text {
  return new Text({ text: "", detail: words });
}

/** An error for people. Thrown from a route or a role, apitorrent tells it in their language. */
export class TextError extends Error {
  override name = "TextError";
  readonly text: Text;

  constructor(why: Text) {
    super(String(why));
    this.text = why;
  }
}

/** What an error says: its text if it has one, as apitorrent's own do, or else its message. */
export function textOf(e: unknown): Text {
  const own = (e as { text?: unknown } | null | undefined)?.text;
  if (own instanceof Text) return own;
  if (isStored(own)) return new Text(own);
  return rawText(e instanceof Error ? e.message : String(e));
}

/** The end of the block that opens at `at`, its `}` included. */
function blockEnd(s: string, at: number): number {
  let depth = 0;
  for (let i = at; i < s.length; i++) {
    if (s[i] === "{") depth++;
    else if (s[i] === "}" && --depth === 0) return i + 1;
  }
  return s.length;
}

function choose(forms: string, plural: Intl.PluralRules | null, n: number): string {
  const found = new Map<string, string>();
  for (let at = 0; ; ) {
    const open = forms.indexOf("{", at);
    if (open < 0) break;
    const end = blockEnd(forms, open);
    found.set(forms.slice(at, open).trim(), forms.slice(open + 1, end - 1));
    at = end;
  }
  const form = plural ? plural.select(n) : n === 1 ? "one" : "other";
  return found.get(`=${n}`) ?? found.get(form) ?? found.get("other") ?? "";
}

/**
 * Write a text, in English or as `translation` has it. For the English of logs, and for the test
 * harness: apitorrent itself writes what people read (`api.translate`).
 */
export function writeText(
  stored: StoredText,
  translation: (english: string) => string | undefined = () => undefined,
  plural: Intl.PluralRules | null = null,
): string {
  const details: string[] = [];
  const sentence = (t: StoredText): string => {
    const write = (template: string, count: number | null): string => {
      let out = "";
      for (let i = 0; i < template.length; i++) {
        const c = template[i]!;
        if (c === "#" && count !== null) out += count;
        else if (c !== "{") out += c;
        else {
          const end = blockEnd(template, i);
          const [, name, forms] = /^\s*(\w+)\s*(?:,\s*plural\s*,([\s\S]*))?$/.exec(template.slice(i + 1, end - 1)) ?? [];
          const value = t.values?.[name ?? ""];
          if (value === undefined) out += template.slice(i, end);
          else if (forms !== undefined) {
            const n = typeof value === "number" ? value : 0;
            out += write(choose(forms, plural, n), n);
          } else if (!isStored(value)) out += value;
          // Only someone's words: they belong in their place.
          else if (value.text === "" && typeof value.detail === "string") out += value.detail;
          else out += sentence(value);
          i = end - 1;
        }
      }
      return out;
    };
    let out = write((t.text && translation(t.text)) || t.text, null);
    if (typeof t.detail === "string") details.push(t.detail);
    else if (t.detail) out += `${t.detail.text && ": "}${sentence(t.detail)}`;
    return out;
  };
  const ours = sentence(stored);
  return [ours, details.join("; ")].filter(Boolean).join(": ");
}
