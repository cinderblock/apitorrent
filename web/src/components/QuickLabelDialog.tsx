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

  const what = count === 1 ? "1 torrent" : `${count} torrents`;

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="quick-label-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onApply(value.trim() || null);
          onClose();
        }}
      >
        <h2 id="quick-label-title">Set label for {what}</h2>
        <label className="field">
          <span>Label (leave blank to clear)</span>
          <input
            ref={input}
            type="text"
            list="quick-label-suggestions"
            value={value}
            placeholder="e.g. linux, tv, movies"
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
            Cancel
          </button>
          <button type="submit" className="primary">
            {value.trim() ? "Apply label" : "Clear label"}
          </button>
        </div>
      </form>
    </dialog>
  );
}
