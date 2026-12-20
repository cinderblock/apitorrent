// The network interface torrent traffic is bound to: one of the server's, or one typed by
// name that isn't there now. Below it, how the interface that is saved is doing.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { BindSettings } from "../api/generated/BindSettings";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { UNNAMED, bindLines, offered } from "./bind";
import { ChoiceCards, ListInput, Note, SettingCard, SettingRow, type Choice } from "./controls";
import type { DraftProps } from "./ServerSections";

/** How often the interfaces and the state are read while the card is open. */
const POLL_MS = 3000;

/** The choice for an interface that isn't offered, typed by name. */
const OTHER = UNNAMED;

export function BindCard({ draft, saved, update, serverAdmin }: DraftProps) {
  const [interfaces, setInterfaces] = useState<readonly NetworkInterface[]>([]);
  const [status, setStatus] = useState<NetworkStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const savedName = saved.bind.interface;
  useEffect(() => {
    let alive = true;
    const load = () => {
      const all = serverAdmin ? api.networkInterfaces() : Promise.resolve([]);
      Promise.all([all, api.stats()]).then(
        ([found, stats]) => {
          if (!alive) return;
          setInterfaces(found);
          setStatus(stats.network);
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
  }, [savedName, serverAdmin]);
  return (
    <BindFields
      value={draft.bind}
      savedName={savedName}
      onChange={(bind) => update({ bind })}
      interfaces={interfaces}
      status={status}
      error={error}
    />
  );
}

/** The card itself, from what the server said. */
export function BindFields({
  value: b,
  savedName,
  onChange,
  interfaces,
  status,
  error = null,
}: {
  value: BindSettings;
  /** The interface as saved. */
  savedName: string;
  onChange: (v: BindSettings) => void;
  interfaces: readonly NetworkInterface[];
  /** How the saved interface is doing; null without one. */
  status: NetworkStatus | null;
  error?: string | null;
}) {
  // Typing a name that happens to be offered doesn't end the typing.
  const [typing, setTyping] = useState(false);
  const shown = offered(interfaces, savedName);
  const listed = b.interface === "" || shown.some((i) => i.name === b.interface);
  // Saved, but not there now: it keeps its own card.
  const gone = savedName !== "" && !shown.some((i) => i.name === savedName);
  const other = typing || (!listed && !(gone && b.interface === savedName));
  const options: Choice<string>[] = [
    { value: "", label: t`Any interface`, description: t`The server picks the connection, as it does for any other program.` },
    ...shown.map((i) => ({
      value: i.name,
      label: i.name,
      description: !i.up ? t`Down now` : i.addresses.length === 0 ? t`No IP address now` : i.addresses.join(", "),
    })),
    ...(gone ? [{ value: savedName, label: savedName, description: t`Not found now` }] : []),
    { value: OTHER, label: t`Another interface`, description: t`Type the name of one that isn't listed, such as a VPN that isn't connected.` },
  ];
  const bound = b.interface !== "";
  return (
    <SettingCard
      title={t`Network interface`}
      description={
        <Trans>
          Keep torrent traffic on one network interface, such as a VPN's. While that interface is down or missing, torrents stop instead of using another interface. They resume by themselves when it is available again.
        </Trans>
      }
    >
      <ChoiceCards
        label={t`Network interface`}
        columns={2}
        value={other ? OTHER : b.interface}
        options={options}
        onChange={(name) => {
          setTyping(name === OTHER);
          onChange({ ...b, interface: name });
        }}
      />
      {other && (
        <SettingRow label={t`Interface name`} description={t`The name the server's operating system shows, such as wg0 or tun0`} htmlFor="s-bind-name">
          <input
            id="s-bind-name"
            className="s-text"
            value={b.interface.trimStart()}
            placeholder="wg0"
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => onChange({ ...b, interface: e.target.value.trimStart() || UNNAMED })}
          />
        </SettingRow>
      )}
      {bound && (
        <SettingRow
          label={t`DNS servers`}
          description={t`These turn the names of trackers and websites into IP addresses, through this interface. Leave empty to use the ones the server has for it.`}
          htmlFor="s-bind-dns"
        >
          <ListInput id="s-bind-dns" value={b.dns} placeholder={t`For example: 10.2.0.1`} onChange={(dns) => onChange({ ...b, dns })} />
        </SettingRow>
      )}
      {status && status.interface === savedName && <BindState status={status} />}
      {error && <p className="error-text">{error}</p>}
      {bound && (
        <Note>
          <Trans>
            These use the interface: peers, the DHT, local discovery, trackers, web seeds, DNS lookups, port forwarding (NAT-PMP only, not UPnP), the blocklist download, what
            plugins fetch from the internet, and the connection to a proxy. The web UI, its HTTPS certificate, update checks, and imports from other clients don't use it, so you can
            still reach apitorrent while the interface is down.
          </Trans>
        </Note>
      )}
    </SettingCard>
  );
}

function BindState({ status }: { status: NetworkStatus }) {
  const { text, problem } = bindLines(status);
  return (
    <div className="s-row s-state">
      <div className="s-row-text" role="status">
        {problem && <div className="error-text">{problem}</div>}
        {text.map((line) => (
          <div key={line} className="s-row-desc">
            {line}
          </div>
        ))}
      </div>
    </div>
  );
}
