// Settings → Files → Files without a torrent: look for them, pick some, and move those to the
// trash. Looking changes nothing, and nothing is picked at first.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, trashApi } from "../api/client";
import type { Leftovers } from "../api/generated/Leftovers";
import { toTrashLabel, trashProblems } from "../components/trash";
import { formatBytes, formatDateTime } from "../format";
import { Empty, SettingCard } from "./controls";
import { groupLeftovers, insideGroup, pick, sizeOf, type LeftoverGroup } from "./leftovers";

const POLL_MS = 1000;
/** Groups shown at first, and files of an open one; the rest on demand. */
const SHOWN = 100;

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

/** `system`: files go to the system's own trash. `onTrashed` runs once files went there. */
export function LeftoversCard({ system, onTrashed }: { system: boolean; onTrashed: () => void }) {
  const [last, setLast] = useState<Leftovers | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    trashApi.leftovers().then(setLast, (e: unknown) => setError(message(e)));
  }, []);
  useEffect(load, [load]);
  const looking = last?.state === "looking";
  useEffect(() => {
    if (!looking) return;
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, [looking, load]);

  async function act(f: () => Promise<string | null>) {
    setBusy(true);
    setError(null);
    try {
      setError(await f());
    } catch (e) {
      setError(message(e));
    } finally {
      load();
      setBusy(false);
    }
  }

  return (
    <LeftoversView
      last={last}
      error={error}
      busy={busy}
      system={system}
      onLook={() =>
        void act(async () => {
          setLast(await trashApi.findLeftovers());
          return null;
        })
      }
      onTrash={(paths) =>
        void act(async () => {
          const report = await trashApi.trashLeftovers(paths);
          onTrashed();
          return trashProblems(report);
        })
      }
    />
  );
}

export function LeftoversView({
  last,
  error,
  busy,
  system,
  onLook,
  onTrash,
}: {
  last: Leftovers | null;
  error: string | null;
  busy: boolean;
  system: boolean;
  onLook: () => void;
  onTrash: (paths: string[]) => void;
}) {
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [showAll, setShowAll] = useState(false);
  const files = last?.files ?? [];
  // Only what is still listed counts.
  const now = files.filter((f) => picked.has(f.path));
  const groups = groupLeftovers(files, last?.folders ?? []);
  const looking = last?.state === "looking";
  const found = last?.found ?? 0;
  const unlisted = found - files.length;
  const size = formatBytes(sizeOf(picked, files));
  return (
    <SettingCard
      title={t`Files without a torrent`}
      description={t`Finds files in the storage folders that no torrent in apitorrent uses, such as those a removed torrent left behind. Nothing moves until you choose what goes to the trash. Watch folders, library folders, and unfinished files are left out. Files of another torrent client are left out only if apitorrent can see that client, so check the list first.`}
    >
      <div className="s-status">
        <div className="s-inline">
          <button type="button" disabled={busy || looking || last === null} onClick={onLook}>
            {last?.state === "done" ? t`Look again` : t`Look for files`}
          </button>
          {looking && (
            <span className="muted" role="status">
              {plural({ seen: last.seen }, { one: "Looking… # file so far", other: "Looking… # files so far" })}
            </span>
          )}
          {last?.state === "done" && last.finishedAt !== null && (
            <span className="muted">
              <Trans>Last looked {ph({ finishedAt: formatDateTime(last.finishedAt) })}.</Trans>
            </span>
          )}
        </div>
        {last?.state === "failed" && last.error && <p className="error-text">{said(last.error)}</p>}
        {last?.state === "done" && found > 0 && (
          <p>
            {plural(found, { one: `# file, ${{ size: formatBytes(last.foundBytes) }}`, other: `# files, ${{ size: formatBytes(last.foundBytes) }}` })}
            {unlisted > 0 && <span className="muted"> <Trans>Only the biggest {ph({ listed: files.length })} are listed.</Trans></span>}
          </p>
        )}
        {last?.state === "done" && last.notes.length > 0 && (
          <ul className="muted s-notes">
            {last.notes.map((n) => (
              <li key={n}>{n}</li>
            ))}
          </ul>
        )}
      </div>
      {last?.state === "done" && found === 0 && <Empty><Trans>No files without a torrent were found.</Trans></Empty>}
      {groups.length > 0 && (
        <>
          <div className="s-leftovers">
            <ul className="s-list">
              {(showAll ? groups : groups.slice(0, SHOWN)).map((g) => (
                <Group key={g.path} group={g} picked={picked} disabled={busy} onPick={(some, on) => setPicked(pick(picked, some, on))} />
              ))}
            </ul>
            {!showAll && groups.length > SHOWN && (
              <button type="button" className="link" onClick={() => setShowAll(true)}>
                {plural(groups.length - SHOWN, { one: "Show # more", other: "Show # more" })}
              </button>
            )}
          </div>
          <div className="s-inline s-leftovers-actions">
            <button type="button" className="primary" disabled={busy || now.length === 0} onClick={() => onTrash(now.map((f) => f.path))}>
              {toTrashLabel(system)}
            </button>
            <span className="muted" role="status">
              {now.length === 0 ? t`Nothing selected` : plural(now.length, { one: `# file selected, ${size}`, other: `# files selected, ${size}` })}
            </span>
          </div>
        </>
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </SettingCard>
  );
}

function Group({
  group,
  picked,
  disabled,
  onPick,
}: {
  group: LeftoverGroup;
  picked: ReadonlySet<string>;
  disabled: boolean;
  onPick: (files: LeftoverGroup["files"], on: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLInputElement>(null);
  const count = group.files.filter((f) => picked.has(f.path)).length;
  const all = count === group.files.length;
  const some = count > 0 && !all;
  useEffect(() => {
    if (box.current) box.current.indeterminate = some;
  }, [some]);
  const one = group.files.length === 1 && insideGroup(group.files[0]!, group) === null;
  return (
    <li>
      <label className="check s-list-main">
        <input ref={box} type="checkbox" checked={all} disabled={disabled} onChange={() => onPick(group.files, !all)} />
        <span>
          <bdi>{group.name}</bdi>{" "}
          <span className="muted">
            {one ? formatBytes(group.bytes) : plural(group.files.length, { one: `# file, ${{ size: formatBytes(group.bytes) }}`, other: `# files, ${{ size: formatBytes(group.bytes) }}` })}
          </span>
          <br />
          <code className="muted">{group.folder}</code>
        </span>
      </label>
      {!one && (
        <div className="s-list-actions">
          <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? t`Hide files` : t`Show files`}
          </button>
        </div>
      )}
      {open && (
        <ul className="s-list-edit s-leftover-files">
          {group.files.slice(0, SHOWN).map((f) => (
            <li key={f.path}>
              <label className="check">
                <input type="checkbox" checked={picked.has(f.path)} disabled={disabled} onChange={(e) => onPick([f], e.target.checked)} />
                <span>
                  {insideGroup(f, group)} <span className="muted">{formatBytes(f.bytes)}</span>
                </span>
              </label>
            </li>
          ))}
          {group.files.length > SHOWN && (
            <li className="muted">{plural(group.files.length - SHOWN, { one: "…and # more file", other: "…and # more files" })}</li>
          )}
        </ul>
      )}
    </li>
  );
}
