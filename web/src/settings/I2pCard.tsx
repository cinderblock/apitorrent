// The I2P router that torrents on I2P go through, and how that is going.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { said } from "../i18n/said";
import type { I2pSettings } from "../api/generated/I2pSettings";
import type { I2pState } from "../api/generated/I2pState";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import { CopyableValue } from "../components/CopyableValue";
import { AmountInput, Note, SettingCard, SettingRow, ToggleRow } from "./controls";
import { i2pWords, isLocalHost, MAX_TUNNEL_COUNT, MAX_TUNNEL_LENGTH } from "./i2p";
import { useI2pStatus } from "./useI2pStatus";
import { RouterWayFields } from "./WayFields";

/** One of our addresses on I2P: its name once it has one, or what is happening. */
function AddressRow({ label, state }: { label: string; state: I2pState }) {
  const words = i2pWords(state);
  if (!words) return null;
  return (
    <SettingRow label={label}>
      {state.state === "up" ? <CopyableValue value={state.address} what={t`I2P address`} /> : <span className={words.problem ? "error-text" : "muted"}>{said(words.text)}</span>}
    </SettingRow>
  );
}

export function I2pCard({
  value: s,
  saved,
  interfaces,
  onChange,
}: {
  value: I2pSettings;
  saved: I2pSettings;
  /** The server's network interfaces. */
  interfaces: readonly NetworkInterface[];
  onChange: (v: I2pSettings) => void;
}) {
  const set = (patch: Partial<I2pSettings>) => onChange({ ...s, ...patch });
  const status = useI2pStatus(saved.enabled);
  return (
    <SettingCard
      id="card-i2p"
      title="I2P"
      description={
        <Trans>
          I2P is an anonymous network: peers and trackers on it see an I2P address instead of your IP address. You need to run an I2P router, such as i2pd or the Java I2P router, with its SAM interface turned on. While I2P is on
          here, new torrents with trackers on I2P use only I2P. You can change that for each torrent.
        </Trans>
      }
    >
      <ToggleRow label={t`Use I2P`} description={t`While this is off, torrents that are only on I2P wait.`} checked={s.enabled} onChange={(enabled) => set({ enabled })}>
        <SettingRow label={t`Router host`} description={t`The host name or IP address of the router's SAM interface`} htmlFor="s-i2p-host">
          <input id="s-i2p-host" className="s-text" value={s.host} placeholder="127.0.0.1" spellCheck={false} autoComplete="off" onChange={(e) => set({ host: e.target.value })} />
        </SettingRow>
        <SettingRow label={t`Router port`} htmlFor="s-i2p-port">
          <AmountInput id="s-i2p-port" value={s.port} max={65535} placeholder="7656" onChange={(port) => set({ port })} />
        </SettingRow>
        <SettingRow label={t`Tunnel length`} description={t`How many routers each tunnel passes through, 1 to 7. A longer tunnel makes you harder to trace but is slower.`} htmlFor="s-i2p-length">
          <AmountInput id="s-i2p-length" value={s.tunnelLength} max={MAX_TUNNEL_LENGTH} placeholder="3" onChange={(tunnelLength) => set({ tunnelLength })} />
        </SettingRow>
        <SettingRow label={t`Tunnels`} description={t`In each direction, 1 to 16. More can be faster but is more work for the router.`} htmlFor="s-i2p-count">
          <AmountInput id="s-i2p-count" value={s.tunnelCount} max={MAX_TUNNEL_COUNT} placeholder="3" onChange={(tunnelCount) => set({ tunnelCount })} />
        </SettingRow>
        {!isLocalHost(s.host) && (
          <>
            <Note tone="warn">
              <Trans>
                This router isn&apos;t on the same computer as apitorrent. The connection to it isn&apos;t encrypted, so anyone on the network between them can see your I2P traffic.
              </Trans>
            </Note>
            <RouterWayFields value={s.way} interfaces={interfaces} onChange={(way) => set({ way })} />
          </>
        )}
        {status && (
          <>
            <AddressRow label={t`Torrents on I2P only`} state={status.alone} />
            <AddressRow label={t`Torrents on the Internet and I2P`} state={status.mixed} />
            {status.alone.state === "unused" && status.mixed.state === "unused" && (
              <Note>
                <Trans>No running torrents use I2P. apitorrent will connect to the router when one does.</Trans>
              </Note>
            )}
          </>
        )}
      </ToggleRow>
    </SettingCard>
  );
}
