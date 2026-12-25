// Watch folders: which folders on the server are watched and how their torrents are added,
// saved with the page's Save bar; and under each, what became of the files put in it.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { forwardArrow } from "../i18n/direction";
import { api } from "../api/client";
import type { AddOptions } from "../api/generated/AddOptions";
import type { AfterAdding } from "../api/generated/AfterAdding";
import type { WatchFolder } from "../api/generated/WatchFolder";
import type { WatchFolderStatus } from "../api/generated/WatchFolderStatus";
import { AddAdvancedOptions } from "../components/AddAdvancedOptions";
import { advancedFrom, advancedOptions } from "../components/addTorrentModel";
import { ServerFolderField } from "../components/ServerFolders";
import { TagField } from "../components/TagField";
import { formatDateTime } from "../format";
import { useSpaceContext } from "../spaces/context";
import { withTags } from "../state/tags";
import { ChoiceCards, SettingCard, SettingRow, ToggleRow, type Choice } from "./controls";
import type { DraftProps } from "./ServerSections";
import { newWatchFolder, WATCHED_WORDS } from "./watchFolders";

const STATUS_MS = 5000;

const AFTER: readonly Choice<AfterAdding>[] = [
  { value: "rename", label: t`Rename the file`, description: t`Adds .added to its name.` },
  { value: "delete", label: t`Delete the file`, description: t`Only the file in the watch folder. The torrent stays in apitorrent.` },
  { value: "leave", label: t`Keep the file`, description: t`It is added again only if it changes.` },
];

type SpaceName = { id: number; name: string };

