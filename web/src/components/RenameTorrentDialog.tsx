import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import { describeError } from "../auth/flow";

interface Props {
  id: string;
  name: string;
  onClose: () => void;
}

/** Give one torrent another name in apitorrent. Its files keep theirs. */
export function RenameTorrentDialog({ id, name, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    dialog.current?.showModal();
    input.current?.focus();
    input.current?.select();
  }, []);

  async function save(e: FormEvent) {
    e.preventDefault();
    const typed = value.trim();
    if (typed === name) {
      onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.setName(id, typed || null);
      onClose();
    } catch (err) {
      setError(describeError(err));
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="rename-title">
      <form onSubmit={(e) => void save(e)}>
        <h2 id="rename-title"><Trans>Rename torrent</Trans></h2>
        <label className="field">
          <span><Trans>Name (leave blank for the original)</Trans></span>
          <input ref={input} type="text" dir="auto" value={value} spellCheck={false} autoComplete="off" onChange={(e) => setValue(e.target.value)} />
        </label>
        <p className="hint muted">
          <Trans>This is the name shown in apitorrent. To rename files and folders on disk, use the Files tab.</Trans>
        </p>
        {error && <p className="error-text" role="alert">{said(error)}</p>}
        <div className="actions">
          <button type="button" onClick={onClose}>
            <Trans>Cancel</Trans>
          </button>
          <button type="submit" className="primary" disabled={busy}>
            {value.trim() ? t`Rename` : t`Use the original name`}
          </button>
        </div>
      </form>
    </dialog>
  );
}
