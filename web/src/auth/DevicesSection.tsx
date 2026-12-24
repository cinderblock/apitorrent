// Account → Paired devices: approve an app that asks to pair (by the code it shows), and
// list or remove the devices already paired. The desktop app opens `/pair#code=…` here.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { authApi } from "../api/client";
import type { DeviceInfo } from "../api/generated/DeviceInfo";
import type { DeviceRequestInfo } from "../api/generated/DeviceRequestInfo";
import type { TokenScope } from "../api/generated/TokenScope";
import { CopyableValue } from "../components/CopyableValue";
import { formatDateTime, formatUtc } from "../format";
import { useSpaceContext } from "../spaces/context";

type Change = (action: () => Promise<unknown>) => Promise<void>;

/** The code from a `/pair#code=ABCD-EFGH` link, if any. */
export function readPairCode(hash: string): string {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  return (params.get("code") ?? "").trim().slice(0, 32);
}

function When({ ms, empty = "–" }: { ms: number | null; empty?: string }) {
  if (ms === null) return <>{empty}</>;
  return (
    <>
      <time>{formatDateTime(ms)}</time> <small className="muted">{formatUtc(ms)}</small>
    </>
  );
}

interface Props {
  devices: DeviceInfo[];
  busy: boolean;
  change: Change;
  /** A code handed over by a `/pair` link, to look up at once. */
  initialCode: string;
}

