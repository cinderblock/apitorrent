import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { api } from "../api/client";
import { SavesStatus } from "../desktop/SavesStatus";
import type { PortCheckService } from "../api/generated/PortCheckService";
import type { SessionStats } from "../api/generated/SessionStats";
import { formatBytes } from "../format";
import { i2pOverall } from "../settings/i2p";
import { networkShort } from "../settings/networks";
import { AltSpeedsSwitch } from "./AltSpeedsSwitch";
import { HoverPanel } from "./HoverPanel";
import { IconBan, IconKeyboard, IconPeers } from "./Icons";
import { MemoryStatus } from "./MemoryStatus";
import { checkSummary, checkerHost, PORT_CHECKERS, reachSections, reachSummary } from "./reachability";
import { ReachabilityTip } from "./ReachabilityTip";
import {
  BannedTip,
  ConnectionsTip,
  connectionTone,
  DhtTip,
  I2pTip,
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
import "./statusbar.css";

function toneClass(base: string, tone: StatusTone): string {
  return tone === "default" ? base : `${base} status-${tone}`;
}

/**
 * The end of the peer port's panel: ask a public service to connect back to the port. `note`
 * is the last answer. It sits above the buttons, so that they stay under the pointer when it
 * appears (the panel grows upward from the status bar).
 */
export function PortCheck({
  checking,
  note,
  onCheck,
}: {
  checking: PortCheckService | null;
  note: string | null;
  onCheck: (service: PortCheckService) => void;
}) {
  return (
    <div className="port-check">
      <div className="port-check-note" role="status">
        {checking ? t`Checking with ${{ checking: checkerHost(checking) }}…` : note}
      </div>
      <div className="port-check-services" role="group" aria-label={t`Check from outside with`}>
        <span className="muted" aria-hidden="true">
          <Trans>Check from outside with</Trans>
        </span>
        {PORT_CHECKERS.map((c) => (
          // Not `disabled` while one is asked: that would take the keyboard's focus away.
          <button key={c.service} type="button" aria-disabled={checking !== null || undefined} onClick={() => checking === null && onCheck(c.service)}>
            {c.host}
          </button>
        ))}
      </div>
    </div>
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
  const [portOpen, setPortOpen] = useState(false);
  // The answer stays a minute; after that the table above it has it, with its time.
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
        <SavesStatus key="saves" />
        <MemoryStatus key="memory" />
        <StorageStatus key="storage" />
        {shortcutsBtn}
      </footer>
    );
  }
  const reach = reachSummary(stats.reachability);
  const network = networkShort(stats.networks);
  const i2p = i2pOverall(stats.i2p);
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
      {reach && <span className={`reach-${checking ? "muted" : reach.tone}`}>{checking ? t`checking…` : reach.short}</span>}
    </>
  );

  return (
    <footer className="statusbar">
      {ratesHere}
      {selectionHere}
      <SavesStatus key="saves" />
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
      {i2p && (
        <Tip
          label={i2p.state === "up" ? t`I2P connected` : i2p.state === "connecting" ? t`I2P connecting` : t`I2P unavailable`}
          className="status-tip"
          buttonClassName={toneClass("status-seg", i2p.state === "problem" ? "err" : i2p.state === "connecting" ? "muted" : "default")}
          trigger={<span>I2P</span>}
        >
          <I2pTip status={stats.i2p} />
        </Tip>
      )}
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
          <HoverPanel
            name={t`Peer port reachability`}
            className="reach-tip"
            open={portOpen}
            onOpenChange={setPortOpen}
            hold={checking !== null}
            trigger={portTrigger}
            buttonProps={{
              className: "tip-button status-seg",
              "aria-label": reach ? t`Peer port ${{ peerPort: stats.peerPort }} ${{ status: reach.text }}` : t`Peer port ${{ peerPort: stats.peerPort }}`,
            }}
          >
            {inUse.length > 1 ? (
              inUse.map((n, i) => (
                <ReachabilityTip key={n.interface} name={n.interface} reachability={n.reachability} portForward={n.portForward} footnote={i === inUse.length - 1} />
              ))
            ) : (
              <ReachabilityTip reachability={stats.reachability} portForward={stats.portForward} />
            )}
            {reach && <PortCheck checking={checking} note={checkNote} onCheck={checkPort} />}
          </HoverPanel>
        ) : (
          <span className="status-seg">{portTrigger}</span>
        )}
      </div>
      {shortcutsBtn}
    </footer>
  );
}
