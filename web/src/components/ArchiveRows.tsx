// The rows below an archive in the Files tab: the files in it, which are read where they are, and
// what else there is to say about it.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type MouseEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { ArchiveFile } from "../api/generated/ArchiveFile";
import { describeCode, describeError } from "../auth/flow";
import { formatBytes, formatPercent } from "../format";
import type { ArchiveNoteRow, InnerFileRow, InnerFolderRow } from "./insideArchive";
import { IconChevronDown, IconChevronRight, IconFiles, IconFolder } from "./Icons";

/** How far a row's files are, as a bar and in words. */
export function RowProgress({ share }: { share: number }) {
  return (
    <div className="file-progress">
      <span className="file-progress-bar" aria-hidden="true">
        <span className={`file-progress-fill ${share >= 1 ? "done" : ""}`} style={{ width: `${Math.min(100, share * 100)}%`, display: "block" }} />
      </span>
      <span>{formatPercent(share)}</span>
    </div>
  );
}

/** Whether a file in an archive can be read now, as far as its archive is known. */
export function canOpen(f: ArchiveFile, needsPassword: boolean): boolean {
  return !f.pending && !(f.encrypted && needsPassword);
}

/** Whether some files of an archive are downloaded. Null for what can't be changed, or not yet. */
export function WantedBox({ name, files, onChange }: { name: string; files: readonly ArchiveFile[]; onChange: ((on: boolean) => void) | null }) {
  const wanted = files.filter((f) => f.wanted).length;
  const some = wanted > 0 && wanted < files.length;
  return (
    <label className="check archived-wanted">
      <input
        type="checkbox"
        aria-label={tr`Download ${{ path: name }} from the torrent`}
        checked={wanted === files.length}
        ref={(box) => {
          if (box) box.indeterminate = some;
        }}
        disabled={onChange === null}
        onChange={() => onChange?.(wanted < files.length)}
      />
      {wanted === 0 ? <Trans>Skipped</Trans> : some ? <Trans>Mixed</Trans> : <Trans>Wanted</Trans>}
    </label>
  );
}

function indent(depth: number) {
  return { paddingInlineStart: `${depth * 18}px` };
}

/** What can be done with a file now; null for what can't. */
export interface InnerActions {
  play: (() => void) | null;
  download: (() => void) | null;
}

export function InnerFile({
  row,
  actions,
  onMenu,
  last,
}: {
  row: InnerFileRow;
  actions: InnerActions;
  onMenu: (e: MouseEvent) => void;
  last: ReactNode;
}) {
  const { file, name, depth } = row;
  return (
    <tr className="tree-row tree-file-row archived-row" onContextMenu={onMenu}>
      <td className="cell-path">
        <div className="tree-cell" style={indent(depth)}>
          <span className="tree-file-icon" aria-hidden="true">
            <IconFiles size={13} />
          </span>
          <div className="tree-cell-body">
            <div className="tree-cell-main">
              <span className="tree-name" dir="auto">{name}</span>
              {actions.play && (
                <button type="button" className="link file-action" aria-label={tr`Play ${{ path: name }}`} onClick={actions.play}>
                  <Trans>Play</Trans>
                </button>
              )}
              {actions.download && (
                <button type="button" className="link file-action" aria-label={tr`Download ${{ path: name }}`} onClick={actions.download}>
                  <Trans context="save the file here">Download</Trans>
                </button>
              )}
            </div>
          </div>
        </div>
      </td>
      <td className="end">{formatBytes(file.size)}</td>
      <td>
        <RowProgress share={file.progress} />
      </td>
      <td />
      <td>{last}</td>
    </tr>
  );
}

export function InnerFolder({
  row,
  onToggle,
  onMenu,
  last,
}: {
  row: InnerFolderRow;
  onToggle: () => void;
  onMenu: (e: MouseEvent) => void;
  last: ReactNode;
}) {
  const { name, depth, expanded, files, bytes, progress } = row;
  return (
    <tr className="tree-row tree-folder-row archived-row" onContextMenu={onMenu}>
      <td className="cell-path">
        <div className="tree-cell" style={indent(depth)}>
          <Toggle name={name} expanded={expanded} onToggle={onToggle} />
          <span className="tree-folder-icon" aria-hidden="true">
            <IconFolder size={13} />
          </span>
          <div className="tree-cell-body">
            <div className="tree-cell-main">
              <button type="button" className="tree-folder-btn" dir="auto" onClick={onToggle}>
                {name}
              </button>
              <span className="tree-folder-meta muted">{plural({ files: files.length }, { one: "# file", other: "# files" })}</span>
            </div>
          </div>
        </div>
      </td>
      <td className="end">{formatBytes(bytes)}</td>
      <td>
        <RowProgress share={progress} />
      </td>
      <td />
      <td>{last}</td>
    </tr>
  );
}

