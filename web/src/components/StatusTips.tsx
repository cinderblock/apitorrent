import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import type { SVGProps } from "react";

import type { ConnectionStats } from "../api/generated/ConnectionStats";
import type { DhtDetail } from "../api/generated/DhtDetail";
import type { DhtOffReason } from "../api/generated/DhtOffReason";
import type { DhtTableStats } from "../api/generated/DhtTableStats";
import type { EncryptionPolicy } from "../api/generated/EncryptionPolicy";
import type { I2pState } from "../api/generated/I2pState";
import type { I2pStatus } from "../api/generated/I2pStatus";
import { formatBytes } from "../format";
import { i2pWords } from "../settings/i2p";
import { CopyableValue } from "./CopyableValue";

export type StatusTone = "default" | "muted" | "ok" | "warn" | "err";

type IconProps = SVGProps<SVGSVGElement> & { size?: number };

function StatusIcon({ size = 14, children, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

/** Three linked nodes for the Mainline DHT. */
export function IconDht(props: IconProps) {
  return (
    <StatusIcon {...props}>
      <circle cx="8" cy="3.5" r="1.75" />
      <circle cx="3.5" cy="12" r="1.75" />
      <circle cx="12.5" cy="12" r="1.75" />
      <path d="M7.15 5.05 4.35 10.45M8.85 5.05 11.65 10.45M5.25 12h5.5" />
    </StatusIcon>
  );
}

/** Stacked layers icon for content library reuse. */
export function IconLibrary(props: IconProps) {
  return (
    <StatusIcon {...props}>
      <path d="m8 2.5 5.5 3-5.5 3-5.5-3 5.5-3Z" />
      <path d="m2.5 8.25 5.5 3 5.5-3M2.5 11 8 14l5.5-3" />
    </StatusIcon>
  );
}

/** Globe icon for the listening peer port. */
export function IconPort(props: IconProps) {
  return (
    <StatusIcon {...props}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M2.75 8h10.5M8 2.5c1.7 1.55 2.5 3.4 2.5 5.5S9.7 11.95 8 13.5C6.3 11.95 5.5 10.1 5.5 8S6.3 4.05 8 2.5Z" />
    </StatusIcon>
  );
}

/** Warn when the instance or space has no free connection slot (open plus connecting). */
export function connectionTone(cs: ConnectionStats | null): StatusTone {
  if (!cs) return "default";
  const atInstance = cs.max > 0 && cs.slots >= cs.max;
  const atSpace = cs.spaceMax > 0 && cs.spaceSlots !== null && cs.spaceSlots >= cs.spaceMax;
  return atInstance || atSpace ? "warn" : "default";
}

export function dhtTone(dhtNodes: number | null, detail: DhtDetail | null): StatusTone {
  if (dhtNodes === null) return "muted";
  const good = detail ? [...detail.ipv4, ...detail.ipv6].reduce((sum, table) => sum + table.good, 0) : dhtNodes;
  return good < 8 ? "muted" : "default";
}

function formatCountLimit(used: number, max: number): string {
  return max > 0 ? `${used} / ${max}` : t`${used} (no limit)`;
}

function encryptionPolicy(policy: EncryptionPolicy): string {
  switch (policy) {
    case "disabled":
      return t`encryption off`;
    case "enabled":
      return t`encryption preferred`;
    case "preferPlaintext":
      return t`encryption allowed`;
    case "required":
      return t`encryption required`;
  }
}

function connectionBadge(tone: StatusTone, detail: ConnectionStats | null): { text: string; tone: StatusTone } | null {
  if (tone === "warn") return { text: t`at limit`, tone };
  if (detail?.forceProxy) return { text: t`force proxy`, tone: "muted" };
  if (detail?.proxyPeers) return { text: t`proxied`, tone: "muted" };
  return null;
}

/** Hover breakdown for peer connections (space + instance limits, transport, direction). */
export function ConnectionsTip({
  connections,
  detail,
  banned,
}: {
  connections: number;
  detail: ConnectionStats | null;
  banned: number;
}) {
  const badge = connectionBadge(connectionTone(detail), detail);

  const rows: [string, string][] = [];
  if (detail) {
    const showSpace = detail.space !== null && (detail.spaceMax > 0 || detail.space !== connections);
    const connecting =
      detail.maxHalfOpen > 0 ? t`${{ connecting: detail.halfOpen }} (max ${{ max: detail.maxHalfOpen }})` : t`${{ used: detail.halfOpen }} (no limit)`;
    // The limits count connections still connecting too.
    if (showSpace && detail.space !== null && detail.spaceSlots !== null) {
      rows.push([t`Connected, this space`, `${detail.space}`]);
      rows.push([t`Connected, all spaces`, `${connections}`]);
      rows.push([t`Connecting, all spaces`, connecting]);
      rows.push([t`Total, this space`, formatCountLimit(detail.spaceSlots, detail.spaceMax)]);
      rows.push([t`Total, all spaces`, formatCountLimit(detail.slots, detail.max)]);
    } else {
      rows.push([t`Connected`, `${connections}`]);
      rows.push([t`Connecting`, connecting]);
      rows.push([t`Total`, formatCountLimit(detail.slots, detail.max)]);
    }
    rows.push([t`Connect rate`, detail.connectRate > 0 ? t`${{ rate: detail.connectRate }}/s` : t`unlimited`]);

    const active = detail.seeds + detail.leechers;
    if (active > 0) {
      rows.push([t`Peers`, `${plural({ seeds: detail.seeds }, { one: "# seed", other: "# seeds" })} · ${plural({ leechers: detail.leechers }, { one: "# leecher", other: "# leechers" })}`]);
      rows.push([t`Direction`, t`${{ incoming: detail.incoming }} in · ${{ outgoing: detail.outgoing }} out`]);
      const transports = [t`${{ utp: detail.utpPeers }} uTP · ${{ tcp: detail.tcpPeers }} TCP`];
      if (detail.webrtcPeers > 0) transports.push(t`${{ webrtc: detail.webrtcPeers }} WebRTC`);
      rows.push([t`Transport`, transports.join(" · ")]);
      rows.push([t`Encrypted`, t`${{ encrypted: detail.encrypted }} of ${active}`]);
    }
    const transport = detail.proxyPeers ? t`TCP only (proxy)` : detail.utp ? t`TCP + uTP` : t`TCP only`;
    rows.push([t`Policy`, `${transport} · ${encryptionPolicy(detail.encryption)}`]);
  } else {
    rows.push([t`Connected`, `${connections}`]);
  }
  if (banned > 0) {
    rows.push([t`Banned IPs`, `${banned}`]);
  }

  return (
    <span className="status-detail">
      <span className="status-detail-head">
        <span className="status-detail-title"><Trans>Connections</Trans></span>
        {badge && <span className={`status-detail-badge status-${badge.tone}`}>{badge.text}</span>}
      </span>
      <span className="status-rows" role="table" aria-label={t`Connections`}>
        {rows.map(([k, val]) => (
          <span key={k} className="status-row" role="row">
            <span role="rowheader">{k}</span>
            <span role="cell">{val}</span>
          </span>
        ))}
      </span>
      {detail?.forceProxy ? (
        <span className="status-footnote">
          <Trans>Force proxy is on: incoming connections and uTP are disabled.</Trans>
        </span>
      ) : detail?.proxyPeers ? (
        <span className="status-footnote">
          <Trans>Outgoing peer connections use the configured proxy (TCP only).</Trans>
        </span>
      ) : null}
    </span>
  );
}

function dhtOffNote(reason: DhtOffReason | null): string {
  switch (reason) {
    case "forceProxy":
      return t`Turned off while force proxy is active. Returns on restart once force proxy is off.`;
    case "offline":
      return t`Paused while torrents have no network. Resumes when the network is back.`;
    default:
      return t`Disabled in discovery settings or by daemon flags.`;
  }
}

/** Each routing table with its name: the family, after the network interface when there are several. */
function dhtTables(detail: DhtDetail): [string, DhtTableStats][] {
  const all = [
    ...detail.ipv4.map((table) => ["IPv4", table] as const),
    ...detail.ipv6.map((table) => ["IPv6", table] as const),
  ];
  const several = new Set(all.map(([, table]) => table.interface)).size > 1;
  return all.map(([family, table]) => [several && table.interface !== null ? `${table.interface} ${family}` : family, table]);
}

/** How each of our addresses on I2P is doing. */
export function I2pTip({ status }: { status: I2pStatus }) {
  const parts: [string, I2pState][] = [
    [t`Torrents on I2P only`, status.alone],
    [t`Torrents on the Internet and I2P`, status.mixed],
  ];
  return (
    <span className="status-detail">
      <span className="status-detail-head">
        <span className="status-detail-title">I2P</span>
      </span>
      {parts.map(([label, state]) => {
        const words = i2pWords(state);
        return (
          words && (
            <span key={label} className="status-note">
              <strong>{label}</strong> {words.text}
            </span>
          )
        );
      })}
    </span>
  );
}

/** Hover breakdown for DHT routing tables, lookups, query health, and peer store. */
export function DhtTip({
  nodes,
  detail,
  offReason,
}: {
  nodes: number | null;
  detail: DhtDetail | null;
  offReason: DhtOffReason | null;
}) {
  if (nodes === null) {
    return (
      <span className="status-detail">
        <span className="status-detail-head">
          <span className="status-detail-title">DHT</span>
          <span className="status-detail-badge">{offReason === "offline" ? t`paused` : t`off`}</span>
        </span>
        <span className="status-note">{dhtOffNote(offReason)}</span>
      </span>
    );
  }

  const tables = detail ? dhtTables(detail) : [];

  const goodTotal = tables.reduce((sum, [, table]) => sum + table.good, 0);
  const badge = detail?.readOnly ? t`read-only` : detail && goodTotal < 8 ? t`bootstrapping` : null;

  const queryParts = detail
    ? [
        t`${{ sent: detail.queriesSent }} sent`,
        t`${{ answered: detail.responsesReceived }} ok`,
        ...(detail.timeouts > 0 ? [t`${{ timeouts: detail.timeouts }} timed out`] : []),
      ]
    : [];
  const incomingParts = detail
    ? [
        `${detail.queriesReceived}`,
        ...(detail.rateLimited > 0 ? [t`${{ rateLimited: detail.rateLimited }} rate-limited`] : []),
        ...(detail.errorsReceived > 0
          ? [plural({ errors: detail.errorsReceived }, { one: "# error", other: "# errors" })]
          : []),
      ]
    : [];

  return (
    <span className="status-detail">
      <span className="status-detail-head">
        <span className="status-detail-title">DHT</span>
        {badge && <span className="status-detail-badge">{badge}</span>}
      </span>
      {tables.length > 0 ? (
        <span className="status-dht-grid" role="table" aria-label={t`DHT routing tables`}>
          <span className="status-dht-head" role="row">
            <span className="status-dht-th" role="columnheader"><Trans>Family</Trans></span>
            <span className="status-dht-th status-dht-th-num" role="columnheader"><Trans>Good / Total</Trans></span>
            <span className="status-dht-th status-dht-th-num" role="columnheader"><Trans>Buckets</Trans></span>
            <span className="status-dht-th status-dht-th-num" role="columnheader"><Trans>Port</Trans></span>
          </span>
          {tables.map(([label, table]) => (
            <span key={label} className="status-dht-row" role="row">
              <span className="status-dht-fam" role="cell">{label}</span>
              <span className="status-dht-num" role="cell">
                {table.good} / {table.nodes}
              </span>
              <span className="status-dht-num" role="cell">{table.buckets}</span>
              <span className="status-dht-num" role="cell">{table.port ?? "—"}</span>
            </span>
          ))}
        </span>
      ) : (
        <span className="status-rows" role="table" aria-label="DHT">
          <span className="status-row" role="row">
            <span role="rowheader"><Trans>Nodes</Trans></span>
            <span role="cell">{nodes}</span>
          </span>
        </span>
      )}
      {detail && (
        <span className="status-rows" role="table" aria-label={t`DHT activity`}>
          <span className="status-row" role="row">
            <span role="rowheader"><Trans>Lookups</Trans></span>
            <span role="cell">
              {t`${{ active: detail.activeLookups }} active · ${{ inFlight: detail.pendingQueries }} in flight`}
            </span>
          </span>
          <span className="status-row" role="row">
            <span role="rowheader"><Trans>Queries</Trans></span>
            <span role="cell">{queryParts.join(" · ")}</span>
          </span>
          <span className="status-row" role="row">
            <span role="rowheader"><Trans>Incoming</Trans></span>
            <span role="cell">{incomingParts.join(" · ")}</span>
          </span>
          {!detail.readOnly && (
            <span className="status-row" role="row">
              <span role="rowheader"><Trans>Peer store</Trans></span>
              <span role="cell">
                {`${plural({ peers: detail.storedPeers }, { one: "# peer", other: "# peers" })} · ${plural({ swarms: detail.storedInfoHashes }, { one: "# swarm", other: "# swarms" })}`}
              </span>
            </span>
          )}
          {tables
            .filter(([, table]) => table.externalIp !== null)
            .map(([label, table]) => (
              <span key={label} className="status-row" role="row">
                <span role="rowheader"><Trans>Public {label}</Trans></span>
                <span className="status-dht-ip" role="cell">
                  <CopyableValue value={table.externalIp!} what={t`IP address`} />
                </span>
              </span>
            ))}
        </span>
      )}
      {detail?.readOnly && (
        <span className="status-footnote">
          <Trans>Read-only mode (BEP 43): queries peers without answering incoming lookups.</Trans>
        </span>
      )}
    </span>
  );
}

/** Hover note for banned peer addresses. */
export function BannedTip({ banned }: { banned: number }) {
  return (
    <span className="status-detail">
      <span className="status-detail-head">
        <span className="status-detail-title"><Trans>Banned peers</Trans></span>
      </span>
      <span className="status-note">
        {plural(
          { banned },
          {
            one: "# IP address is currently banned. Connections to and from banned addresses are refused.",
            other: "# IP addresses are currently banned. Connections to and from banned addresses are refused.",
          },
        )}
      </span>
    </span>
  );
}

/** Hover note for bytes reused from the content library. */
export function LibraryTip({ bytes }: { bytes: number }) {
  return (
    <span className="status-detail">
      <span className="status-detail-head">
        <span className="status-detail-title"><Trans>Content library</Trans></span>
      </span>
      <span className="status-note">
        <Trans>{ph({ size: formatBytes(bytes) })} supplied from local files instead of downloaded.</Trans>
      </span>
    </span>
  );
}

/** Hover note for the keyboard shortcuts icon button. */
export function ShortcutsTip() {
  return (
    <span className="status-detail">
      <span>
        <Trans>Keyboard shortcuts</Trans>
        <span className="status-kbd">?</span>
      </span>
    </span>
  );
}
