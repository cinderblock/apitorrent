// Settings → Files → Trash: whether removed files go there by default and how long they stay
// (saved with the page's Save bar), and what is in it, to put back or delete at once. Under it,
// the files that belong to no torrent, which can go there too.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, trashApi } from "../api/client";
import type { TrashItem } from "../api/generated/TrashItem";
import type { TrashReport } from "../api/generated/TrashReport";
import type { TrashStatus } from "../api/generated/TrashStatus";
import { trashProblems, trashTotals } from "../components/trash";
import { formatBytes, formatDateTime } from "../format";
import { AmountInput, Empty, SettingCard, SettingRow, ToggleRow } from "./controls";
import { LeftoversCard } from "./LeftoversCard";
import type { DraftProps } from "./ServerSections";

const MAX_DAYS = 3650;

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

export function TrashCard({ draft, update, serverAdmin }: DraftProps) {
  const [status, setStatus] = useState<TrashStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    if (!serverAdmin) return;
    trashApi.status().then(setStatus, (e: unknown) => setError(message(e)));
  }, [serverAdmin]);
  useEffect(load, [load]);

  async function act(f: () => Promise<TrashReport>) {
    setBusy(true);
    setError(null);
    try {
      setError(trashProblems(await f()));
    } catch (e) {
      setError(message(e));
    } finally {
      load();
      setBusy(false);
    }
  }

  const set = (patch: Partial<typeof draft.trash>) => update({ trash: { ...draft.trash, ...patch } });
  const system = status?.system ?? false;
  return (
    <>
    <SettingCard
      title={t`Trash`}
      description={
        system
          ? t`Files you remove can go to this computer's own trash.`
          : t`Files you remove can go to a trash folder on the same drive. They take up space until they are deleted from it.`
      }
    >
      <ToggleRow
        label={t`Use the trash by default`}
        description={t`Applies when you, a rule, a plugin, or another app removes a torrent with its files. When off, the files are deleted for good.`}
        checked={draft.trash.byDefault}
        onChange={(byDefault) => set({ byDefault })}
      />
      {!system && (
        <SettingRow label={t`Delete from the trash after`} description={t`Leave blank to keep files until you empty it.`} htmlFor="s-trash-days">
          <AmountInput id="s-trash-days" value={draft.trash.keepDays} unit={t`days`} placeholder={t`Never`} max={MAX_DAYS} onChange={(keepDays) => set({ keepDays })} />
        </SettingRow>
      )}
      {status && !system && (
        <TrashItems items={status.items} busy={busy} onPutBack={(id) => void act(() => trashApi.putBack(id))} onDelete={(ids) => void act(() => trashApi.empty(ids))} />
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </SettingCard>
    {serverAdmin && status && <LeftoversCard system={system} onTrashed={load} />}
    </>
  );
}

export function TrashItems({
  items,
  busy,
  onPutBack,
  onDelete,
}: {
  items: readonly TrashItem[];
  busy: boolean;
  onPutBack: (id: number) => void;
  onDelete: (ids: number[]) => void;
}) {
  if (items.length === 0) return <Empty><Trans>The trash is empty.</Trans></Empty>;
  const { files, bytes, frees } = trashTotals(items);
  const held = formatBytes(bytes);
  return (
    <>
      <div className="s-status">
        <p>
          {plural(files, { one: `# file in the trash, ${held}`, other: `# files in the trash, ${held}` })}
          {frees < bytes && (
            <span className="muted">
              {" "}
              <Trans>Deleting them frees {ph({ frees: formatBytes(frees) })}. The rest are also linked elsewhere on the drive, and stay there.</Trans>
            </span>
          )}
        </p>
        <div className="s-inline">
          <DeleteForGood label={t`Empty the trash…`} confirm={plural(files, { one: "Delete # file for good", other: "Delete # files for good" })} busy={busy} onDelete={() => onDelete(items.map((i) => i.id))} />
        </div>
      </div>
      <ul className="s-list">
        {items.map((i) => (
          <li key={i.id}>
            <div className="s-list-main">
              <span dir="auto">{i.name}</span>
              <span className="muted">
                {plural(i.files, { one: "# file", other: "# files" })}, {formatBytes(i.bytes)} <code>{i.from}</code>
              </span>
              <span className="muted">
                <Trans>Removed {ph({ trashedAt: formatDateTime(i.trashedAt) })}.</Trans>{" "}
                {i.expiresAt !== null && <Trans>Will be deleted for good after {ph({ expiresAt: formatDateTime(i.expiresAt) })}.</Trans>}
              </span>
            </div>
            <div className="s-list-actions">
              <button type="button" disabled={busy} onClick={() => onPutBack(i.id)}>
                <Trans>Put back</Trans>
              </button>
              <DeleteForGood label={t`Delete…`} confirm={t`Delete for good`} busy={busy} onDelete={() => onDelete([i.id])} />
            </div>
          </li>
        ))}
      </ul>
      <p className="muted"><Trans>Putting files back doesn't add their torrent again. Add its .torrent file or magnet link with the same folder, and apitorrent finds the files.</Trans></p>
    </>
  );
}

/** A button that asks once more, in place. */
function DeleteForGood({ label, confirm, busy, onDelete }: { label: string; confirm: string; busy: boolean; onDelete: () => void }) {
  const [asking, setAsking] = useState(false);
  if (!asking) {
    return (
      <button type="button" disabled={busy} onClick={() => setAsking(true)}>
        {label}
      </button>
    );
  }
  return (
    <>
      <button
        type="button"
        className="danger"
        disabled={busy}
        onClick={() => {
          setAsking(false);
          onDelete();
        }}
      >
        {confirm}
      </button>
      <button type="button" onClick={() => setAsking(false)}>
        <Trans>Cancel</Trans>
      </button>
    </>
  );
}
