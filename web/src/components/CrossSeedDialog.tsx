// Looking for one torrent on the space's other indexers: from its menu. The server does the
// searching, in its own time, so the dialog can be closed and opened again.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { crossSeedApi } from "../api/client";
import type { CrossSeedState } from "../api/generated/CrossSeedState";
import { describeError } from "../auth/flow";
import { formatTime } from "../format";
import { navigate } from "../router";
import { CrossSeedMatches } from "./CrossSeedMatches";
import { describeSearch } from "./crossSeedModel";
import "./crossSeed.css";

const POLL_MS = 2000;

interface Props {
  id: string;
  name: string;
  /** They may set up what is searched. */
  serverAdmin: boolean;
  onClose: () => void;
}

export function CrossSeedDialog({ id, name, serverAdmin, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [state, setState] = useState<CrossSeedState | null>(null);
  const [indexers, setIndexers] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Apart from what a button failed with: it goes away once the server answers again.
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const load = useCallback(() => {
    Promise.all([crossSeedApi.state(id), crossSeedApi.overview()]).then(
      ([s, o]) => {
        setState(s);
        setIndexers(o.indexers);
        setLoadError(null);
      },
      (e: unknown) => setLoadError(describeError(e)),
    );
  }, [id]);
  useEffect(load, [load]);
  const working = state !== null && state.phase !== "idle";
  const polling = working || loadError !== null;
  useEffect(() => {
    if (!polling) return;
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, [polling, load]);

  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(describeError(e));
    } finally {
      load();
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="dialog cross-seed-dialog" onClose={onClose} aria-labelledby="cross-seed-title">
      <h2 id="cross-seed-title">
        <Trans>Cross-seed</Trans>
      </h2>
      <p dir="auto">{name}</p>
      <p className="hint muted">
        <Trans>
          Looks for the same files on your indexers. A torrent whose files are all here is added, checked, and seeded without downloading anything. The files you have are only linked, never
          changed.
        </Trans>
      </p>
      {indexers === 0 && (
        <p>
          <Trans>There are no indexers to search yet.</Trans>{" "}
          {serverAdmin && (
            <button
              type="button"
              className="link"
              onClick={() => {
                onClose();
                navigate("/plugins#plugin-torznab");
              }}
            >
              <Trans>Set up a search plugin…</Trans>
            </button>
          )}
        </p>
      )}
      {state && indexers !== 0 && <p role="status">{describeSearch(state)}</p>}
      {state && state.problems.length > 0 && (
        <ul className="error-text cross-seed-problems">
          {state.problems.map((p) => (
            <li key={p.indexer}>
              {p.indexer}: {p.error}
            </li>
          ))}
        </ul>
      )}
      {state && state.matches.length > 0 && (
        <CrossSeedMatches
          matches={state.matches.map((found) => ({ torrent: id, found }))}
          busy={busy}
          onAdd={(torrent, match) => void act(() => crossSeedApi.add(torrent, match))}
          onDismiss={(torrent, match) => void act(() => crossSeedApi.dismiss(torrent, match))}
        />
      )}
      {state?.againAt != null && !working && (
        <p className="hint muted">
          <Trans>You can search for it again after {ph({ time: formatTime(state.againAt) })}.</Trans>
        </p>
      )}
      {(error ?? loadError) && (
        <p className="error-text" role="alert">
          {said(error ?? loadError)}
        </p>
      )}
      <div className="actions">
        <button type="button" onClick={onClose}>
          <Trans>Close</Trans>
        </button>
        <button
          type="button"
          className="primary"
          disabled={busy || working || !state || !indexers || state.againAt !== null}
          onClick={() => void act(async () => setState(await crossSeedApi.start(id)))}
        >
          {state?.searchedAt ? t`Search again` : t`Search`}
        </button>
      </div>
    </dialog>
  );
}
