// Settings → Library, the server admin's parts: what dedupe found and freed with
// "Deduplicate now", and library folders (files outside torrents that new torrents can
// reuse). Both act at once, apart from the page's Save.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, libraryApi } from "../api/client";
import type { LibraryStatus } from "../api/generated/LibraryStatus";
import { formatDateTime } from "../format";
import { Empty } from "../settings/controls";
import { CopyableValue } from "./CopyableValue";
import { dedupeFinding, dedupeHeld, dedupeSaved, folderPathProblem, folderProgress } from "./library";

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

/** The library's status, polled while anything is moving. */
function useLibraryStatus() {
  const [status, setStatus] = useState<LibraryStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    libraryApi.status().then(
      (s) => {
        setStatus(s);
        setError(null);
      },
      (e: unknown) => setError(message(e)),
    );
  }, []);
  useEffect(load, [load]);
  // A dedupe pass, a walk, or fingerprinting still to do.
  const active = status !== null && (status.dedupe.running || status.folders.some((f) => f.scanning || f.hashedFiles < f.files));
  useEffect(() => {
    if (!active) return;
    const t = setInterval(load, 3000);
    return () => clearInterval(t);
  }, [active, load]);

  const [busy, setBusy] = useState(false);
  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await f();
      load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  return { status, error, busy, act };
}

/** What dedupe found and freed, and "Deduplicate now". `savedOff`: dedupe is off on the server. */
export function DedupeStatus({ savedOff }: { savedOff: boolean }) {
  const { status, error, busy, act } = useLibraryStatus();
  const saved = status && dedupeSaved(status.dedupe);
  const held = status && dedupeHeld(status.dedupe);
  return (
    <div className="s-status">
      {status && (
        <p>
          {status.dedupe.running ? tr`Checking for identical copies…` : dedupeFinding(status.dedupe)}
          {status.dedupe.lastPassAt !== null && !status.dedupe.running && (
            <span className="muted"> <Trans>Last checked {ph({ lastPassAt: formatDateTime(status.dedupe.lastPassAt) })}.</Trans></span>
          )}
        </p>
      )}
      {saved && <p className="ok-text">{saved}</p>}
      {held && <p className="muted">{held}</p>}
      {status && status.dedupe.unmergeableFiles > 0 && (
        <p className="muted">
          {plural(
            { count: status.dedupe.unmergeableFiles },
            {
              one: "# more identical copy is on another drive, or linked from somewhere apitorrent doesn't manage, so merging it wouldn't free space.",
              other: "# more identical copies are on another drive, or linked from somewhere apitorrent doesn't manage, so merging them wouldn't free space.",
            },
          )}
        </p>
      )}
      <div className="s-inline">
        <button type="button" disabled={busy || savedOff || status?.dedupe.running} onClick={() => void act(libraryApi.dedupe)}>
          <Trans>Deduplicate now</Trans>
        </button>
        {savedOff && <span className="muted"><Trans>Pick Report or On and save first.</Trans></span>}
      </div>
      {error && <p className="error-text">{said(error)}</p>}
    </div>
  );
}

/** Folders of files outside torrents that new torrents reuse. */
export function LibraryFolders() {
  const { status, error, busy, act } = useLibraryStatus();
  const [path, setPath] = useState("");
  const problem = path.trim() === "" ? null : folderPathProblem(path);
  return (
    <>
      {status && status.folders.length === 0 && <Empty><Trans>No library folders yet.</Trans></Empty>}
      {status && status.folders.length > 0 && (
        <ul className="s-list">
          {status.folders.map((f) => (
            <li key={f.id}>
              <div className="s-list-main">
                <CopyableValue value={f.path} what={tr`folder path`} openFolder />
                <span className={f.error ? "error-text" : "muted"}>{said(folderProgress(f))}</span>
              </div>
              <div className="s-list-actions">
                <button type="button" disabled={busy || f.scanning} onClick={() => void act(() => libraryApi.rescanFolder(f.id))}>
                  <Trans>Rescan</Trans>
                </button>
                <button type="button" disabled={busy} onClick={() => void act(() => libraryApi.removeFolder(f.id))}>
                  <Trans>Remove</Trans>
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
      <form
        className="s-add"
        onSubmit={(e) => {
          e.preventDefault();
          void act(async () => {
            await libraryApi.addFolder(path.trim());
            setPath("");
          });
        }}
      >
        <input aria-label={tr`Library folder to add`} value={path} placeholder={tr`/srv/media or D:\\Media`} spellCheck={false} onChange={(e) => setPath(e.target.value)} />
        <button type="submit" disabled={busy || path.trim() === "" || problem !== null}>
          <Trans>Add folder</Trans>
        </button>
      </form>
      {problem && <p className="error-text">{said(problem)}</p>}
      {error && <p className="error-text">{said(error)}</p>}
    </>
  );
}
