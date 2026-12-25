// What the server says went wrong. It writes the sentence in the reader's language (it hears
// which from `Accept-Language`) and puts an invisible mark before the detail: the words of the
// system, a tracker, or another program, which stay as they are.

import type { TransRenderProps } from "@lingui/react";
import type { ReactNode } from "react";

/** `DETAIL` in `crates/apitorrent-text`: U+2063, "invisible separator". */
const DETAIL = "\u2063";

/** The sentence, and the detail after it if there is one. */
export function splitDetail(text: string): { sentence: string; detail: string | null } {
  const at = text.indexOf(DETAIL);
  if (at < 0) return { sentence: text, detail: null };
  let sentence = text.slice(0, at).replace(/\s*[:：]\s*$/, "");
  let detail = text.slice(at + 1).replaceAll(DETAIL, "");
  // A value in a message is isolated as a whole (see direction.ts): close and open what the cut
  // left open and closed.
  const open = count(sentence, /[\u2066-\u2068]/g) - count(sentence, /\u2069/g);
  if (open > 0) {
    sentence += "\u2069".repeat(open);
    for (let i = 0; i < open; i++) detail = detail.replace(/\u2069(?!.*\u2069)/s, "");
  }
  return { sentence, detail: detail.trim() === "" ? null : detail };
}

function count(text: string, what: RegExp): number {
  return text.match(what)?.length ?? 0;
}

/** Text with what the server says in it: the detail, if it has one, smaller and on its own line. */
export function said(text: ReactNode): ReactNode {
  if (typeof text !== "string" || !text.includes(DETAIL)) return text;
  const { sentence, detail } = splitDetail(text);
  return (
    <>
      {sentence}
      {detail !== null && (
        <small className="said-detail" dir="auto">
          {detail}
        </small>
      )}
    </>
  );
}

/** How `<Trans>` shows a message: with the detail in it set apart, as {@link said} does. */
export function SaidMessage({ translation }: TransRenderProps): ReactNode {
  if (typeof translation === "string") return said(translation);
  if (Array.isArray(translation)) return translation.map((part, i) => (typeof part === "string" && part.includes(DETAIL) ? <span key={`said-${i}`}>{said(part)}</span> : part));
  return translation;
}
