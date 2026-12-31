// A list of addresses to edit: none of them is special, and each may say when it is used and what
// large files come over.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import type { ReactNode } from "react";

import type { MediaAddress } from "../api/generated/MediaAddress";
import { MOST_ADDRESSES, SYSTEM_PROXY, address, proxyChoice } from "./addresses";
import { AmountInput } from "./controls";

/** Explains the list, for the description of its setting. */
export function AddressHelp({ value }: { value: readonly MediaAddress[] }) {
  return (
    <>
      <Trans>Add every address that reaches the server, such as its direct address and a relay (a reverse proxy). The API token is sent to each, so only add addresses you trust.</Trans>
      {value.length > 1 && (
        <>
          {" "}
          <Trans>Lower priority numbers are tried first (for example, 1 before 2). Addresses without a number come last. If several share the same priority, large files use the fastest.</Trans>
        </>
      )}
      {value.some((a) => a.proxy !== null) && (
        <>
          {" "}
          <Trans>An address with a proxy uses only TCP. &quot;System&quot; uses the proxy set on the computer that connects (not your browser), and connects directly if none is set there.</Trans>
        </>
      )}
    </>
  );
}

/** One of a few, as buttons. */
function Choice<T extends string>({ id, label, value, choices, onChange }: { id: string; label: ReactNode; value: T; choices: readonly (readonly [T, ReactNode])[]; onChange: (v: T) => void }) {
  return (
    <div>
      <span id={id}>{label}</span>
      <div className="segmented" role="radiogroup" aria-labelledby={id}>
        {choices.map(([v, words]) => (
          <button key={v} type="button" role="radio" aria-checked={v === value} className={v === value ? "active" : ""} onClick={() => onChange(v)}>
            {words}
          </button>
        ))}
      </div>
    </div>
  );
}

export function AddressList({
  id,
  value,
  proxies,
  onChange,
}: {
  id: string;
  value: readonly MediaAddress[];
  /** Whether whoever gets the list knows about proxies. */
  proxies: boolean;
  onChange: (v: MediaAddress[]) => void;
}) {
  const several = value.length > 1;
  const set = (i: number, patch: Partial<MediaAddress>) => onChange(value.map((a, j) => (i === j ? { ...a, ...patch } : a)));
  return (
    <div className="s-addresses">
      {value.map((a, i) => {
        const number = i + 1;
        const proxy = proxyChoice(a.proxy);
        return (
          // oxlint-disable-next-line react/no-array-index-key -- a row has nothing else to be known by
          <div key={i} className="s-address" role="group" aria-label={t`Address ${number}`}>
            <div className="s-address-line">
              <input
                id={i === 0 ? id : undefined}
                className="s-text"
                type="text"
                inputMode="url"
                aria-label={t`Address ${number}`}
                value={a.url}
                placeholder={i === 0 ? "https://seedbox.example.org" : "https://relay.example.org"}
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                onChange={(e) => set(i, { url: e.target.value })}
              />
              {several && (
                <button type="button" className="link" aria-label={a.url ? t`Remove ${{ name: a.url }}` : t`Remove address ${number}`} onClick={() => onChange(value.filter((_, j) => i !== j))}>
                  <Trans>Remove</Trans>
                </button>
              )}
            </div>
            <div className="s-address-more">
              {several && (
                <label>
                  <Trans>Priority</Trans>
                  <AmountInput value={a.priority ?? 0} max={65535} placeholder={t`None`} onChange={(n) => set(i, { priority: n || null })} />
                </label>
              )}
              {proxy === "none" && (
                <Choice
                  id={`${id}-${i}-over`}
                  label={<Trans>Large files</Trans>}
                  value={a.transport ?? "fastest"}
                  choices={[
                    ["fastest", <Trans key="fastest">Fastest</Trans>],
                    ["tcp", "TCP"],
                    ["udp", "UDP"],
                  ]}
                  onChange={(v) => set(i, { transport: v === "fastest" ? null : v })}
                />
              )}
              {proxies && (
                <Choice
                  id={`${id}-${i}-proxy`}
                  label={<Trans>Proxy</Trans>}
                  value={proxy}
                  choices={[
                    ["none", <Trans key="none">None</Trans>],
                    ["system", <Trans key="system">System</Trans>],
                    ["custom", <Trans key="custom">Custom</Trans>],
                  ]}
                  onChange={(v) => v !== proxy && set(i, { proxy: { none: null, system: SYSTEM_PROXY, custom: "" }[v], transport: null })}
                />
              )}
              {proxies && proxy === "custom" && (
                <input
                  className="s-text s-address-proxy"
                  type="text"
                  inputMode="url"
                  aria-label={t`Proxy for address ${number}`}
                  value={a.proxy ?? ""}
                  placeholder="socks5h://127.0.0.1:1080"
                  spellCheck={false}
                  autoCapitalize="off"
                  autoComplete="off"
                  onChange={(e) => set(i, { proxy: e.target.value })}
                />
              )}
            </div>
          </div>
        );
      })}
      {value.length < MOST_ADDRESSES && (
        <button type="button" className="s-address-add" onClick={() => onChange([...value, address("")])}>
          <Trans>+ Add address</Trans>
        </button>
      )}
    </div>
  );
}