export function WatchFoldersCard({ draft, saved, update }: DraftProps) {
  const spaces = useSpaceContext()?.spaces ?? [];
  const [status, setStatus] = useState<readonly WatchFolderStatus[]>([]);
  const [error, setError] = useState<string | null>(null);
  const watching = saved.watchFolders.some((f) => f.enabled);
  useEffect(() => {
    if (!watching) return;
    let alive = true;
    const load = () =>
      void api.watchFolders().then(
        (s) => {
          if (!alive) return;
          setStatus(s);
          setError(null);
        },
        (e: unknown) => {
          if (alive) setError(e instanceof Error ? e.message : String(e));
        },
      );
    load();
    const timer = setInterval(load, STATUS_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [watching, saved.watchFolders]);
  return (
    <WatchFoldersView
      folders={draft.watchFolders}
      saved={saved.watchFolders}
      spaces={spaces}
      status={status}
      error={watching ? error : null}
      onChange={(watchFolders) => update({ watchFolders })}
    />
  );
}

/** The card itself, from what the server said. */
export function WatchFoldersView({
  folders,
  saved,
  spaces,
  status,
  error,
  onChange,
  initialOpen = [],
}: {
  folders: readonly WatchFolder[];
  saved: readonly WatchFolder[];
  spaces: readonly SpaceName[];
  status: readonly WatchFolderStatus[];
  error: string | null;
  onChange: (folders: WatchFolder[]) => void;
  initialOpen?: readonly number[];
}) {
  // Which are open, by position.
  const [open, setOpen] = useState<ReadonlySet<number>>(new Set(initialOpen));
  const toggle = (i: number) => setOpen((s) => (s.has(i) ? new Set([...s].filter((x) => x !== i)) : new Set([...s, i])));
  return (
    <SettingCard
      title={t`Watch folders`}
      description={
        <Trans>
          apitorrent adds the <code>.torrent</code>, <code>.magnet</code>, and <code>.nzb</code> files put in these folders, each folder with its own options.
          Invalid files are renamed to end in <code>.failed</code>; other file types are left alone. A <code>.magnet</code> file holds magnet links, one per line.
        </Trans>
      }
      footer={
        <button
          type="button"
          onClick={() => {
            setOpen((s) => new Set([...s, folders.length]));
            onChange([...folders, newWatchFolder(spaces[0]?.id ?? 1)]);
          }}
        >
          <Trans>+ Add watch folder</Trans>
        </button>
      }
    >
      {error && <p className="error-text s-watch-error">{said(error)}</p>}
      {folders.map((f, i) => (
        <WatchFolderEditor
          key={i}
          index={i}
          folder={f}
          spaces={spaces}
          open={open.has(i)}
          status={saved.some((s) => s.enabled && s.path === f.path) ? status.find((s) => s.path === f.path) : undefined}
          onToggle={() => toggle(i)}
          onChange={(patch) => onChange(folders.map((g, j) => (j === i ? { ...g, ...patch } : g)))}
          onRemove={() => {
            onChange(folders.filter((_, j) => j !== i));
            setOpen((s) => new Set([...s].filter((x) => x !== i).map((x) => (x > i ? x - 1 : x))));
          }}
        />
      ))}
    </SettingCard>
  );
}

function WatchFolderEditor({
  index,
  folder: f,
  spaces,
  open,
  status,
  onToggle,
  onChange,
  onRemove,
}: {
  index: number;
  folder: WatchFolder;
  spaces: readonly SpaceName[];
  open: boolean;
  status: WatchFolderStatus | undefined;
  onToggle: () => void;
  onChange: (patch: Partial<WatchFolder>) => void;
  onRemove: () => void;
}) {
  const p = `s-watch-${index}`;
  const { savePath, paused, label, tags = [], ...advanced } = f.options;
  // In the server's order, so that putting a change back leaves nothing to save.
  const setOptions = (patch: Pick<AddOptions, "savePath" | "paused" | "label" | "tags">, more = advanced) => {
    const now = { savePath, paused, label, tags, ...patch };
    onChange({
      options: {
        ...(now.savePath ? { savePath: now.savePath } : {}),
        ...(now.paused ? { paused: true } : {}),
        ...(now.label ? { label: now.label } : {}),
        ...(now.tags && now.tags.length > 0 ? { tags: now.tags } : {}),
        ...more,
      },
    });
  };
  const space = spaces.find((s) => s.id === f.space);
  const chips = [...(label ? [label] : []), ...tags];
  return (
    <div className={`s-group s-watch${open ? " open" : ""}`}>
      <div className="s-group-head">
        <button type="button" className="s-group-toggle" aria-expanded={open} aria-controls={open ? `${p}-body` : undefined} onClick={onToggle}>
          <span className="s-chevron" aria-hidden="true">
            ›
          </span>
          <span className="s-group-name">{f.path.trim() || <em className="error-text"><Trans>No folder chosen yet</Trans></em>}</span>
          <span className="s-group-labels">
            {!f.enabled && <span className="muted"><Trans>off</Trans></span>}
            {chips.map((c, i) => (
              <span key={i} className="chip">
                {c}
              </span>
            ))}
            {spaces.length > 1 && space && <span className="muted">{forwardArrow()} <bdi>{space.name}</bdi></span>}
          </span>
        </button>
      </div>
      {status && f.enabled && <WatchState status={status} all={open} />}
      {open && (
        <div className="s-card-body" id={`${p}-body`}>
          <ToggleRow label={t`Watch this folder`} checked={f.enabled} onChange={(enabled) => onChange({ enabled })} />
          <SettingRow label={t`Folder`} description={t`A folder on the server. Its subfolders aren't watched.`} htmlFor={`${p}-path`} wide>
            <ServerFolderField
              id={`${p}-path`}
              className="s-text mono"
              value={f.path}
              pickerTitle={t`Watch folder`}
              spellCheck={false}
              autoCapitalize="off"
              placeholder={t`/path/on/the/server`}
              onChange={(path) => onChange({ path })}
            />
          </SettingRow>
          {(spaces.length > 1 || !space) && (
            <SettingRow label={t`Space`} description={t`Where torrents from this folder are added`} htmlFor={spaces.length > 5 ? `${p}-space` : undefined} wide={spaces.length <= 5}>
              {spaces.length > 5 ? (
                <select id={`${p}-space`} value={f.space} onChange={(e) => onChange({ space: Number(e.target.value) })}>
                  {!space && <option value={f.space}>{t`Choose a space`}</option>}
                  {spaces.map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.name}
                    </option>
                  ))}
                </select>
              ) : (
                <ChoiceCards
                  label={t`Space`}
                  columns={3}
                  value={String(f.space)}
                  options={spaces.map((s) => ({ value: String(s.id), label: s.name }))}
                  onChange={(id) => onChange({ space: Number(id) })}
                />
              )}
            </SettingRow>
          )}
          <SettingRow label={t`After a torrent is added`} wide>
            <ChoiceCards label={t`After a torrent is added`} columns={3} value={f.after} options={AFTER} onChange={(after) => onChange({ after })} />
          </SettingRow>
          <SettingRow label={t`Label`} htmlFor={`${p}-label`}>
            <input id={`${p}-label`} className="s-text" value={label ?? ""} placeholder={t`None`} onChange={(e) => setOptions({ label: e.target.value })} />
          </SettingRow>
          <SettingRow label={t`Tags`}>
            <TagField
              tags={tags}
              onAdd={(more) => setOptions({ tags: withTags(tags, more) })}
              onRemove={(tag) => setOptions({ tags: tags.filter((x) => x !== tag) })}
            />
          </SettingRow>
          <SettingRow label={t`Download to`} description={t`Leave empty for the label's folder, or the space's default folder.`} htmlFor={`${p}-save`} wide>
            <ServerFolderField
              id={`${p}-save`}
              className="s-text mono"
              value={savePath ?? ""}
              pickerTitle={t`Download to`}
              spellCheck={false}
              autoCapitalize="off"
              onChange={(v) => setOptions({ savePath: v })}
            />
          </SettingRow>
          <ToggleRow label={t`Add paused`} checked={paused ?? false} onChange={(on) => setOptions({ paused: on })} />
          <div className="s-watch-advanced">
            <AddAdvancedOptions idPrefix={p} value={advancedFrom(advanced)} onChange={(a) => setOptions({}, advancedOptions(a))} />
          </div>
          <div className="s-card-foot">
            <button type="button" className="danger-outline" onClick={onRemove}>
              <Trans>Remove watch folder</Trans>
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** How a folder is doing: what is wrong with it, and what became of its files. */
function WatchState({ status, all }: { status: WatchFolderStatus; all: boolean }) {
  const waiting = status.files.filter((f) => f.state === "retrying" || f.message !== null);
  const files = all ? status.files : waiting.slice(0, 3);
  const last = status.files.find((f) => f.state === "added");
  return (
    <div className="s-watch-state" role="status">
      {status.problem && <div className="error-text">{t`Can't read this folder: ${{ problem: status.problem }}`}</div>}
      {!status.problem && status.checkedAt !== null && !all && waiting.length === 0 && (
        <div className="s-row-desc">
          {last ? t`Last added: ${{ name: last.name }}, ${{ when: formatDateTime(last.at) }}` : t`Watching. Nothing added since the server started.`}
        </div>
      )}
      {files.length > 0 && (
        <ul>
          {files.map((f) => (
            <li key={f.name}>
              <span className="s-watch-file" dir="auto">{f.name}</span>{" "}
              <span className={f.state === "added" || f.state === "alreadyHere" ? "muted" : "error-text"}>
                {t`${{ status: WATCHED_WORDS[f.state] }}, ${{ when: formatDateTime(f.at) }}`}
              </span>
              {f.message && <div className="s-row-desc">{said(f.message)}</div>}
            </li>
          ))}
        </ul>
      )}
      {!all && waiting.length > 3 && (
        <div className="s-row-desc">{plural(waiting.length - 3, { one: "# more file", other: "# more files" })}</div>
      )}
    </div>
  );
}
