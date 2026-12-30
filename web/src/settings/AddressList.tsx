// A list of addresses to edit: none of them is special, and each may say when it is used and what
// large files come over.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { MediaAddress } from "../api/generated/MediaAddress";
import { MOST_ADDRESSES, address } from "./addresses";
import { AmountInput } from "./controls";

/** Explains the list, for the description of its setting. */
export function AddressHelp({ several }: { several: boolean }) {
  return (
    <>
      <Trans>Add every address that reaches the server, such as its direct address and a relay (a reverse proxy). The API token is sent to each, so only add addresses you trust.</Trans>
      {several && (
        <>
          {" "}
          <Trans>Lower priority numbers are tried first (for example, 1 before 2). Addresses without a number come last. If several share the same priority, large files use the fastest.</Trans>
        </>
      )}
    </>
  );
}

export function AddressList({ id, value, onChange }: { id: string; value: readonly MediaAddress[]; onChange: (v: MediaAddress[]) => void }) {
  const several = value.length > 1;
  const set = (i: number, patch: Partial<MediaAddress>) => onChange(value.map((a, j) => (i === j ? { ...a, ...patch } : a)));
  return (
    <div className="s-addresses">
      {value.map((a, i) => {
        const number = i + 1;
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
              <div>
                <span id={`${id}-${i}-over`}>
                  <Trans>Large files</Trans>
                </span>
                <div className="segmented" role="radiogroup" aria-labelledby={`${id}-${i}-over`}>
                  {([null, "tcp", "udp"] as const).map((transport) => (
                    <button
                      key={transport}
                      type="button"
                      role="radio"
                      aria-checked={a.transport === transport}
                      className={a.transport === transport ? "active" : ""}
                      onClick={() => set(i, { transport })}
                    >
                      {transport === null ? <Trans>Fastest</Trans> : transport.toUpperCase()}
                    </button>
                  ))}
                </div>
              </div>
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
