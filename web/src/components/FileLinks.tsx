// Links to one file, for players and other programs that can't sign in: made here, listed, and
// revoked. The link itself is shown once, when it is made.

import { ph, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useId, useRef, useState } from "react";

import { api } from "../api/client";
import type { CreatedLink } from "../api/generated/CreatedLink";
import type { FileLink } from "../api/generated/FileLink";
import { describeError } from "../auth/flow";
import { formatDateTime } from "../format";
import { baseName, savePlaylist } from "./fileContent";
import "./filePlayer.css";
import { copyText } from "./Toast";

const LIFETIMES: ReadonlyArray<[number, string]> = [
  [1, tr`1 hour`],
  [24, tr`1 day`],
  [168, tr`1 week`],
];

/** One file of a torrent. */
export interface LinkedTo {
  torrentId: string;
  space: number;
  index: number;
  path: string;
}

/** Make a link to a file, and revoke the ones there are. */
export function FileLinks({ file }: { file: LinkedTo }) {
  const [hours, setHours] = useState(24);
  const [links, setLinks] = useState<FileLink[]>([]);
  const [made, setMade] = useState<CreatedLink | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const lifetime = useId();
  const working = useId();
  const { torrentId, space, index } = file;

  const load = useCallback(async () => {
    const all = await api.links();
    setLinks(all.filter((l) => l.torrent === torrentId && l.file === index && l.space === space));
  }, [torrentId, space, index]);

  useEffect(() => {
    load().catch((e: unknown) => setError(describeError(e)));
  }, [load]);

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
      await load();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="file-links">
      <p className="hint muted">
        <Trans>
          A link opens this file in players such as VLC and mpv, or in another browser, without signing in. Anyone who has it can download this one file
          until it expires or you revoke it.
        </Trans>
      </p>
      <div className="file-link-new">
        <span className="muted" id={lifetime}>
          <Trans>Works for</Trans>
        </span>
        <div className="segmented" role="group" aria-labelledby={lifetime}>
          {LIFETIMES.map(([h, label]) => (
            <button key={h} type="button" className={h === hours ? "active" : undefined} aria-pressed={h === hours} onClick={() => setHours(h)}>
              {label}
            </button>
          ))}
        </div>
        <button
          type="button"
          className={made ? undefined : "primary"}
          disabled={busy}
          onClick={() => void run(async () => setMade(await api.createLink({ torrent: torrentId, file: index, hours })))}
        >
          {made ? <Trans>Make another link</Trans> : <Trans>Make a link</Trans>}
        </button>
      </div>
      {error && (
        <p className="error-text" role="alert">
          {error}
        </p>
      )}
      {made && (
        <div className="file-link-made">
          <input
            type="text"
            readOnly
            value={made.url}
            aria-label={tr`Link to ${{ name: made.link.name }}`}
            onFocus={(e) => e.target.select()}
          />
          <button type="button" onClick={() => void copyText(made.url, tr`link`)}>
            <Trans>Copy</Trans>
          </button>
          <button type="button" onClick={() => void savePlaylist(made).catch((e: unknown) => setError(describeError(e)))}>
            <Trans>Save as a playlist</Trans>
          </button>
          <p className="hint muted">
            <Trans>This link won't be shown again. The playlist is a small file that opens it in your player.</Trans>
          </p>
        </div>
      )}
      {links.length > 0 && (
        <>
          <h3 id={working} className="file-link-heading">
            <Trans>Links to this file that work now</Trans>
          </h3>
          <ul className="file-link-list" aria-labelledby={working}>
            {links.map((l) => (
              <li key={l.id}>
                <span>
                  <Trans>Works until {ph({ time: formatDateTime(l.expiresAt) })}</Trans>
                </span>
                <button
                  type="button"
                  className="link danger-text"
                  disabled={busy}
                  aria-label={tr`Revoke the link that works until ${{ time: formatDateTime(l.expiresAt) }}`}
                  onClick={() =>
                    void run(async () => {
                      await api.revokeLink(l.id);
                      if (made?.link.id === l.id) setMade(null);
                    })
                  }
                >
                  <Trans>Revoke</Trans>
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** The same in a dialog of its own, for a file that isn't being played. */
export function FileLinkDialog({ file, onClose }: { file: LinkedTo; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const title = useId();
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby={title}>
      <h2 id={title} className="file-dialog-title">
        <Trans>Link to {ph({ name: baseName(file.path) })}</Trans>
      </h2>
      <FileLinks file={file} />
      <div className="actions">
        <button type="button" onClick={() => dialog.current?.close()}>
          <Trans>Done</Trans>
        </button>
      </div>
    </dialog>
  );
}
