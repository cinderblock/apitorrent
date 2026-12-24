// How the connections to the proxy and to the I2P router go: like torrents, over an interface
// (or through a proxy) of their own, or wherever the system sends them.

import { t } from "@lingui/core/macro";
import { useRef, type ReactNode } from "react";

import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { ProxyType } from "../api/generated/ProxyType";
import type { ProxyWay } from "../api/generated/ProxyWay";
import type { RouterProxy } from "../api/generated/RouterProxy";
import type { RouterWay } from "../api/generated/RouterWay";
import { AmountInput, ChoiceCards, SettingRow, ToggleRow, type Choice } from "./controls";
import { offered } from "./networks";
import { ProxyPassword } from "./ProxyPassword";
import { newRouterProxy } from "./ways";

type Via = ProxyWay["via"];

/** The choice itself, under its own words. */
function WayChoice({ label, description, value, options, onChange, children }: { label: string; description: string; value: Via; options: readonly Choice<Via>[]; onChange: (v: Via) => void; children?: ReactNode }) {
  return (
    <>
      <div className="s-row s-way-head">
        <div className="s-row-text">
          <div className="s-row-label">{label}</div>
          <div className="s-row-desc">{description}</div>
        </div>
      </div>
      <ChoiceCards label={label} columns={3} value={value} options={options} onChange={onChange} />
      {value === "own" && <div className="s-nested">{children}</div>}
    </>
  );
}

/** One interface: those there are, or a name typed. Null is for "any", where that is a choice. */
function InterfacePick<T extends string | null>({
  id,
  description,
  value,
  any,
  interfaces,
  onChange,
}: {
  id: string;
  description: string;
  value: T;
  /** What null is called; undefined when an interface has to be chosen. */
  any?: string;
  interfaces: readonly NetworkInterface[];
  onChange: (name: string | null) => void;
}) {
  const choices: { name: string | null; label: string; addresses: string }[] = offered(interfaces, []).map((i) => ({ name: i.name, label: i.name, addresses: i.addresses.join(", ") }));
  if (any !== undefined) choices.unshift({ name: null, label: any, addresses: "" });
  return (
    <SettingRow label={t`Network interface`} description={description} htmlFor={id} wide>
      {choices.length > 0 && (
        <div className="s-net-offers">
          {choices.map((c) => (
            <button key={c.name ?? ""} type="button" aria-pressed={c.name === value} onClick={() => onChange(c.name)}>
              <strong>{c.label}</strong> {c.addresses && <span className="muted">{c.addresses}</span>}
            </button>
          ))}
        </div>
      )}
      <input
        id={id}
        className="s-text"
        value={value ?? ""}
        placeholder={t`Or type a name, such as wg0`}
        spellCheck={false}
        autoCapitalize="off"
        autoComplete="off"
        onChange={(e) => onChange(e.target.value === "" && any !== undefined ? null : e.target.value)}
      />
    </SettingRow>
  );
}

/** Going back to "Its own" finds what was there. */
function useOwn<W extends { via: Via }>(way: W, fresh: Extract<W, { via: "own" }>): Extract<W, { via: "own" }> {
  const last = useRef(fresh);
  if (way.via === "own") last.current = way as Extract<W, { via: "own" }>;
  return last.current;
}

export function ProxyWayFields({ value: way, interfaces, onChange }: { value: ProxyWay; interfaces: readonly NetworkInterface[]; onChange: (v: ProxyWay) => void }) {
  const own = useOwn<ProxyWay>(way, { via: "own", interface: "" });
  const options: Choice<Via>[] = [
    { value: "asTorrents", label: t`Same as torrents`, description: t`Over the network interfaces chosen for torrents.` },
    { value: "own", label: t`Its own`, description: t`Over a network interface chosen for this connection.` },
    { value: "direct", label: t`Direct`, description: t`Over whichever interface the system picks, whatever is chosen for torrents. Use this for a proxy on this server or your own network.` },
  ];
  return (
    <WayChoice
      label={t`Connection to the proxy`}
      description={t`This is only about reaching the proxy itself. Torrents still wait while the interfaces chosen for them are down.`}
      value={way.via}
      options={options}
      onChange={(via) => onChange(via === "own" ? own : { via })}
    >
      <InterfacePick
        id="s-proxy-way"
        description={t`While this interface is down, everything that uses the proxy waits.`}
        value={own.interface}
        interfaces={interfaces}
        onChange={(name) => onChange({ via: "own", interface: name ?? "" })}
      />
    </WayChoice>
  );
}

