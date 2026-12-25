// A simple browser for folders on the server, for fields that name one: a space's storage
// roots and default folder, another client's installation, and what to make a torrent of, which
// can be a file. The server lists them (to server admins only), so this works the same in a
// browser, on a phone and in the desktop app, wherever the server runs.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, type FormEvent, type InputHTMLAttributes } from "react";
import { createPortal } from "react-dom";

import { said } from "../i18n/said";
import { ApiRequestError, api } from "../api/client";
import type { FolderListing } from "../api/generated/FolderListing";
import { formatBytes } from "../format";
import { parentFolder } from "./createTorrentModel";

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

/**
 * Pick a folder on the server. It opens at `start` (or where to start, without one) and
 * answers with the folder showing when Choose is pressed. With `files`, it lists files too,
 * and answers with one that is pressed.
 */
export function ServerFolderPicker({
  title,
  start,
  files = false,
  onPick,
  onCancel,
}: {
  title: string;
  start?: string;
  files?: boolean;
  onPick: (path: string) => void;
  onCancel: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [typed, setTyped] = useState(start ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Only the newest request may land, when folders are clicked quickly.
  const latest = useRef(0);

  async function open(path: string | undefined, fallBack = false) {
    const n = ++latest.current;
    setBusy(true);
    setError(null);
    try {
      const l = await api.folders(path, files);
      if (n !== latest.current) return;
      setListing(l);
      setTyped(l.path ?? "");
    } catch (e) {
      if (n !== latest.current) return;
      setError(message(e));
      // A starting folder that isn't there (yet): start from the places instead.
      if (fallBack) {
        const l = await api.folders().catch(() => null);
        if (n === latest.current && l) setListing(l);
      }
    } finally {
      if (n === latest.current) setBusy(false);
    }
  }

  useEffect(() => {
    ref.current?.showModal();
    // Opens once, where it was asked to.
    void open(start?.trim() || undefined, true);
  }, []);

  function go(e: FormEvent) {
    // The picker can sit inside another form (the space editor): keep its submit here.
    e.preventDefault();
    e.stopPropagation();
    void open(typed.trim() || undefined);
  }

  const here = listing?.path ?? null;
  const up = listing ? (listing.parent ?? (here !== null ? "" : null)) : null;

  // In a portal, so it isn't inside the page's form in the DOM; events from it still reach
  // React parents, hence stopPropagation on the ones a parent may handle.
  return createPortal(
    <dialog
      ref={ref}
      className="dialog wide folder-picker"
      aria-labelledby="folder-picker-title"
      onClose={(e) => {
        e.stopPropagation();
        onCancel();
      }}
      onCancel={(e) => e.stopPropagation()}
    >
      <h2 id="folder-picker-title">{title}</h2>
      <form className="folder-picker-path" onSubmit={go}>
        <input aria-label={t`Folder`} value={typed} placeholder={t`A full path, such as /srv/torrents`} onChange={(e) => setTyped(e.target.value)} />
        <button type="submit" disabled={busy}>
          <Trans>Go</Trans>
        </button>
      </form>
      {listing && listing.places.length > 0 && (
        <div className="folder-picker-places" role="group" aria-label={t`Places`}>
          {listing.places.map((p) => (
            <button key={p.path} type="button" className={p.path === here ? "picked" : undefined} title={p.path} onClick={() => void open(p.path)}>
              {p.name}
            </button>
          ))}
        </div>
      )}
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <ul
        className="folder-picker-list"
        aria-label={here === null ? t`Places` : files ? t`Folders and files in ${here}` : t`Folders in ${here}`}
        aria-busy={busy}
      >
        {up !== null && (
          <li>
            <button type="button" onClick={() => void open(up || undefined)}>
              <span aria-hidden="true">↑</span> {up ? t({ message: "Up", context: "to the parent folder" }) : t`Places`}
            </button>
          </li>
        )}
        {listing?.folders.map((f) => (
          <li key={f.path}>
            <button type="button" title={f.path} onClick={() => void open(f.path)}>
              <span aria-hidden="true">📁</span> {f.name}
            </button>
          </li>
        ))}
        {listing?.files?.map((f) => (
          <li key={f.path}>
            <button type="button" onClick={() => onPick(f.path)}>
              <span aria-hidden="true">📄</span> {f.name}
              <span className="folder-picker-size">{formatBytes(f.size)}</span>
            </button>
          </li>
        ))}
        {listing && here !== null && listing.folders.length + (listing.files?.length ?? 0) === 0 && (
          <li className="muted folder-picker-empty">{files ? t`Nothing inside.` : t`No folders inside.`}</li>
        )}
        {listing?.truncated && (
          <li className="muted folder-picker-empty">
            {files ? t`More here than shown: type a folder's path above, or a file's path in the form.` : t`More folders than shown: type the path above.`}
          </li>
        )}
        {!listing && busy && <li className="muted folder-picker-empty"><Trans>Loading…</Trans></li>}
      </ul>
      <div className="actions">
        <button type="button" onClick={() => ref.current?.close()}>
          <Trans>Cancel</Trans>
        </button>
        <button type="button" className="primary" disabled={busy || here === null} onClick={() => here !== null && onPick(here)}>
          {here === null ? t`Choose a folder` : t`Use this folder`}
        </button>
      </div>
    </dialog>,
    document.body,
  );
}

interface FieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange"> {
  value: string;
  onChange: (value: string) => void;
  /** The picker's title, such as "Default folder". */
  pickerTitle: string;
  /** It can name a file as well. */
  files?: boolean;
}

/** A text field for one folder on the server, with a Browse… button beside it. */
export function ServerFolderField({ value, onChange, pickerTitle, files = false, ...rest }: FieldProps) {
  const [picking, setPicking] = useState(false);
  return (
    <span className="server-folder-field">
      <input {...rest} value={value} onChange={(e) => onChange(e.target.value)} />
      <button type="button" disabled={rest.disabled} onClick={() => setPicking(true)}>
        <Trans>Browse…</Trans>
      </button>
      {picking && (
        <ServerFolderPicker
          title={pickerTitle}
          files={files}
          // What was picked may be a file: show the folder it's in.
          start={files ? parentFolder(value) : value}
          onPick={(p) => {
            onChange(p);
            setPicking(false);
          }}
          onCancel={() => setPicking(false)}
        />
      )}
    </span>
  );
}

/**
 * A list of folders on the server, one per line, with a button that adds one by browsing.
 * `toLine` turns a picked folder into its line (default: the path); `folderOf` reads a
 * line's folder back, for where the browser opens.
 */
export function ServerFolderList({
  value,
  onChange,
  pickerTitle,
  rows = 2,
  addText = t`Add a folder…`,
  toLine = (p) => p,
  folderOf = (l) => l,
}: {
  value: string;
  onChange: (value: string) => void;
  pickerTitle: string;
  rows?: number;
  addText?: string;
  toLine?: (path: string) => string;
  folderOf?: (line: string) => string;
}) {
  const [picking, setPicking] = useState(false);
  const lines = value.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "");
  const lastLine = lines.at(-1);
  const last = lastLine === undefined ? "" : folderOf(lastLine).trim();
  return (
    <>
      <textarea rows={rows} value={value} onChange={(e) => onChange(e.target.value)} />
      <span className="folder-list-actions">
        <button type="button" onClick={() => setPicking(true)}>
          {addText}
        </button>
      </span>
      {picking && (
        <ServerFolderPicker
          title={pickerTitle}
          start={last || undefined}
          onPick={(p) => {
            const line = toLine(p);
            if (!lines.includes(line)) onChange([...lines, line].join("\n"));
            setPicking(false);
          }}
          onCancel={() => setPicking(false)}
        />
      )}
    </>
  );
}

/** A folder's last name: `/srv/torrents/tv` → `tv`. */
export function folderName(path: string): string {
  const parts = path.split(/[\\/]+/).filter((p) => p !== "");
  return parts[parts.length - 1] ?? path;
}
