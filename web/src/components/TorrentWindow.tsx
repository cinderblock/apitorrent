import { t } from "@lingui/core/macro";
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

  function runAction(failed: string, fn: () => Promise<unknown>) {
    void fn().catch((e: unknown) => showToast(`${failed}: ${describeError(e) ?? ""}`, "err"));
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
                {status === "connecting" ? t`Connecting…` : t`Reconnecting…`}
              </span>
            )}
            <div className="torrent-window-actions" role="group" aria-label={t`Torrent actions`}>
              {mayWrite && (
                <>
                  {summary.state === "paused" ? (
                    <button
                      type="button"
                      className="icon-btn"
                      title={summary.waitingIn ? t`Resume (pauses it in ${{ client: clientName(summary.waitingIn.client) }} first)` : t`Resume`}
                      aria-label={summary.waitingIn ? t`Resume (pauses it in ${{ client: clientName(summary.waitingIn.client) }} first)` : t`Resume`}
                      onClick={() => runAction(t`Couldn't resume`, () => api.resume(summary.id))}
                    >
                      <IconPlay size={15} />
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="icon-btn"
                      title={t`Pause`}
                      aria-label={t`Pause`}
                      onClick={() => runAction(t`Couldn't pause`, () => api.pause(summary.id))}
                    >
                      <IconPause size={15} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-btn"
                    title={t`Recheck files`}
                    aria-label={t`Recheck files`}
                    onClick={() => runAction(t`Couldn't recheck`, () => api.recheck(summary.id))}
                  >
                    <IconRefresh size={15} />
                  </button>
                </>
              )}
              <button
                type="button"
                className="icon-btn"
                title={t`Copy magnet link`}
                aria-label={t`Copy magnet link`}
                onClick={() => {
                  void api.detail(summary.id).then(
                    (d) => copyText(d.magnet, t`magnet link`),
                    (e: unknown) => showToast(t`Couldn't load magnet link: ${{ error: describeError(e) ?? "" }}`, "err"),
                  );
                }}
              >
                <IconMagnet size={15} />
              </button>
              {mayWrite && (
                <button
                  type="button"
                  className="icon-btn"
                  title={t`Remove…`}
                  aria-label={t`Remove torrent`}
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
                runAction(t`Couldn't remove`, () => api.remove(summary.id, deleteFiles));
              }}
            />
          )}
        </>
      ) : (
        <p className="torrent-window-gone muted">{loaded ? t`This torrent isn't here any more: it was removed, or moved to another space.` : t`Loading…`}</p>
      )}
      <ToastHost />
    </div>
  );
}
