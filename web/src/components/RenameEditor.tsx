// Renaming a torrent's file or folder in place. It stands alone: give it a path, and it edits the
// name, asks the server, and says when it's done. Any list of files can show it where the path was.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import { describeError } from "../auth/flow";
import { renamedTo, splitPath, stemLength } from "./renameModel";
import "./rename.css";

interface Props {
  torrentId: string;
  /** The file's or folder's whole path, as in `TorrentFile.path`. */
  path: string;
  folder?: boolean;
  /** Leave out the folders above it, where the list already shows them (a tree). */
  nameOnly?: boolean;
  /** It has its new path, or (null) nothing changed. */
  onDone: (path: string | null) => void;
}

export function RenameEditor({ torrentId, path, folder = false, nameOnly = false, onDone }: Props) {
  const { above, name } = splitPath(path);
  const [value, setValue] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const errorId = useId();

  useEffect(() => {
    input.current?.focus();
    input.current?.setSelectionRange(0, folder ? name.length : stemLength(name));
  }, [folder, name]);

  async function save(e: FormEvent) {
    e.preventDefault();
    const to = renamedTo(path, value);
    if (to === null) {
      onDone(null);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.renamePath(torrentId, path, to);
      onDone(to);
    } catch (err) {
      setError(describeError(err));
      setBusy(false);
      input.current?.focus();
    }
  }

  function onKeyDown(e: KeyboardEvent) {
    // The list's own shortcuts mustn't act on what is typed here.
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (!busy) onDone(null);
    }
  }

  return (
    <form className="rename-editor" onSubmit={(e) => void save(e)} onKeyDown={onKeyDown}>
      {!nameOnly && above && <span className="muted">{above}</span>}
      <input
        ref={input}
        type="text"
        value={value}
        readOnly={busy}
        spellCheck={false}
        autoComplete="off"
        aria-label={folder ? t`New name for the folder ${name}` : t`New name for ${name}`}
        aria-invalid={error !== null}
        aria-describedby={error ? errorId : undefined}
        onChange={(e) => setValue(e.target.value)}
      />
      <button type="submit" disabled={busy}>
        {busy ? t`Renaming…` : t`Rename`}
      </button>
      <button type="button" disabled={busy} onClick={() => onDone(null)}>
        <Trans>Cancel</Trans>
      </button>
      {error && (
        <p id={errorId} className="error-text" role="alert">
          {said(error)}
        </p>
      )}
    </form>
  );
}
