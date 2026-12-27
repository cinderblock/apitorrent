import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useState } from "react";

import { describeCode } from "../auth/flow";
import { HoverPanel } from "../components/HoverPanel";
import { IconDownload } from "../components/Icons";
import { showToast } from "../components/Toast";
import { formatBytes, formatEta, formatPercent, formatRate } from "../format";
import { desktop, type Save } from "./bridge";
import { useSaves } from "./saves";
import { describe } from "./util";
import "./saves.css";

/** How many at once to choose from; null: all of them. */
const AT_ONCE: readonly (number | null)[] = [1, 2, 3, 5, null];

const isOpen = (s: Save) => s.state !== "done";

/** Whether it waits for the user. */
const rests = (s: Save) => s.state === "stopped" || s.state === "failed";

/** What the status bar says of all of them: the worst news first. */
export function overview(saves: readonly Save[]): { text: string; tone: "ok" | "warn" | "err" | "default" } {
  const failed = saves.filter((s) => s.state === "failed").length;
  if (failed > 0) return { text: plural(failed, { one: "# save failed", other: "# saves failed" }), tone: "err" };
  const open = saves.filter((s) => isOpen(s) && !rests(s));
  const stopped = saves.filter((s) => s.state === "stopped").length;
  if (open.length === 0 && stopped > 0) return { text: plural(stopped, { one: "# download paused", other: "# downloads paused" }), tone: "default" };
  if (open.length === 0) return { text: plural(saves.length, { one: "# file saved", other: "# files saved" }), tone: "ok" };
  const saving = plural(open.length, { one: "Saving # file", other: "Saving # files" });
  if (open.some((s) => s.state === "retrying")) return { text: `${saving} · ${t`reconnecting…`}`, tone: "warn" };
  // Those that wait haven't said how large they are.
  const known = open.filter((s) => s.total !== null);
  const total = known.reduce((n, s) => n + s.total!, 0);
  const done = known.reduce((n, s) => n + s.done, 0);
  if (total === 0) return { text: plural(open.length, { one: "# file waiting to save", other: "# files waiting to save" }), tone: "default" };
  return { text: `${saving} · ${formatPercent(done / total)}`, tone: "default" };
}

/** What is wrong with one, without the address and the system's error that a lost connection comes with. */
function reason({ code, message }: NonNullable<Save["problem"]>): string {
  // oxlint-disable-next-line lingui/no-unlocalized-strings -- how the client starts that error, not text
  if (message.startsWith("could not reach the server")) return t`can't reach the server`;
  return describeCode(code) ?? message;
}

/** How far one is, or what it waits for. */
export function saveText(s: Save): string {
  const share = s.total === null ? formatBytes(s.done) : t`${{ percent: formatPercent(s.done / s.total) }} of ${{ size: formatBytes(s.total) }}`;
  const why = s.problem ? reason(s.problem) : "";
  switch (s.state) {
    case "queued":
      return s.done > 0 ? `${t`Queued`} · ${share}` : t`Queued`;
    case "away":
      return t`Resumes when you connect to its server again`;
    case "retrying":
      return [t`Interrupted at ${{ progress: share }}`, t`trying again`, why].filter(Boolean).join(" · ");
    case "stopped":
      return s.done > 0 ? t`Paused at ${{ progress: share }}` : t`Paused`;
    case "failed":
      return why;
    case "done":
      return `${t`Saved`} · ${formatBytes(s.done)}`;
    case "saving": {
      const parts = [share];
      if (s.rate > 0) parts.push(formatRate(s.rate));
      if (s.rate > 0 && s.total !== null) parts.push(t`${{ time: formatEta((s.total - s.done) / s.rate) }} left`);
      return parts.join(" · ");
    }
  }
}

export interface SavesActions {
  atOnce: (n: number | null) => void;
  temporaryNames: (on: boolean) => void;
  /** Stop one, and keep what there is of it. */
  stop: (id: number) => void;
  /** Take one off the list, with what there is of it unless it is whole. */
  remove: (id: number) => void;
  retry: (id: number) => void;
  clear: () => void;
}

