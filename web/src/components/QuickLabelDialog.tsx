import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

interface Props {
  count: number;
  initialLabel?: string;
  suggestions: readonly string[];
  onApply: (label: string | null) => void;
  onClose: () => void;
}

/** Lightweight modal to quickly assign or clear a label on one or more torrents. */
export function QuickLabelDialog({ count, initialLabel = "", suggestions, onApply, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(initialLabel);

  useEffect(() => {
    dialog.current?.showModal();
    input.current?.focus();
    input.current?.select();
  }, []);

  const what = plural(count, { one: "# torrent", other: "# torrents" });

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="quick-label-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onApply(value.trim() || null);
          onClose();
        }}
      >
        <h2 id="quick-label-title"><Trans>Set label for {what}</Trans></h2>
        <label className="field">
          <span><Trans>Label (leave blank to clear)</Trans></span>
          <input
            ref={input}
            type="text"
            list="quick-label-suggestions"
            value={value}
            placeholder={t`e.g. linux, tv, movies`}
            onChange={(e) => setValue(e.target.value)}
          />
        </label>
        {suggestions.length > 0 && (
          <datalist id="quick-label-suggestions">
            {suggestions.map((s) => (
              <option key={s} value={s} />
            ))}
          </datalist>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            <Trans>Cancel</Trans>
          </button>
          <button type="submit" className="primary">
            {value.trim() ? t`Apply label` : t`Clear label`}
          </button>
        </div>
      </form>
    </dialog>
  );
}
