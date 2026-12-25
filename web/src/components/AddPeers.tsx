import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { AddedPeer } from "../api/generated/AddedPeer";
import { describeError } from "../auth/flow";
import { describeOutcome, PEER_EXAMPLE, peersProblem, readPeers } from "./addPeersModel";
import { IconPlus } from "./Icons";

/** What became of each peer. */
export function AddedPeers({ peers }: { peers: AddedPeer[] }) {
  return (
    <ul className="peers-added" role="status">
      {peers.map((p) => {
        const { text, tone } = describeOutcome(p);
        return (
          <li key={p.address}>
            <code>{p.address}</code> <span className={`peers-added-${tone}`}>{text}</span>
          </li>
        );
      })}
    </ul>
  );
}

/** Adds peers to a torrent by hand: a button that opens a text box, and then what became of each one. */
export function AddPeers({ id, isPrivate, refetch }: { id: string; isPrivate: boolean; refetch: () => void }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [added, setAdded] = useState<AddedPeer[]>([]);
  const hintId = useId();
  const problemId = useId();

  if (isPrivate) {
    return (
      <p className="hint muted peers-add">
        <Trans>This is a private torrent. Its peers come only from its trackers, so you can't add peers manually.</Trans>
      </p>
    );
  }
  if (!open) {
    return (
      <div className="peers-add">
        <button type="button" className="trackers-edit-btn" onClick={() => setOpen(true)}>
          <IconPlus size={13} /> <Trans>Add peers</Trans>
        </button>
      </div>
    );
  }

  const read = readPeers(text);
  // A line is always wrong while it is being typed, so not before the first try.
  const problem = tried ? peersProblem(read) : null;

  const close = () => {
    setOpen(false);
    setText("");
    setTried(false);
    setError(null);
    setAdded([]);
  };

  const add = async () => {
    setTried(true);
    if (peersProblem(read) !== null) return;
    setBusy(true);
    setError(null);
    setAdded([]);
    try {
      const report = await api.addPeers(id, read.peers);
      setAdded(report.peers);
      setText("");
      setTried(false);
      refetch();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="tracker-editor peers-add"
      onSubmit={(e) => {
        e.preventDefault();
        void add();
      }}
    >
      <textarea
        className="peers-add-text"
        aria-label={tr`Peers to add`}
        aria-describedby={problem ? `${hintId} ${problemId}` : hintId}
        aria-invalid={problem !== null}
        rows={Math.min(10, Math.max(3, text.split("\n").length))}
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        autoFocus
        readOnly={busy}
        placeholder={PEER_EXAMPLE}
        value={text}
        onChange={(e) => setText(e.target.value)}
      />
      <p className="hint muted" id={hintId}>
        <Trans>
          One peer per line: an IP address and a port. Put IPv6 addresses in square brackets. For a peer on I2P, enter its address ending in .b32.i2p, without a
          port. Your blocklist, banned peers, network interfaces, and connection limits apply to these peers too. So does your proxy, except on I2P.
        </Trans>
      </p>
      {problem && (
        <p className="error-text" id={problemId} role="alert">
          {problem}
        </p>
      )}
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <div className="tracker-editor-buttons">
        <button type="submit" className="primary" disabled={busy || (read.peers.length === 0 && read.bad.length === 0)}>
          {busy ? <Trans>Connecting…</Trans> : <Trans>Add</Trans>}
        </button>
        <button type="button" onClick={close} disabled={busy}>
          <Trans>Close</Trans>
        </button>
      </div>
      {added.length > 0 && <AddedPeers peers={added} />}
    </form>
  );
}
