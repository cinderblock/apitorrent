import { plural } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

import { withTags } from "../state/tags";
import { TagField } from "./TagField";

interface Props {
  count: number;
  suggestions: readonly string[];
  onAdd: (tags: string[]) => void;
  onClose: () => void;
}

/** A small dialog that adds tags to one or more torrents; the tags they have stay. */
export function QuickTagsDialog({ count, suggestions, onAdd, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [tags, setTags] = useState<string[]>([]);

  useEffect(() => {
    dialog.current?.showModal();
    input.current?.focus();
  }, []);

  const what = plural(count, { one: "# torrent", other: "# torrents" });

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="quick-tags-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (tags.length > 0) onAdd(tags);
          onClose();
        }}
      >
        <h2 id="quick-tags-title"><Trans>Add tags to {what}</Trans></h2>
        <div className="field">
          <span><Trans>Enter or a comma ends a tag. The tags they have already stay.</Trans></span>
          <TagField
            inputRef={input}
            tags={tags}
            suggestions={suggestions}
            onAdd={(more) => setTags((now) => withTags(now, more))}
            onRemove={(tag) => setTags((now) => now.filter((t) => t !== tag))}
          />
        </div>
        <div className="actions">
          <button type="button" onClick={onClose}>
            <Trans>Cancel</Trans>
          </button>
          <button type="submit" className="primary">
            <Trans>Add tags</Trans>
          </button>
        </div>
      </form>
    </dialog>
  );
}
