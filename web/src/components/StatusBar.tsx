import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { api } from "../api/client";
import type { PortCheckService } from "../api/generated/PortCheckService";
import type { SessionStats } from "../api/generated/SessionStats";
import { formatBytes } from "../format";
import { stoppedShort } from "../settings/bind";
import { AltSpeedsSwitch } from "./AltSpeedsSwitch";
import { IconKeyboard } from "./Icons";
import { MemoryStatus } from "./MemoryStatus";
import { checkSummary, checkerHost, PORT_CHECKERS, reachSections, reachSummary, type ReachTone } from "./reachability";
import { ReachabilityTip } from "./ReachabilityTip";
import { StorageStatus } from "./StorageStatus";
import { Tip } from "./Tip";
import { showToast } from "./Toast";
import { MenuButton } from "./ToolbarMore";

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
 * Session-wide numbers along the bottom, refreshed every few seconds. `rates`: the total
 * transfer rates, shown here instead of in the toolbar when the window is mid-width.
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
  // The answer stays a minute; after that the ⓘ has it, with its time.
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
    <button
      type="button"
      className="statusbar-shortcuts wide-only"
      aria-label={t`Keyboard shortcuts`}
      aria-keyshortcuts="?"
      onClick={onOpenShortcuts}
    >
      <IconKeyboard size={14} />
      <span><Trans>Shortcuts</Trans></span>
    </button>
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
  const stopped = stats.network && stoppedShort(stats.network);
  const hasReachDetail = reachSections(stats.reachability, Date.now()).length > 0 || stats.portForward !== null;
  return (
    <footer className="statusbar">
      {ratesHere}
      {selectionHere}
      <AltSpeedsSwitch status={stats.altSpeeds} busy={switching} onChange={serverAdmin ? switchAltSpeeds : undefined} onSaved={load} />
      {stopped && (
        <span className="reach-warn" role="status">
          {stopped}
        </span>
      )}
      <span>{plural({ connections: stats.connections }, { one: "# connection", other: "# connections" })}</span>
      <MemoryStatus key="memory" />
      <span>{stats.dhtNodes === null ? t`DHT off` : t`DHT ${{ dhtNodes: stats.dhtNodes }} nodes`}</span>
      {stats.banned > 0 && <span><Trans>{ph({ banned: stats.banned })} banned</Trans></span>}
      {stats.libraryBytes > 0 && <span><Trans>Library saved {ph({ libraryBytes: formatBytes(stats.libraryBytes) })}</Trans></span>}
      <StorageStatus key="storage" />
      <div className="statusbar-port">
        <Trans>Peer port {ph({ peerPort: stats.peerPort })}</Trans>{" "}
        {reach && <PortStatusButton text={reach.text} tone={reach.tone} checking={checking} onCheck={checkPort} />}
        {stats.portForward &&
          (stats.portForward.method
            ? `, ${t`forwarded by ${{ method: stats.portForward.method === "upnp" ? "UPnP" : "NAT-PMP" }}`}`
            : `, ${t`not forwarded`}`)}
        {hasReachDetail && (
          <Tip label={t`About the peer port`} className="reach-tip">
            <ReachabilityTip reachability={stats.reachability} portForward={stats.portForward} />
          </Tip>
        )}
      </div>
      {checkNote && <span className="statusbar-check-note">{checkNote}</span>}
      {shortcutsBtn}
    </footer>
  );
}
