// The networks a torrent is on: the Internet, I2P, or both.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { TorrentNetwork } from "../api/generated/TorrentNetwork";
import { describeError } from "../auth/flow";
import { BOTH_WARNING, LEAVING_I2P_WARNING, networkLabel, TORRENT_NETWORKS } from "./torrentNetwork";

function NetworkChoice({ value, onChange, disabled }: { value: TorrentNetwork; onChange: (v: TorrentNetwork) => void; disabled: boolean }) {
  const name = useId();
  return (
    <>
      <div className="network-choice" role="radiogroup" aria-label={t`Network`}>
        {TORRENT_NETWORKS.map((n) => (
          <label key={n.value} className="check">
            <input type="radio" name={name} checked={value === n.value} disabled={disabled} onChange={() => onChange(n.value)} />
            <span>
              {n.label} <small className="muted">{n.description}</small>
            </span>
          </label>
        ))}
      </div>
      {value === "both" && <p className="network-warning">{BOTH_WARNING}</p>}
    </>
  );
}

export function NetworkEditor({ id, network, readOnly, refetch }: { id: string; network: TorrentNetwork; readOnly: boolean; refetch: () => void }) {
  const [picked, setPicked] = useState<TorrentNetwork | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (picked === null) {
    return (
      <span className="inline-edit">
        <span>{networkLabel(network)}</span>
        {!readOnly && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setError(null);
              setPicked(network);
            }}
          >
            <Trans>Change</Trans>
          </button>
        )}
      </span>
    );
  }
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.setNetwork(id, picked);
      setPicked(null);
      refetch();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="move-editor"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <NetworkChoice value={picked} onChange={setPicked} disabled={busy} />
      {network === "i2p" && picked !== "i2p" && <p className="network-warning">{LEAVING_I2P_WARNING}</p>}
      {picked === "i2p" && network !== "i2p" && (
        <p className="hint muted">
          <Trans>This closes the torrent&apos;s Internet connections. Peers and trackers that have already seen your IP address may remember it.</Trans>
        </p>
      )}
      <span className="inline-edit">
        <button type="submit" disabled={busy || picked === network}>
          <Trans>Save</Trans>
        </button>
        <button type="button" onClick={() => setPicked(null)} disabled={busy}>
          <Trans>Cancel</Trans>
        </button>
      </span>
      {error && <p className="error-text">{said(error)}</p>}
    </form>
  );
}
