// Where the web UI and API listen: as the server was started, or on interfaces chosen here.
// Unlike the other settings it applies by its own button, and a change that takes away the
// address this page came from is undone unless it is confirmed from a new one.

import { ph, t } from "@lingui/core/macro";
import { Plural, Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { WebNetwork } from "../api/generated/WebNetwork";
import type { WebTrial } from "../api/generated/WebTrial";
import { ChoiceCards, Note, SettingCard, ToggleRow, type Choice } from "./controls";
import { stateWords } from "./networks";

type Whose = "started" | "chosen";

export function WebNetworkCard({ web, interfaces, reload, lost }: { web: WebNetwork; interfaces: readonly NetworkInterface[]; reload: () => void; lost: boolean }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (change: () => Promise<WebNetwork>) => {
    setBusy(true);
    setError(null);
    try {
      await change();
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setBusy(false);
      reload();
    }
  };
  return (
    <WebNetworkView
      web={web}
      interfaces={interfaces}
      lost={lost}
      busy={busy}
      error={error}
      onChoose={(names) => run(() => api.setWebNetwork(names))}
      onUndo={() => void run(() => api.undoWebNetwork())}
    />
  );
}

/** Whether two choices are the same; the order says nothing. */
export function sameChoice(a: readonly string[] | null, b: readonly string[] | null): boolean {
  if (a === null || b === null) return a === b;
  return a.length === b.length && a.every((n) => b.includes(n));
}

export function WebNetworkView({
  web,
  interfaces,
  lost,
  busy,
  error,
  onChoose,
  onUndo,
}: {
  web: WebNetwork;
  interfaces: readonly NetworkInterface[];
  /** The server can't be reached any more. */
  lost: boolean;
  busy: boolean;
  error: string | null;
  /** Resolves to whether it was made. */
  onChoose: (names: string[] | null) => Promise<boolean>;
  onUndo: () => void;
}) {
  // What is picked here and not applied yet; undefined: nothing.
  const [draft, setDraft] = useState<string[] | null | undefined>(undefined);
  const value = draft === undefined ? web.interfaces : draft;
  const changed = !sameChoice(value, web.interfaces);
  const started = web.started.join(", ");
  const options: Choice<Whose>[] = [
    { value: "started", label: t`As the server was started`, description: started },
    { value: "chosen", label: t`Only these interfaces`, description: t`The server itself can always open the web UI, at 127.0.0.1.` },
  ];
  // One that was chosen stays in the list while it isn't there.
  const names = [...interfaces.map((i) => i.name), ...(value ?? []).filter((n) => !interfaces.some((i) => i.name === n))];
  if (web.trial) {
    return (
      <Card>
        <TrialNote trial={web.trial} lost={lost} busy={busy} onUndo={onUndo} />
        {error && <p className="error-text">{said(error)}</p>}
      </Card>
    );
  }
  return (
    <Card
      footer={
        changed && (
          <div className="actions">
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => void onChoose(value).then((made) => made && setDraft(undefined))}
            >
              <Trans>Change now</Trans>
            </button>
            <button type="button" disabled={busy} onClick={() => setDraft(undefined)}>
              <Trans>Cancel</Trans>
            </button>
          </div>
        )
      }
    >
      <ChoiceCards
        label={t`Network interfaces of the web UI`}
        columns={2}
        value={value === null ? "started" : "chosen"}
        options={options}
        onChange={(whose) => setDraft(whose === "started" ? null : (web.interfaces ?? []))}
      />
      {value !== null && web.thisMachineOnly && (
        <Note tone="warn">
          <Trans>
            This server uses plain HTTP, which others on the network could read, so only the server itself can open the web UI. To choose interfaces, start the server with HTTPS or behind a trusted proxy.
          </Trans>
        </Note>
      )}
      {value !== null &&
        names.map((name) => (
          <ToggleRow
            key={name}
            label={name}
            description={stateWords(name, undefined, interfaces)?.text}
            checked={value.includes(name)}
            disabled={web.thisMachineOnly && !value.includes(name)}
            onChange={(on) => setDraft(on ? [...value, name] : value.filter((n) => n !== name))}
          />
        ))}
      {!changed && web.listening.length > 0 && (
        <div className="s-row s-state">
          <div className="s-row-desc" role="status">
            <Trans>Reachable at {ph({ addresses: web.listening.join(", ") })}</Trans>
          </div>
        </div>
      )}
      {web.problems.map((p) => (
        <p key={p} className="error-text">
          {said(p)}
        </p>
      ))}
      {error && <p className="error-text">{said(error)}</p>}
    </Card>
  );
}

function Card({ children, footer }: { children: React.ReactNode; footer?: React.ReactNode }) {
  return (
    <SettingCard id="card-web" title={t`Web UI`} description={<Trans>Which network interfaces the web UI and API can be opened through.</Trans>} footer={footer}>
      {children}
    </SettingCard>
  );
}

function TrialNote({ trial, lost, busy, onUndo }: { trial: WebTrial; lost: boolean; busy: boolean; onUndo: () => void }) {
  const left = useCountdown(trial);
  const links = trial.links.map((href) => (
    <li key={href}>
      <a href={href} target="_blank" rel="noreferrer">
        {href.split("#")[0]!.replace(/\/keep-network$/, "")}
      </a>
    </li>
  ));
  if (lost) {
    return (
      <Note>
        <p>
          <Trans>This address no longer opens the web UI. Use a new one:</Trans>
        </p>
        <ul>{links}</ul>
      </Note>
    );
  }
  return (
    <Note tone="warn">
      <p>
        <Trans>
          To keep the change, open one of these links within <Plural value={left} one="# second" other="# seconds" />. Otherwise it is undone, so you can&apos;t lock yourself out.
        </Trans>
      </p>
      <ul>{links}</ul>
      <div className="actions">
        <button type="button" disabled={busy} onClick={onUndo}>
          <Trans>Undo now</Trans>
        </button>
      </div>
    </Note>
  );
}

/** The seconds left, counted from what the server last said: its clock may differ. */
function useCountdown({ secondsLeft, links }: WebTrial): number {
  const [left, setLeft] = useState(secondsLeft);
  const id = links.join();
  useEffect(() => {
    setLeft(secondsLeft);
    const timer = setInterval(() => setLeft((s) => Math.max(0, s - 1)), 1000);
    return () => clearInterval(timer);
  }, [secondsLeft, id]);
  return left;
}
