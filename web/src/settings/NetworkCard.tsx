// The network interfaces torrent traffic may use: any, or a list in order of preference, each
// a main one or a backup. Beside each, how it is doing.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { NetworkChoice } from "../api/generated/NetworkChoice";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkOverview } from "../api/generated/NetworkOverview";
import type { NetworkSettings } from "../api/generated/NetworkSettings";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { AmountInput, ChoiceCards, ListInput, Note, SettingCard, SettingRow, ToggleRow, type Choice } from "./controls";
import { interfaceLines, networkSummary, newChoice, offered, stateWords } from "./networks";
import { RoutesCard } from "./RoutesCard";
import { waysChanged } from "./routes";
import type { DraftProps } from "./ServerSections";
import { WebNetworkCard } from "./WebNetworkCard";

/** How often the interfaces and their state are read while the card is open. */
const POLL_MS = 3000;

/** The server's interfaces and their state, kept up to date. Only server admins may ask. */
export function useNetworkOverview(allowed: boolean): { overview: NetworkOverview | null; error: string | null; reload: () => void } {
  const [overview, setOverview] = useState<NetworkOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Counted, so that `reload` asks at once and starts the wait again.
  const [asked, setAsked] = useState(0);
  const reload = useCallback(() => setAsked((n) => n + 1), []);
  useEffect(() => {
    if (!allowed) return;
    let alive = true;
    const load = () => {
      api.network().then(
        (found) => {
          if (!alive) return;
          setOverview(found);
          setError(null);
        },
        (e: unknown) => alive && setError(e instanceof Error ? e.message : String(e)),
      );
    };
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [allowed, asked]);
  return { overview, error, reload };
}

/** Which way everything goes, which interfaces torrents use, and which the web UI. */
export function NetworkCards({ draft, saved, update, overview, error, reload }: DraftProps & ReturnType<typeof useNetworkOverview>) {
  return (
    <>
      {overview && <RoutesCard overview={overview} unsaved={waysChanged(draft, saved)} />}
      <NetworkCard draft={draft} update={update} overview={overview} error={error} />
      {overview?.web && <WebNetworkCard web={overview.web} interfaces={overview.interfaces} reload={reload} lost={error !== null} />}
    </>
  );
}

function NetworkCard({ draft, update, overview, error }: Pick<DraftProps, "draft" | "update"> & { overview: NetworkOverview | null; error: string | null }) {
  return (
    <SettingCard
      id="card-interfaces"
      title={t`Network interfaces`}
      description={
        <Trans>
          Keep torrent traffic on the network interfaces you choose, such as a VPN&apos;s. While none of them can be used, torrents stop instead of using another. They resume by themselves when one is available
          again.
        </Trans>
      }
    >
      <NetworkFields value={draft.networks} onChange={(networks) => update({ networks })} interfaces={overview?.interfaces ?? []} statuses={overview?.server ?? []} error={error} />
      {draft.networks.interfaces.length > 0 && (
        <Note>
          <Trans>
            These use the interfaces: peers, the DHT, local discovery, trackers, web seeds, DNS lookups, port forwarding (NAT-PMP only, not UPnP), the blocklist download, and what
            plugins fetch from the internet. So do the connections to a proxy and to an I2P router on another computer, unless you choose another way for them below. The web UI, its HTTPS certificate, update checks, and imports from other clients don&apos;t use them, so
            you can still reach apitorrent while the interfaces are down.
          </Trans>
        </Note>
      )}
    </SettingCard>
  );
}

type Mode = "any" | "only";

/** The list and its switch, from what the server said. */
export function NetworkFields({
  value,
  onChange,
  interfaces,
  statuses,
  error = null,
  initialOpen = [],
}: {
  value: NetworkSettings;
  onChange: (v: NetworkSettings) => void;
  /** The server's interfaces; empty when they aren't known. */
  interfaces: readonly NetworkInterface[];
  /** How the saved interfaces are doing. */
  statuses: readonly NetworkStatus[];
  error?: string | null;
  initialOpen?: readonly number[];
}) {
  const list = value.interfaces;
  const setList = (next: NetworkChoice[]) => onChange({ ...value, interfaces: next });
  // Which are open, by position.
  const [open, setOpen] = useState<ReadonlySet<number>>(new Set(initialOpen));
  // What the list was before "Any interface" was picked, to come back to.
  const before = useRef<NetworkChoice[]>([]);
  const modes: Choice<Mode>[] = [
    { value: "any", label: t`Any interface`, description: t`The server picks the connection, as it does for any other program.` },
    { value: "only", label: t`Only these interfaces`, description: t`Torrents use every main interface at once, and a backup only while no main one can be used.` },
  ];
  const pick = (mode: Mode) => {
    if (mode === "any") {
      before.current = list;
      setList([]);
    } else if (list.length === 0) {
      setList(before.current.length > 0 ? before.current : [newChoice()]);
    }
  };
  const move = (i: number, by: number) => {
    const next = [...list];
    [next[i], next[i + by]] = [next[i + by]!, next[i]!];
    setList(next);
    setOpen((s) => new Set([...s].map((x) => (x === i ? i + by : x === i + by ? i : x))));
  };
  const remove = (i: number) => {
    const next = list.filter((_, j) => j !== i);
    // An empty list would mean any interface, which is for the choice above to say.
    setList(next.length > 0 ? next : [newChoice()]);
    setOpen((s) => new Set([...s].filter((x) => x !== i).map((x) => (x > i ? x - 1 : x))));
  };
  const free = offered(interfaces, list);
  const saved = (c: NetworkChoice) => statuses.find((s) => s.interface === c.interface);
  const summary = networkSummary(statuses);
  return (
    <>
      <ChoiceCards label={t`Network interfaces`} columns={2} value={list.length > 0 ? "only" : "any"} options={modes} onChange={pick} />
      {list.map((c, i) => (
        <InterfaceEditor
          key={i}
          index={i}
          count={list.length}
          choice={c}
          status={saved(c)}
          interfaces={interfaces}
          free={free}
          open={open.has(i)}
          onToggle={() => setOpen((s) => (s.has(i) ? new Set([...s].filter((x) => x !== i)) : new Set([...s, i])))}
          onChange={(patch) => setList(list.map((o, j) => (j === i ? { ...o, ...patch } : o)))}
          onMove={(by) => move(i, by)}
          onRemove={() => remove(i)}
        />
      ))}
      {list.length > 0 && list.every((c) => c.interface.trim() !== "") && (
        <div className="s-row">
          <button type="button" onClick={() => setList([...list, newChoice()])}>
            <Trans>+ Add interface</Trans>
          </button>
        </div>
      )}
      {(list.length > 1 || value.privateOnAll) && (
        <ToggleRow
          label={t`Private torrents use every main interface`}
          description={t`Off: a private torrent uses one IP address at a time, from the first main interface in the list that works. Some private trackers don't allow an account to use several IP addresses at once.`}
          checked={value.privateOnAll}
          onChange={(privateOnAll) => onChange({ ...value, privateOnAll })}
        />
      )}
      {summary && (
        <div className="s-row s-state">
          <div className={summary.problem ? "error-text" : "s-row-desc"} role="status">
            {said(summary.text)}
          </div>
        </div>
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </>
  );
}

function InterfaceEditor({
  index,
  count,
  choice: c,
  status,
  interfaces,
  free,
  open,
  onToggle,
  onChange,
  onMove,
  onRemove,
}: {
  index: number;
  count: number;
  choice: NetworkChoice;
  /** How it is doing, when it is saved. */
  status: NetworkStatus | undefined;
  interfaces: readonly NetworkInterface[];
  /** What can still be added. */
  free: readonly NetworkInterface[];
  open: boolean;
  onToggle: () => void;
  onChange: (patch: Partial<NetworkChoice>) => void;
  onMove: (by: -1 | 1) => void;
  onRemove: () => void;
}) {
  // Typing a name that happens to be offered doesn't end the typing.
  const [typing, setTyping] = useState(c.interface.trim() === "");
  const p = `s-net-${index}`;
  const name = c.interface;
  if (typing || name.trim() === "") {
    return (
      <div className="s-group s-watch s-net">
        <SettingRow label={t`Which interface?`} description={t`Choose one, or type the name the server's operating system shows, such as wg0 or tun0. It may be one that isn't there now.`} htmlFor={`${p}-name`} wide>
          {free.length > 0 && (
            <div className="s-net-offers">
              {free.map((i) => (
                <button
                  key={i.name}
                  type="button"
                  onClick={() => {
                    setTyping(false);
                    onChange({ interface: i.name });
                  }}
                >
                  <strong dir="auto">{i.name}</strong> <span className="muted">{i.addresses.join(", ")}</span>
                </button>
              ))}
            </div>
          )}
          <div className="s-add">
            <input
              id={`${p}-name`}
              className="s-text"
              value={name}
              placeholder="wg0"
              spellCheck={false}
              autoCapitalize="off"
              autoComplete="off"
              onChange={(e) => {
                setTyping(true);
                onChange({ interface: e.target.value.trimStart() });
              }}
              onKeyDown={(e) => {
                if (e.key !== "Enter") return;
                // A space's settings are a form, which this mustn't send yet.
                e.preventDefault();
                if (name.trim() !== "") setTyping(false);
              }}
            />
            <button type="button" disabled={name.trim() === ""} onClick={() => setTyping(false)}>
              <Trans>Use this name</Trans>
            </button>
            {count > 1 && (
              <button type="button" onClick={onRemove}>
                <Trans>Cancel</Trans>
              </button>
            )}
          </div>
        </SettingRow>
      </div>
    );
  }
  const state = stateWords(name, status, interfaces);
  const { text, problem } = status ? interfaceLines(status) : { text: [], problem: null };
  return (
    <div className={`s-group s-watch s-net${open ? " open" : ""}`}>
      <div className="s-group-head">
        <button type="button" className="s-group-toggle" aria-expanded={open} aria-controls={open ? `${p}-body` : undefined} onClick={onToggle}>
          <span className="s-chevron" aria-hidden="true">
            ›
          </span>
          <span className="s-group-name" dir="auto">{name}</span>
          {state && <span className={state.problem ? "error-text" : "muted"}>{said(state.text)}</span>}
        </button>
        <div className="s-net-actions">
          <RolePicker name={name} backup={c.backup} onChange={(backup) => onChange({ backup })} />
          {count > 1 && (
            <>
              <button type="button" aria-label={t`Move ${name} up`} disabled={index === 0} onClick={() => onMove(-1)}>
                ↑
              </button>
              <button type="button" aria-label={t`Move ${name} down`} disabled={index === count - 1} onClick={() => onMove(1)}>
                ↓
              </button>
            </>
          )}
          <button type="button" aria-label={t`Remove ${name}`} onClick={onRemove}>
            <Trans>Remove</Trans>
          </button>
        </div>
      </div>
      {(problem !== null || open) && (
        <Lines problem={problem}>
          {open &&
            text.map((line) => (
              <div key={line} className="muted">
                {line}
              </div>
            ))}
        </Lines>
      )}
      {open && (
        <div className="s-card-body s-net-body" id={`${p}-body`}>
          <SettingRow
            label={t`DNS servers`}
            description={t`These turn the names of trackers and websites into IP addresses, through this interface. Leave empty to use the ones the server has for it.`}
            htmlFor={`${p}-dns`}
          >
            <ListInput id={`${p}-dns`} value={c.dns} placeholder={t`For example: 10.2.0.1`} onChange={(dns) => onChange({ dns })} />
          </SettingRow>
          <SettingRow
            label={t`Peer port`}
            description={t`For an interface with its own forwarded port, as some VPN providers assign. Leave empty to use the server's peer port.`}
            htmlFor={`${p}-port`}
          >
            <AmountInput id={`${p}-port`} value={c.peerPort} max={65535} placeholder={t`Same as the server's`} onChange={(peerPort) => onChange({ peerPort })} />
          </SettingRow>
        </div>
      )}
    </div>
  );
}

function Lines({ problem, children }: { problem: string | null; children: ReactNode }) {
  return (
    <div className="s-watch-state">
      {problem !== null && <div className="error-text">{said(problem)}</div>}
      {children}
    </div>
  );
}

function RolePicker({ name, backup, onChange }: { name: string; backup: boolean; onChange: (backup: boolean) => void }) {
  const roles = [
    { value: false, label: t`Main` },
    { value: true, label: t`Backup` },
  ];
  return (
    <div className="segmented" role="radiogroup" aria-label={t`How ${name} is used`}>
      {roles.map((r) => (
        <button key={r.label} type="button" role="radio" aria-checked={r.value === backup} className={r.value === backup ? "active" : undefined} onClick={() => onChange(r.value)}>
          {r.label}
        </button>
      ))}
    </div>
  );
}