export function Toggle({ name, expanded, onToggle }: { name: string; expanded: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      className="tree-toggle"
      aria-expanded={expanded}
      aria-label={expanded ? tr`Collapse ${{ name }}` : tr`Expand ${{ name }}`}
      onClick={onToggle}
    >
      {expanded ? <IconChevronDown size={13} /> : <IconChevronRight size={13} />}
    </button>
  );
}

/** What else there is to say about an archive: that it is being read, or needs a password. */
export function ArchiveNote({
  row,
  readOnly,
  onAll,
  onPassword,
}: {
  row: ArchiveNoteRow;
  readOnly: boolean;
  /** List every file; null when that was asked for. */
  onAll: (() => void) | null;
  /** There is another password now. */
  onPassword: () => void;
}) {
  const contents = row.read?.contents ?? null;
  const error = row.read?.error ?? null;
  const reading = !error && (!contents || contents.state === "reading");
  const failed = contents?.state === "failed" && !contents.needsPassword ? contents : null;
  const problem = error ?? (failed && (describeCode(failed.code ?? "") ?? failed.problem));
  return (
    <tr className="archive-note">
      <td colSpan={5}>
        <div className="archive-note-body" style={indent(row.depth)}>
          {reading &&
            (contents && contents.total > 0 ? (
              <p className="muted" role="status">
                <Trans>Reading the rest of the archive…</Trans>
              </p>
            ) : (
              <p className="muted" role="status">
                <Trans>Reading archive contents…</Trans>
              </p>
            ))}
          {problem && (
            <p className="error-text">
              <Trans>Couldn&apos;t read this archive: {ph({ problem })}</Trans>
            </p>
          )}
          {contents?.needsPassword &&
            (readOnly ? (
              <p className="muted">
                <Trans>This archive needs a password, which can&apos;t be entered with read-only access.</Trans>
              </p>
            ) : (
              <Password torrentId={row.archive.torrentId} onSaved={onPassword} />
            ))}
          {contents && contents.total > contents.files.length && (
            <p className="muted">
              <Trans>
                {ph({ shown: contents.files.length })} of {ph({ total: contents.total })} files are listed.
              </Trans>{" "}
              {onAll && (
                <button type="button" className="link" onClick={onAll}>
                  <Trans>List all</Trans>
                </button>
              )}
            </p>
          )}
          {contents && contents.leftOut > 0 && (
            <p className="muted">
              {plural(
                { entries: contents.leftOut },
                {
                  one: "# entry isn't listed because it isn't a regular file or has an invalid or duplicate path.",
                  other: "# entries aren't listed because they aren't regular files or have invalid or duplicate paths.",
                },
              )}
            </p>
          )}
          {contents?.state === "complete" && contents.total === 0 && contents.leftOut === 0 && (
            <p className="muted">
              <Trans>It is empty.</Trans>
            </p>
          )}
        </div>
      </td>
    </tr>
  );
}

/** Asks for the password of a torrent's archives. It stays while the one given doesn't fit. */
function Password({ torrentId, onSaved }: { torrentId: string; onSaved: () => void }) {
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.setArchivePassword(torrentId, password);
      setTried(true);
      onSaved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="inline-edit"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <span className="muted">{tried && !busy ? <Trans>Wrong password. Try again.</Trans> : <Trans>It needs a password.</Trans>}</span>
      <input
        type="password"
        aria-label={tr`Password for the archives`}
        placeholder={tr`Password`}
        value={password}
        autoComplete="off"
        onChange={(e) => {
          setPassword(e.target.value);
          setTried(false);
        }}
      />
      <button type="submit" disabled={busy || password === ""}>
        <Trans>Open</Trans>
      </button>
      {error && <span className="error-text">{said(error)}</span>}
    </form>
  );
}
