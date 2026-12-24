import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

import { formatBytes } from "../format";
import { toTrashLabel, trashOffer, type RemovedFiles, type TrashOffer } from "./trash";
import "./detailUx.css";

interface Props {
  count: number;
  /** Optional torrent names to preview before removing. */
  names?: readonly string[];
  /** Optional total size of the torrents in bytes. */
  totalSize?: number;
  onConfirm: (files: RemovedFiles) => void;
  onClose: () => void;
}

const MAX_SHOWN = 4;

export function ConfirmRemove(props: Props) {
  // `undefined` until the server said.
  const [offer, setOffer] = useState<TrashOffer>();
  useEffect(() => {
    let alive = true;
    trashOffer().then(
      (o) => alive && setOffer(o),
      () => alive && setOffer(null),
    );
    return () => {
      alive = false;
    };
  }, []);
  return <ConfirmRemoveView {...props} offer={offer} />;
}

export function ConfirmRemoveView({
  count,
  names,
  totalSize,
  onConfirm,
  onClose,
  offer,
  startWithFiles = false,
}: Props & { offer: TrashOffer | undefined; startWithFiles?: boolean }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [withFiles, setWithFiles] = useState(startWithFiles);
  const [picked, setPicked] = useState<"trash" | "delete" | null>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const how = offer ? (picked ?? (offer.byDefault ? "trash" : "delete")) : "delete";
  const files: RemovedFiles = withFiles ? how : "keep";
  const what = plural(count, { one: "this download", other: "these # downloads" });
  const preview = names && names.length > 0 ? names.slice(0, MAX_SHOWN) : [];
  const hiddenCount = names ? Math.max(0, names.length - preview.length) : 0;
  const sizeText = totalSize && totalSize > 0 ? formatBytes(totalSize) : null;
  const ways = [
    { value: "trash", label: toTrashLabel(offer?.system ?? false) },
    { value: "delete", label: t`Delete for good` },
  ] as const;
  const confirm = { keep: t`Remove`, trash: t`Remove and move files to trash`, delete: t`Remove and delete files` }[files];

  return (
    <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="remove-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onConfirm(files);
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
          <input type="checkbox" checked={withFiles} onChange={(e) => setWithFiles(e.target.checked)} />
          {sizeText ? <Trans>Also remove the files from disk ({sizeText})</Trans> : <Trans>Also remove the files from disk</Trans>}
        </label>
        {withFiles && (
          <div className="remove-files">
            {offer && (
              <div className="segmented" role="radiogroup" aria-label={t`What happens to the files`}>
                {ways.map((w) => (
                  <button
                    key={w.value}
                    type="button"
                    role="radio"
                    className={how === w.value ? "active" : ""}
                    aria-checked={how === w.value}
                    onClick={() => setPicked(w.value)}
                  >
                    {w.label}
                  </button>
                ))}
              </div>
            )}
            <p className="muted"><Trans>Files used by another download in apitorrent are kept.</Trans></p>
          </div>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}><Trans>Cancel</Trans></button>
          {/* Until the server said whether it has a trash, there is nothing to choose from. */}
          <button type="submit" className={files === "delete" ? "danger" : "primary"} disabled={withFiles && offer === undefined}>
            {confirm}
          </button>
        </div>
      </form>
    </dialog>
  );
}
