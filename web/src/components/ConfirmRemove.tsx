import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

import { formatBytes } from "../format";
import "./detailUx.css";

interface Props {
  count: number;
  /** Optional torrent names to preview before removing. */
  names?: readonly string[];
  /** Optional total size of the torrents in bytes. */
  totalSize?: number;
  onConfirm: (deleteFiles: boolean) => void;
  onClose: () => void;
}

const MAX_SHOWN = 4;

export function ConfirmRemove({ count, names, totalSize, onConfirm, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [deleteFiles, setDeleteFiles] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const what = plural(count, { one: "this torrent", other: "these # torrents" });
  const preview = names && names.length > 0 ? names.slice(0, MAX_SHOWN) : [];
  const hiddenCount = names ? Math.max(0, names.length - preview.length) : 0;
  const sizeText = totalSize && totalSize > 0 ? formatBytes(totalSize) : null;

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="remove-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onConfirm(deleteFiles);
        }}
      >
        <h2 id="remove-title"><Trans>Remove {what}?</Trans></h2>
        {preview.length > 0 && (
          <div className="remove-summary">
            <ul className="remove-summary-list">
              {preview.map((n, i) => (
                <li key={`${i}-${n}`} title={n}>
                  {n}
                </li>
              ))}
              {hiddenCount > 0 && <li className="muted"><Trans>…and {hiddenCount} more</Trans></li>}
            </ul>
            {sizeText && <div className="remove-summary-meta"><Trans>Total size: {sizeText}</Trans></div>}
          </div>
        )}
        <label className="check">
          <input type="checkbox" checked={deleteFiles} onChange={(e) => setDeleteFiles(e.target.checked)} />
          {sizeText ? <Trans>Also delete the downloaded files ({sizeText})</Trans> : <Trans>Also delete the downloaded files</Trans>}
        </label>
        <div className="actions">
          <button type="button" onClick={onClose}><Trans>Cancel</Trans></button>
          <button type="submit" className={deleteFiles ? "danger" : "primary"}>
            {deleteFiles ? t`Remove and delete files` : t`Remove`}
          </button>
        </div>
      </form>
    </dialog>
  );
}
