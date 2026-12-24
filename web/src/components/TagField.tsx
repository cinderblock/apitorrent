import { t } from "@lingui/core/macro";
import { useId, useState, type Ref } from "react";

import { MAX_TAG_LENGTH, splitTags } from "../state/tags";
import { IconX } from "./Icons";
import "./tags.css";

/** What the chips are, when they aren't tags. */
type What = "label" | "tracker";

interface Props {
  what?: What;
  tags: readonly string[];
  /** Tags already in use, offered while typing. */
  suggestions?: readonly string[];
  onAdd: (tags: string[]) => void;
  onRemove: (tag: string) => void;
  inputRef?: Ref<HTMLInputElement>;
}

function words(what: What | undefined) {
  switch (what) {
    case "label":
      return { remove: (x: string) => t`Remove label: ${x}`, add: t`Add labels, separated by commas or Enter`, hint: t`Add a label` };
    case "tracker":
      return { remove: (x: string) => t`Remove tracker: ${x}`, add: t`Add tracker hosts, separated by commas or Enter`, hint: t`Add a tracker` };
    default:
      return { remove: (tag: string) => t`Remove tag: ${tag}`, add: t`Add tags, separated by commas or Enter`, hint: t`Add a tag` };
  }
}

/** Tags as chips, each with a button that takes it off, and a box to type more into. */
export function TagField({ what, tags, suggestions = [], onAdd, onRemove, inputRef }: Props) {
  const [text, setText] = useState("");
  const list = useId();
  const say = words(what);
  const add = (typed: string) => {
    const fresh = splitTags(typed).filter((tag) => !tags.includes(tag));
    setText("");
    if (fresh.length > 0) onAdd(fresh);
  };
  return (
    <span className="tag-field">
      {tags.map((tag) => (
        <span key={tag} className="tag-chip">
          <span className="tag-chip-name" dir="auto">{tag}</span>
          <button type="button" aria-label={say.remove(tag)} onClick={() => onRemove(tag)}>
            <IconX size={11} />
          </button>
        </span>
      ))}
      <input
        ref={inputRef}
        aria-label={say.add}
        list={list}
        value={text}
        maxLength={text.includes(",") ? undefined : MAX_TAG_LENGTH}
        placeholder={say.hint}
        onChange={(e) => {
          // A comma ends a tag, typed or pasted.
          if (e.target.value.includes(",")) add(e.target.value);
          else setText(e.target.value);
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Enter" && text.trim() !== "") {
            // Enter adds what was typed; with nothing typed it submits the form, as anywhere.
            e.preventDefault();
            add(text);
          } else if (e.key === "Backspace" && text === "" && tags.length > 0) {
            onRemove(tags[tags.length - 1]!);
          }
        }}
        onBlur={() => add(text)}
      />
      <datalist id={list}>
        {suggestions
          .filter((s) => !tags.includes(s))
          .map((s) => (
            <option key={s} value={s} />
          ))}
      </datalist>
    </span>
  );
}

/** Tags to read, not to change. */
export function TagList({ tags }: { tags: readonly string[] }) {
  return (
    <span className="tag-list">
      {tags.map((tag) => (
        <span key={tag} className="tag-chip">
          <span className="tag-chip-name" dir="auto">{tag}</span>
        </span>
      ))}
    </span>
  );
}