/** What can be done with one. Only a button that says so deletes what was downloaded. */
function SaveActions({ save: s, actions }: { save: Save; actions: SavesActions }) {
  if (!isOpen(s)) {
    return (
      <button type="button" className="link" aria-label={t`Dismiss ${{ name: s.name }}`} onClick={() => actions.remove(s.id)}>
        <Trans>Dismiss</Trans>
      </button>
    );
  }
  if (!rests(s)) {
    return (
      <button key="go" type="button" className="link" aria-label={t`Pause ${{ name: s.name }}`} onClick={() => actions.stop(s.id)}>
        <Trans>Pause</Trans>
      </button>
    );
  }
  // Going on is last, where Pause was, so that a second click there never deletes.
  return (
    <>
      <button type="button" className="link" aria-label={t`Delete file: ${{ name: s.name }}`} onClick={() => actions.remove(s.id)}>
        <Trans>Delete file</Trans>
      </button>
      {s.state === "failed" ? (
        <button type="button" className="link" aria-label={t`Try again: ${{ name: s.name }}`} onClick={() => actions.retry(s.id)}>
          <Trans>Try again</Trans>
        </button>
      ) : (
        <button type="button" className="link" aria-label={t`Resume ${{ name: s.name }}`} onClick={() => actions.retry(s.id)}>
          <Trans>Resume</Trans>
        </button>
      )}
    </>
  );
}

interface SavesPanelProps {
  saves: readonly Save[];
  atOnce: number | null;
  temporaryNames: boolean;
  actions: SavesActions;
}

/** The list, in the order it was asked for, with how many go at once. */
export function SavesPanel({ saves, atOnce, temporaryNames, actions }: SavesPanelProps) {
  const atOnceId = useId();
  const namesId = useId();
  return (
    <div className="saves-panel">
      <div className="saves-head">
        <strong><Trans>Downloads to this computer</Trans></strong>
        {saves.some((s) => !isOpen(s)) && (
          <button type="button" className="link" onClick={actions.clear}>
            <Trans>Clear saved</Trans>
          </button>
        )}
      </div>
      <ul className="saves-list">
        {saves.map((s) => (
          <li key={s.id} className={`saves-item saves-${s.state}`}>
            <span className="saves-name" dir="auto">{s.name}</span>
            <span className="saves-actions">
              <SaveActions save={s} actions={actions} />
            </span>
            {isOpen(s) && (
              <span className="saves-bar" aria-hidden="true">
                <span style={{ width: `${s.total ? Math.min(1, s.done / s.total) * 100 : 0}%` }} />
              </span>
            )}
            <span className="saves-text">{saveText(s)}</span>
          </li>
        ))}
      </ul>
      <div className="saves-at-once">
        <span className="muted" id={atOnceId}>
          <Trans>Files at once</Trans>
        </span>
        <div className="segmented" role="group" aria-labelledby={atOnceId}>
          {AT_ONCE.map((n) => (
            <button key={n ?? "all"} type="button" className={n === atOnce ? "active" : undefined} aria-pressed={n === atOnce} onClick={() => actions.atOnce(n)}>
              {n ?? <Trans>No limit</Trans>}
            </button>
          ))}
        </div>
      </div>
      <div className="saves-setting">
        <div>
          <label htmlFor={namesId}>
            <Trans>Use a temporary name until complete</Trans>
          </label>
          <p id={`${namesId}-why`} className="muted">
            <Trans>When off, you can open a video while it downloads. Playback may stop or glitch if it reaches a part that hasn't downloaded yet.</Trans>
          </p>
        </div>
        <input
          id={namesId}
          type="checkbox"
          role="switch"
          className="s-switch"
          aria-describedby={`${namesId}-why`}
          checked={temporaryNames}
          onChange={(e) => actions.temporaryNames(e.target.checked)}
        />
      </div>
    </div>
  );
}

function run(work: Promise<void>): void {
  work.catch((e: unknown) => showToast(describe(e), "err"));
}

const ACTIONS: SavesActions = {
  atOnce: (n) => run(desktop.savesAtOnce(n)),
  temporaryNames: (on) => run(desktop.savesTemporaryNames(on)),
  stop: (id) => run(desktop.stopSave(id)),
  remove: (id) => run(desktop.removeSave(id)),
  retry: (id) => run(desktop.retrySave(id)),
  clear: () => run(desktop.clearSaves()),
};

/** The desktop app's status bar segment for the files it saves to this computer, while there are any. */
export function SavesStatus() {
  const { saves, atOnce, temporaryNames } = useSaves();
  const [open, setOpen] = useState(false);
  if (saves.length === 0) return null;
  const { text, tone } = overview(saves);
  return (
    <HoverPanel
      name={t`Downloads to this computer`}
      open={open}
      onOpenChange={setOpen}
      trigger={
        <>
          <IconDownload size={13} />
          <span>{text}</span>
        </>
      }
      buttonProps={{
        className: tone === "default" ? "tip-button status-seg" : `tip-button status-seg status-${tone}`,
        "aria-label": t`Downloads to this computer: ${{ status: text }}`,
      }}
    >
      <SavesPanel saves={saves} atOnce={atOnce} temporaryNames={temporaryNames} actions={ACTIONS} />
    </HoverPanel>
  );
}
