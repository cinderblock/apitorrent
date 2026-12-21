import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { api } from "../api/client";
import type { PortCheckService } from "../api/generated/PortCheckService";
import type { SessionStats } from "../api/generated/SessionStats";
import { formatBytes } from "../format";
import { networkShort } from "../settings/networks";
import { AltSpeedsSwitch } from "./AltSpeedsSwitch";
import { IconBan, IconKeyboard, IconPeers } from "./Icons";
import { MemoryStatus } from "./MemoryStatus";
import { checkSummary, checkerHost, PORT_CHECKERS, reachSections, reachSummary, type ReachTone } from "./reachability";
import { ReachabilityTip } from "./ReachabilityTip";
import {
  BannedTip,
  ConnectionsTip,
  connectionTone,
  DhtTip,
  dhtTone,
  IconDht,
  IconLibrary,
  IconPort,
  LibraryTip,
  ShortcutsTip,
  type StatusTone,
} from "./StatusTips";
import { StorageStatus } from "./StorageStatus";
import { Tip } from "./Tip";
import { showToast } from "./Toast";
import { MenuButton } from "./ToolbarMore";
import "./statusbar.css";

function toneClass(base: string, tone: StatusTone): string {
  return tone === "default" ? base : `${base} status-${tone}`;
}

/**
 * Whether the peer port is open, as the button that checks it: a click lists the public
 * services to check with, and it says so while one is being asked.
 */
export function PortStatusButton({
  text,
  tone,
  checking,
  onCheck,
}: {
  text: string;
  tone: ReachTone;
  checking: PortCheckService | null;
  onCheck: (service: PortCheckService) => void;
}) {
  return (
    <MenuButton
      className={`statusbar-check reach-${checking ? "muted" : tone}`}
      label={checking ? t`checking with ${{ checking: checkerHost(checking) }}…` : text}
      name={checking ? t`Checking the peer port with ${{ checking: checkerHost(checking) }}` : t`Peer port ${text}. Check it with a public service`}
      up
      disabled={checking !== null}
      items={PORT_CHECKERS.map((c) => ({ label: t`Check with ${{ host: c.host }}`, onSelect: () => onCheck(c.service) }))}
    />
  );
}

/**
 * Session-wide numbers along the bottom, refreshed every few seconds. Icons and short
 * numbers stay in the bar; hovering or focusing a segment shows its breakdown. `rates`:
 * the total transfer rates, shown here instead of in the toolbar when the window is mid-width.
 */
