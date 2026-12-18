import { useEffect, useMemo, useState, useSyncExternalStore } from "react";

import { api } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { SyncClient } from "../api/sync";
import { describeError } from "../auth/flow";
import { atLeast, useSpaceContext } from "../spaces/context";
import { useWindowTitle } from "../windowTitle";
import { clientName } from "./clients";
import { ConfirmRemove } from "./ConfirmRemove";
import { shouldAllowNativeContextMenu } from "./contextMenuModel";
import { DetailPane } from "./DetailPane";
import { IconMagnet, IconPause, IconPlay, IconRefresh, IconTrash } from "./Icons";
import { copyText, showToast, ToastHost } from "./Toast";

/**
 * One torrent's details, filling a window of its own (`/torrent/<id>`). It keeps its own
 * live connection, so it carries on when the window with the list closes.
 */
export function TorrentWindow({ id, status: auth }: { id: string; status: AuthStatus }) {
  const sync = useMemo(() => SyncClient.forCurrentPage(), []);
  useEffect(() => {
    sync.start();
    return () => sync.stop();
  }, [sync]);
  const { state, status } = useSyncExternalStore(sync.subscribe, sync.getSnapshot);
  const space = useSpaceContext();
  const mayWrite = space ? atLeast(space.current.role, "user") : auth.authDisabled || auth.user?.role !== "viewer";
  const summary = state.torrents.get(id);
  const loaded = state.revision !== null;
  const [removing, setRemoving] = useState(false);

  useWindowTitle(summary?.name);

  function runAction(verb: string, fn: () => Promise<unknown>) {
    void fn().catch((e: unknown) => showToast(`Couldn't ${verb}: ${describeError(e)}`, "err"));
  }

  return (
    <div
      className="torrent-window"
      onContextMenu={(e) => {
        const sel = window.getSelection()?.toString() ?? "";
        if (!shouldAllowNativeContextMenu(e.target, e.shiftKey, sel)) {
          e.preventDefault();
        }
      }}
    >
      {summary ? (
        <>
          <header className="torrent-window-head">
            <h1 title={summary.name}>{summary.name}</h1>
            {status !== "live" && (
              <span className={`conn conn-${status}`} role="status">
                {status === "connecting" ? "Connecting…" : "Reconnecting…"}
              </span>
            )}
            <div className="torrent-window-actions" role="group" aria-label="Torrent actions">
              {mayWrite && (
                <>
                  {summary.state === "paused" ? (
                    <button
                      type="button"
                      className="icon-btn"
                      title={summary.waitingIn ? `Resume (pauses it in ${clientName(summary.waitingIn.client)} first)` : "Resume"}
                      aria-label={summary.waitingIn ? `Resume (pauses it in ${clientName(summary.waitingIn.client)} first)` : "Resume"}
                      onClick={() => runAction("resume", () => api.resume(summary.id))}
                    >
                      <IconPlay size={15} />
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="icon-btn"
                      title="Pause"
                      aria-label="Pause"
                      onClick={() => runAction("pause", () => api.pause(summary.id))}
                    >
                      <IconPause size={15} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-btn"
                    title="Recheck files"
                    aria-label="Recheck files"
                    onClick={() => runAction("recheck", () => api.recheck(summary.id))}
                  >
                    <IconRefresh size={15} />
                  </button>
                </>
              )}
              <button
                type="button"
                className="icon-btn"
                title="Copy magnet link"
                aria-label="Copy magnet link"
                onClick={() => {
                  void api.detail(summary.id).then(
                    (d) => copyText(d.magnet, "magnet link"),
                    (e: unknown) => showToast(`Couldn't load magnet link: ${describeError(e)}`, "err"),
                  );
                }}
              >
                <IconMagnet size={15} />
              </button>
              {mayWrite && (
                <button
                  type="button"
                  className="icon-btn"
                  title="Remove…"
                  aria-label="Remove torrent"
                  onClick={() => setRemoving(true)}
                >
                  <IconTrash size={15} />
                </button>
              )}
            </div>
          </header>
          <DetailPane summary={summary} readOnly={!mayWrite} />
          {removing && (
            <ConfirmRemove
              count={1}
              names={[summary.name]}
              totalSize={summary.size}
              onClose={() => setRemoving(false)}
              onConfirm={(deleteFiles) => {
                setRemoving(false);
                runAction("remove", () => api.remove(summary.id, deleteFiles));
              }}
            />
          )}
        </>
      ) : (
        <p className="torrent-window-gone muted">{loaded ? "This torrent isn't here any more: it was removed, or moved to another space." : "Loading…"}</p>
      )}
      <ToastHost />
    </div>
  );
}