export function DevicesSection({ devices, busy, change, initialCode }: Props) {
  const [code, setCode] = useState(initialCode);
  const [request, setRequest] = useState<DeviceRequestInfo | null>(null);
  const [scope, setScope] = useState<TokenScope>("full");
  const [account, setAccount] = useState(false);
  const [outcome, setOutcome] = useState<string | null>(null);
  const space = useSpaceContext();
  const ipWord = t`IP address`;
  const codeWord = t`pairing code`;
  const keyWord = t`server key code`;
  const spaces = space && space.spaces.length > 1 ? space.spaces : null;
  const spaceName = (id: number) => spaces?.find((s) => s.id === id)?.name ?? t`space ${id}`;

  function lookUp(e?: FormEvent) {
    e?.preventDefault();
    setOutcome(null);
    void change(async () => {
      setRequest(await authApi.deviceLookup(code));
    });
  }

  // A `/pair#code=…` link: look the code up once, straight away.
  const looked = useRef(false);
  useEffect(() => {
    if (looked.current || initialCode === "") return;
    looked.current = true;
    lookUp();
  }, [initialCode]);

  function decide(approve: boolean) {
    if (!request) return;
    void change(async () => {
      if (approve) await authApi.deviceApprove({ userCode: request.userCode, scope, account: account && scope === "full" });
      else await authApi.deviceDeny(request.userCode);
      setOutcome(
        approve
          ? t`${{ name: request.name }} is paired. It finishes signing in by itself within a few seconds.`
          : t`${{ name: request.name }} was refused.`,
      );
      setRequest(null);
      setCode("");
    });
  }

  return (
    <section className="account-section">
      <h3><Trans>Paired devices</Trans></h3>
      <p className="muted">
        <Trans>
          Apps that sign in as you, such as the apitorrent desktop app. To pair one, start pairing in the app, then enter the code it shows here (or open the link
          it offers). Each device can be removed on its own. Devices can&apos;t manage passkeys, passwords, tokens or other devices.
        </Trans>
      </p>
      <form className="inline-form" onSubmit={lookUp}>
        <input
          value={code}
          onChange={(e) => {
            setCode(e.target.value);
            setRequest(null);
          }}
          placeholder={t`Code from the app (ABCD-EFGH)`}
          aria-label={t`Pairing code from the app`}
          className="pairing-code"
          spellCheck={false}
          autoComplete="off"
        />
        <button type="submit" disabled={busy || code.trim() === ""}>
          <Trans>Look up</Trans>
        </button>
      </form>
      {request && (
        <div className="device-request" role="group" aria-label={t`Pairing request`}>
          <p>
            {request.ip ? (
              <Trans>
                <strong>{ph({ name: request.name })}</strong> <span className="muted">({ph({ platform: request.platform })})</span> asks to sign in as you from{" "}
                <CopyableValue value={request.ip} what={ipWord}>{ph({ ip: request.ip })}</CopyableValue>, showing the code <CopyableValue value={request.userCode} what={codeWord} valueClassName="key">{ph({ userCode: request.userCode })}</CopyableValue>.
              </Trans>
            ) : (
              <Trans>
                <strong>{ph({ name: request.name })}</strong> <span className="muted">({ph({ platform: request.platform })})</span> asks to sign in as you, showing
                the code <CopyableValue value={request.userCode} what={codeWord} valueClassName="key">{ph({ userCode: request.userCode })}</CopyableValue>.
              </Trans>
            )}
          </p>
          <p className="banner-warn">
            <Trans>Approve only if your own app shows this code right now. Someone who sends you a code is asking to use your account.</Trans>
          </p>
          {request.serverKeyCode ? (
            <p className="hint muted">
              <Trans>It will be bound to this server&apos;s key <CopyableValue value={request.serverKeyCode} what={keyWord} valueClassName="key">{ph({ serverKeyCode: request.serverKeyCode })}</CopyableValue>: if the server&apos;s key changes, pair it again.</Trans>
            </p>
          ) : (
            <p className="hint muted"><Trans>It isn&apos;t bound to a server key (it trusts the server through a certificate authority).</Trans></p>
          )}
          <div className="inline-form">
            <select value={scope} onChange={(e) => setScope(e.target.value as TokenScope)} aria-label={t`Access`}>
              <option value="full"><Trans>Full access</Trans></option>
              <option value="read"><Trans>Read only</Trans></option>
            </select>
            <label className="check">
              <input type="checkbox" checked={account && scope === "full"} disabled={scope !== "full"} onChange={(e) => setAccount(e.target.checked)} />
              <Trans>Also manage this account (open the web UI signed in, make API tokens)</Trans>
            </label>
            <button type="button" className="primary" disabled={busy} onClick={() => decide(true)}>
              <Trans>Approve</Trans>
            </button>
            <button type="button" disabled={busy} onClick={() => decide(false)}>
              <Trans>Refuse</Trans>
            </button>
          </div>
          {spaces && space && (
            <p className="hint muted">
              <Trans>It will work in <strong>{ph({ name: space.current.name })}</strong>, as tokens made here do.</Trans>
            </p>
          )}
        </div>
      )}
      {outcome && (
        <p className="ok-text" role="status">
          {outcome}
        </p>
      )}
      <table className="list">
        <thead>
          <tr>
            <th><Trans>Device</Trans></th>
            {spaces && <th><Trans>Space</Trans></th>}
            <th><Trans>Access</Trans></th>
            <th><Trans>Server key</Trans></th>
            <th><Trans>Paired</Trans></th>
            <th><Trans>Last used</Trans></th>
            <th />
          </tr>
        </thead>
        <tbody>
          {devices.map((d) => (
            <tr key={d.id}>
              <td>
                <bdi>{d.name}</bdi> <small className="muted">{d.platform}</small>
              </td>
              {spaces && <td>{d.space === null ? <span className="muted"><Trans>all its spaces</Trans></span> : spaceName(d.space)}</td>}
              <td>
                {d.scope === "full" ? t`Full` : t`Read only`}
                {d.account && <small className="muted"> <Trans>and account</Trans></small>}
              </td>
              <td>{d.serverKeyCode ? <CopyableValue value={d.serverKeyCode} what={keyWord} valueClassName="key" /> : <span className="muted"><Trans>not bound</Trans></span>}</td>
              <td>
                <When ms={d.createdAt} />
              </td>
              <td>
                <When ms={d.lastUsedAt} empty={t`never`} />
                {d.lastIp && <small className="muted"> <Trans>from <CopyableValue value={d.lastIp} what={ipWord}>{ph({ address: d.lastIp })}</CopyableValue></Trans></small>}
              </td>
              <td className="end">
                <button type="button" className="link danger-text" disabled={busy} onClick={() => void change(() => authApi.removeDevice(d.id))}>
                  <Trans>Remove</Trans>
                </button>
              </td>
            </tr>
          ))}
          {devices.length === 0 && (
            <tr>
              <td colSpan={spaces ? 7 : 6} className="muted">
                <Trans>No paired devices.</Trans>
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </section>
  );
}