const TYPES: readonly { value: ProxyType; label: string }[] = [
  { value: "socks5", label: "SOCKS5" },
  { value: "http", label: "HTTP" },
  { value: "socks4", label: "SOCKS4" },
];

export function RouterWayFields({ value: way, interfaces, onChange }: { value: RouterWay; interfaces: readonly NetworkInterface[]; onChange: (v: RouterWay) => void }) {
  const own = useOwn<RouterWay>(way, { via: "own", interface: null, proxy: null });
  const set = (patch: Partial<typeof own>) => onChange({ ...own, ...patch });
  const proxy = useRef<RouterProxy>(newRouterProxy());
  if (own.proxy) proxy.current = own.proxy;
  const p = proxy.current;
  const setProxy = (patch: Partial<RouterProxy>) => set({ proxy: { ...p, ...patch } });
  const options: Choice<Via>[] = [
    { value: "asTorrents", label: t`Same as torrents`, description: t`Over the interfaces chosen for torrents, and through the proxy if peer connections use it.` },
    { value: "own", label: t`Its own`, description: t`Over an interface, through a proxy, or both, chosen for this connection.` },
    { value: "direct", label: t`Direct`, description: t`Over whichever interface the system picks, without a proxy, whatever is chosen for torrents. Use this for a router on your own network.` },
  ];
  return (
    <WayChoice
      label={t`Connection to the router`}
      description={t`This is only about reaching the router. How the router connects to I2P is set in the router.`}
      value={way.via}
      options={options}
      onChange={(via) => onChange(via === "own" ? own : { via })}
    >
      <InterfacePick
        id="s-i2p-way"
        description={own.interface === null ? t`The server's operating system picks the interface, as it does for any other program.` : t`While this interface is down, torrents on I2P wait.`}
        value={own.interface}
        any={t`Any interface`}
        interfaces={interfaces}
        onChange={(name) => set({ interface: name })}
      />
      <ToggleRow label={t`Use a proxy for this connection`} description={t`It is separate from the one under Proxy.`} checked={own.proxy !== null} onChange={(on) => set({ proxy: on ? p : null })}>
        <SettingRow label={t`Proxy type`}>
          <div className="segmented" role="radiogroup" aria-label={t`Proxy type`}>
            {TYPES.map((o) => (
              <button key={o.value} type="button" role="radio" aria-checked={o.value === p.type} className={o.value === p.type ? "active" : undefined} onClick={() => setProxy({ type: o.value })}>
                {o.label}
              </button>
            ))}
          </div>
        </SettingRow>
        <SettingRow label={t`Host`} description={t`The proxy's name or address`} htmlFor="s-i2p-proxy-host">
          <input id="s-i2p-proxy-host" className="s-text" value={p.host} placeholder="proxy.example.com" spellCheck={false} autoComplete="off" onChange={(e) => setProxy({ host: e.target.value })} />
        </SettingRow>
        <SettingRow label={t`Port`} htmlFor="s-i2p-proxy-port">
          <AmountInput id="s-i2p-proxy-port" value={p.port} max={65535} placeholder="1080" onChange={(port) => setProxy({ port })} />
        </SettingRow>
        <SettingRow label={t`Username`} description={t`Empty for a proxy without one`} htmlFor="s-i2p-proxy-user">
          <input id="s-i2p-proxy-user" className="s-text" value={p.username} spellCheck={false} autoComplete="off" onChange={(e) => setProxy({ username: e.target.value })} />
        </SettingRow>
        {p.type !== "socks4" && <ProxyPassword id="s-i2p-proxy-pass" value={p} onChange={setProxy} />}
      </ToggleRow>
    </WayChoice>
  );
}