export function StatusBar({
  rates,
  selectedCount = 0,
  selectedSize = 0,
  onClearSelection,
  onOpenShortcuts,
  onStats,
  serverAdmin = false,
}: {
  rates?: ReactNode;
  selectedCount?: number;
  selectedSize?: number;
  onClearSelection?: () => void;
  onOpenShortcuts?: () => void;
  onStats?: (stats: SessionStats) => void;
  /** May change the whole server's limits. */
  serverAdmin?: boolean;
}) {
  const [stats, setStats] = useState<SessionStats | null>(null);
  const alive = useRef(true);
  const onStatsRef = useRef(onStats);
  onStatsRef.current = onStats;
  const load = useCallback(async () => {
    const s = await api.stats().catch(() => null);
    if (!alive.current) return;
    setStats(s);
    if (s) onStatsRef.current?.(s);
  }, []);
  useEffect(() => {
    alive.current = true;
    void load();
    const timer = setInterval(() => void load(), 3000);
    return () => {
      alive.current = false;
      clearInterval(timer);
    };
  }, [load]);
  const [checking, setChecking] = useState<PortCheckService | null>(null);
  const [checkNote, setCheckNote] = useState<string | null>(null);
  // The answer stays a minute; after that the port hover has it, with its time.
  useEffect(() => {
    if (checkNote === null) return;
    const timer = setTimeout(() => setCheckNote(null), 60_000);
    return () => clearTimeout(timer);
  }, [checkNote]);
  const checkPort = (service: PortCheckService) => {
    setChecking(service);
    setCheckNote(null);
    api.checkPort(service).then(
      (r) => alive.current && setCheckNote(checkSummary(service, r)),
      (e: unknown) => alive.current && setCheckNote(`${checkerHost(service)}: ${e instanceof Error ? e.message : String(e)}`),
    ).finally(() => {
      if (!alive.current) return;
      setChecking(null);
      void load();
    });
  };
  const [switching, setSwitching] = useState(false);
  const switchAltSpeeds = async (on: boolean) => {
    setSwitching(true);
    try {
      await api.setAltSpeeds(on);
      await load();
    } catch (e) {
      showToast(t`Couldn't switch the speed limits: ${{ error: e instanceof Error ? e.message : String(e) }}`, "err");
    } finally {
      if (alive.current) setSwitching(false);
    }
  };
  const ratesHere = rates && <span className="statusbar-rates">{rates}</span>;
  const selectionHere = selectedCount > 0 && (
    <span className="statusbar-selection" aria-live="polite">
      <span>
        <Trans>{selectedCount} selected</Trans>{selectedSize > 0 ? ` · ${formatBytes(selectedSize)}` : ""}
      </span>
      {onClearSelection && (
        <button type="button" className="link" onClick={onClearSelection}>
          <Trans>Clear</Trans>
        </button>
      )}
    </span>
  );
  const shortcutsBtn = onOpenShortcuts && (
    <span className="statusbar-shortcuts-wrap wide-only">
      <Tip
        label={t`Keyboard shortcuts (?)`}
        className="status-tip"
        buttonClassName="statusbar-shortcuts-btn"
        onPress={onOpenShortcuts}
        trigger={<IconKeyboard size={14} />}
      >
        <ShortcutsTip />
      </Tip>
    </span>
  );
  if (!stats) {
    return (
      <footer className="statusbar">
        {ratesHere}
        {selectionHere}
        <MemoryStatus key="memory" />
        <StorageStatus key="storage" />
        {shortcutsBtn}
      </footer>
    );
  }
  const reach = reachSummary(stats.reachability);
  const network = networkShort(stats.networks);
  // With several in use, each has a port and a router of its own.
  const inUse = stats.networks.filter((n) => n.inUse && n.state === "up");
  const hasReachDetail = reachSections(stats.reachability, Date.now()).length > 0 || stats.portForward !== null;
  const connDetail = stats.connectionStats ?? null;
  const dhtDetail = stats.dht ?? null;
  const dhtOffReason = stats.dhtOffReason ?? null;
  const connTone = connectionTone(connDetail);
  const dTone = dhtTone(stats.dhtNodes, dhtDetail);
  const portTrigger = (
    <>
      <IconPort size={13} className={reach ? `reach-${reach.tone}` : undefined} />
      <span>{stats.peerPort}</span>
    </>
  );

  return (
    <footer className="statusbar">
      {ratesHere}
      {selectionHere}
      <AltSpeedsSwitch status={stats.altSpeeds} busy={switching} onChange={serverAdmin ? switchAltSpeeds : undefined} onSaved={load} />
      {network && (
        <span className="reach-warn" role="status">
          {network}
        </span>
      )}
      <Tip
        label={plural({ connections: stats.connections }, { one: "# connection", other: "# connections" })}
        className="status-tip"
        buttonClassName={toneClass("status-seg", connTone)}
        trigger={
          <>
            <IconPeers size={13} />
            <span>{stats.connections}</span>
          </>
        }
      >
        <ConnectionsTip connections={stats.connections} detail={connDetail} banned={stats.banned} />
      </Tip>
      <MemoryStatus key="memory" />
      <Tip
        label={stats.dhtNodes === null ? t`DHT off` : t`DHT ${{ dhtNodes: stats.dhtNodes }} nodes`}
        className="status-tip"
        buttonClassName={toneClass("status-seg", dTone)}
        trigger={
          <>
            <IconDht size={13} />
            <span>{stats.dhtNodes === null ? t`off` : stats.dhtNodes}</span>
          </>
        }
      >
        <DhtTip nodes={stats.dhtNodes} detail={dhtDetail} offReason={dhtOffReason} />
      </Tip>
      {stats.banned > 0 && (
        <Tip
          label={plural({ banned: stats.banned }, { one: "# banned peer", other: "# banned peers" })}
          className="status-tip"
          buttonClassName="status-seg status-warn"
          trigger={
            <>
              <IconBan size={13} />
              <span>{stats.banned}</span>
            </>
          }
        >
          <BannedTip banned={stats.banned} />
        </Tip>
      )}
      {stats.libraryBytes > 0 && (
        <Tip
          label={t`Library saved ${{ libraryBytes: formatBytes(stats.libraryBytes) }}`}
          className="status-tip"
          buttonClassName="status-seg"
          trigger={
            <>
              <IconLibrary size={13} />
              <span>{formatBytes(stats.libraryBytes)}</span>
            </>
          }
        >
          <LibraryTip bytes={stats.libraryBytes} />
        </Tip>
      )}
      <StorageStatus key="storage" />
      <div className="statusbar-port">
        {hasReachDetail ? (
          <Tip
            label={reach ? t`Peer port ${{ peerPort: stats.peerPort }} ${{ status: reach.text }}` : t`Peer port ${{ peerPort: stats.peerPort }}`}
            className="reach-tip"
            buttonClassName="status-seg"
            trigger={portTrigger}
          >
            {inUse.length > 1 ? (
              inUse.map((n, i) => (
                <ReachabilityTip key={n.interface} name={n.interface} reachability={n.reachability} portForward={n.portForward} footnote={i === inUse.length - 1} />
              ))
            ) : (
              <ReachabilityTip reachability={stats.reachability} portForward={stats.portForward} />
            )}
          </Tip>
        ) : (
          <span className="status-seg">{portTrigger}</span>
        )}
        {reach && (
          <PortStatusButton text={reach.short} tone={reach.tone} checking={checking} onCheck={checkPort} />
        )}
      </div>
      {checkNote && <span className="statusbar-check-note">{checkNote}</span>}
      {shortcutsBtn}
    </footer>
  );
}
