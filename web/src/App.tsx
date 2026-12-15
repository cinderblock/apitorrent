import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent } from "react";

import { api } from "./api/client";
import type { AuthStatus } from "./api/generated/AuthStatus";
import type { BulkReport } from "./api/generated/BulkReport";
import type { SessionStats } from "./api/generated/SessionStats";
import { SyncClient } from "./api/sync";
import { AddTorrent } from "./components/AddTorrent";
import { BulkEdit, BulkResult } from "./components/BulkEdit";
import { ConfirmRemove } from "./components/ConfirmRemove";
import { DetailPane } from "./components/DetailPane";
import { EmptyStart, loadingCount, loadingText } from "./components/EmptyStart";
import {
  IconEdit,
  IconMenu,
  IconPause,
  IconPlay,
  IconPlus,
  IconQueueBottom,
  IconQueueDown,
  IconQueueTop,
  IconQueueUp,
  IconRefresh,
  IconTrash,
  IconUser,
} from "./components/Icons";
import { Sidebar } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ThemeButton } from "./components/ThemePicker";
import { MenuButton, ToolbarMore } from "./components/ToolbarMore";
import { TorrentCards } from "./components/TorrentCards";
import { TorrentTable } from "./components/TorrentTable";
import { UpdateButton } from "./components/Updates";
import { DesktopMenu } from "./desktop/DesktopGate";
import { isDesktop } from "./desktop/bridge";
import { useIncomingLinks } from "./desktop/links";
import { formatRate } from "./format";
import { navigate } from "./router";
import { openDelugeImport } from "./settings/SettingsPage";
import { SpaceSwitcher } from "./spaces/SpaceSwitcher";
import { atLeast, useSpaceContext } from "./spaces/context";
import { eachOf } from "./state/bulkEdit";
import { openTorrentWindow, useDetailsMode } from "./state/details";
import { createHistory, recordConnections, recordRates } from "./state/history";
import { useSelectionStyle } from "./state/selectionStyle";
import {
  countByFilter,
  groups as groupCounts,
  labels as labelCounts,
  trackers as trackerCounts,
  visibleTorrents,
  type SortKey,
  type View,
} from "./state/torrents";
import { useNarrow } from "./useNarrow";
import { useWindowTitle } from "./windowTitle";

const sync = SyncClient.forCurrentPage();

/** Keys that sort large-first by default; text and state sort A–Z. */
const DESCENDING_FIRST: ReadonlySet<SortKey> = new Set([
  "size",
  "remaining",
  "progress",
  "downloadRate",
  "uploadRate",
  "activity",
  "peers",
  "seeds",
  "trackerSeeds",
  "trackerLeechers",
  "ratio",
  "downloaded",
  "uploaded",
  "seedingSecs",
  "downloadLimit",
  "uploadLimit",
  "libraryBytes",
  "pieces",
  "addedAt",
]);

export function App({ status: auth }: { status: AuthStatus }) {
  useWindowTitle();
  useEffect(() => {
    sync.acquire();
    return () => sync.release();
  }, []);
  const { state, status } = useSyncExternalStore(sync.subscribe, sync.getSnapshot);
  const space = useSpaceContext();
  // Without a space context (an older daemon), the instance role decides, as before.
  const serverAdmin = space ? space.serverAdmin : auth.authDisabled || auth.user?.role === "admin";
  // A space's admins get its space-aware plugins, its members and its invitations.
  const spaceAdmin = serverAdmin || space?.current.role === "admin";
  // Viewers read only: no add, pause, remove or queue controls, and no editors in the details.
  const mayWrite = space ? atLeast(space.current.role, "user") : auth.authDisabled || auth.user?.role !== "viewer";

  const [view, setView] = useState<View>({
    filter: "all",
    label: null,
    tracker: null,
    group: null,
    search: "",
    sort: { key: "addedAt", descending: true },
  });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [focus, setFocus] = useState<string | null>(null);
  const [adding, setAdding] = useState<File[] | null>(null);
  const [addingMagnet, setAddingMagnet] = useState("");
  const [removing, setRemoving] = useState<string[] | null>(null);
  const [editing, setEditing] = useState<string[] | null>(null);
  // A bulk action that failed on some torrents: which, and why.
  const [failures, setFailures] = useState<{ title: string; report: BulkReport } | null>(null);
  const selectionStyle = useSelectionStyle();
  const [dragging, setDragging] = useState(false);
  const narrow = useNarrow();
  const detailsMode = useDetailsMode();
  // The filters drawer, on a phone.
  const [filtersOpen, setFiltersOpen] = useState(false);
  // Rolling history for bandwidth and connections sparklines.
  const historyRef = useRef(createHistory());
  const torrentsRef = useRef(state.torrents);
  torrentsRef.current = state.torrents;
  const [, setHistoryTick] = useState(0);
  const [connections, setConnections] = useState<number | null>(null);

  useEffect(() => {
    const sample = () => {
      if (torrentsRef.current.size === 0 && historyRef.current.sessionDown.length === 0) return;
      recordRates(historyRef.current, torrentsRef.current);
      setHistoryTick((n) => n + 1);
    };
    const timer = setInterval(sample, 2000);
    return () => clearInterval(timer);
  }, []);

  const handleStats = useCallback((stats: SessionStats) => {
    setConnections(stats.connections);
    recordConnections(historyRef.current, stats.connections);
    setHistoryTick((n) => n + 1);
  }, []);

  // Magnet links and .torrent files the OS hands the desktop app.
  useIncomingLinks(({ files, magnets }) => {
    setAddingMagnet(magnets.join("\n"));
    setAdding(files);
  });

  const rows = useMemo(() => visibleTorrents(state.torrents, view), [state.torrents, view]);

  // What the list shows with no rows: why, and how to add some. "No torrents" only once a
  // complete, current snapshot says so; until then it's loading.
  const loading = state.loading ? loadingText(state.loading) : null;
  const empty =
    state.torrents.size > 0 ? (
      <>{loading ? `No torrents match this view yet. ${loading}` : "No torrents match this view."}</>
    ) : loading ? (
      <>{loading}</>
    ) : status === "reconnecting" ? (
      <>Can&apos;t reach the daemon. Trying again…</>
    ) : status === "connecting" || state.revision === null ? (
      <>Loading…</>
    ) : (
      <EmptyStart mayWrite={mayWrite} mayImport={spaceAdmin} narrow={narrow} onAdd={() => setAdding([])} onImport={openDelugeImport} />
    );
  const counts = useMemo(() => countByFilter(state.torrents), [state.torrents]);
  const labels = useMemo(() => labelCounts(state.torrents), [state.torrents]);
  const trackers = useMemo(() => trackerCounts(state.torrents), [state.torrents]);
  const groups = useMemo(() => groupCounts(state.torrents), [state.torrents]);
  const names = useMemo(() => new Map([...state.torrents.values()].map((t) => [t.id, t.name])), [state.torrents]);
  const folders = useMemo(() => [...new Set([...state.torrents.values()].map((t) => t.savePath))].sort(), [state.torrents]);
  const totals = useMemo(() => {
    let down = 0;
    let up = 0;
    for (const t of state.torrents.values()) {
      down += t.downloadRate;
      up += t.uploadRate;
    }
    return { down, up };
  }, [state.torrents]);

  // Forget selected torrents that have been removed.
  useEffect(() => {
    if ([...selected].some((id) => !state.torrents.has(id))) {
      setSelected(new Set([...selected].filter((id) => state.torrents.has(id))));
    }
  }, [state.torrents, selected]);

  const rates = (
    <>
      <span aria-label="Download rate">↓ {formatRate(totals.down) || "0 B/s"}</span>
      <span aria-label="Upload rate">↑ {formatRate(totals.up) || "0 B/s"}</span>
    </>
  );

  const focused = focus ? state.torrents.get(focus) : undefined;
  const selection = [...selected];
  // The bottom panel shows the focused torrent while it's selected, unless details open in
  // windows only. A phone shows it as a sheet, opened by tapping the card.
  const detailShown = narrow ? focused : detailsMode === "panel" && focus && selected.has(focus) ? focused : undefined;

  function clearSelection() {
    setSelected(new Set());
    setFocus(null);
  }

  /** Run an action on each torrent, and show the ones it failed on. */
  const runOnEach = useCallback((verb: string, ids: string[], action: (id: string) => Promise<unknown>, parallel?: number) => {
    void eachOf(ids, action, parallel).then((report) => {
      if (report.failed.length > 0) {
        const n = report.failed.length;
        setFailures({ title: `Couldn't ${verb} ${n === 1 ? "1 torrent" : `${n} torrents`}`, report });
      }
    });
  }, []);

  const pauseOrResume = useCallback(
    (ids: string[]) => {
      const anyRunning = ids.some((id) => state.torrents.get(id)?.state !== "paused");
      runOnEach(anyRunning ? "pause" : "resume", ids, anyRunning ? api.pause : api.resume);
    },
    [state.torrents, runOnEach],
  );

  /** Move the selection in the queue, keeping its order: going up, the top one moves first. */
  function queueMove(to: "top" | "up" | "down" | "bottom") {
    const ids = [...selection].sort((a, b) => (state.torrents.get(a)?.queuePosition ?? 0) - (state.torrents.get(b)?.queuePosition ?? 0));
    const ordered = to === "down" || to === "top" ? ids.reverse() : ids;
    // One at a time: each move depends on where the previous one left the queue.
    runOnEach("move", ordered, (id) => api.queueMove(id, to), 1);
  }

  function selectOnly(ids: string[]) {
    setSelected(new Set(ids));
    setFocus(null);
  }

  function onSort(key: SortKey) {
    setView((v) => ({
      ...v,
      sort: v.sort.key === key ? { key, descending: !v.sort.descending } : { key, descending: DESCENDING_FIRST.has(key) },
    }));
  }

  // Resuming a torrent Deluge still has pauses it there first: say so in the tooltip.
  const selectionInDeluge = selection.filter((id) => state.torrents.get(id)?.inDeluge).length;
  const selectionRunning = selection.some((id) => state.torrents.get(id)?.state !== "paused");
  const selectionPaused = selection.some((id) => state.torrents.get(id)?.state === "paused");
  const resumeTooltip =
    selectionInDeluge > 0
      ? `Resume (pauses ${selectionInDeluge === 1 ? "it" : selectionInDeluge} in Deluge first)`
      : "Resume";
  const pauseResumeLabel =
    selectionInDeluge > 0 && !selectionRunning ? `Resume, pausing ${selectionInDeluge === 1 ? "it" : selectionInDeluge} in Deluge` : "Pause / Resume";
  const loadingShort = state.loading ? loadingCount(state.loading) : null;
  const connLabel =
    status === "live" ? (loadingShort ? `Loading ${loadingShort}` : "Live") : status === "connecting" ? "Connecting…" : "Reconnecting…";

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape" && (selection.length > 0 || focus !== null)) {
      e.preventDefault();
      clearSelection();
      return;
    }
    if (selection.length === 0) return;
    if (!mayWrite && e.key !== "a") return;
    if (e.key === "Delete") {
      e.preventDefault();
      setRemoving(selection);
    } else if (e.key === " ") {
      e.preventDefault();
      pauseOrResume(selection);
    } else if (e.key === "a" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      setSelected(new Set(rows.map((r) => r.id)));
    }
  }

  // Drop .torrent files anywhere on the window.
  useEffect(() => {
    if (!mayWrite) return;
    const over = (e: DragEvent) => {
      if (e.dataTransfer?.types.includes("Files")) {
        e.preventDefault();
        setDragging(true);
      }
    };
    const leave = (e: DragEvent) => {
      if (e.relatedTarget === null) setDragging(false);
    };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      setDragging(false);
      const files = Array.from(e.dataTransfer?.files ?? []).filter((f) => f.name.toLowerCase().endsWith(".torrent"));
      if (files.length > 0) setAdding(files);
    };
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  }, [mayWrite]);

  return (
    <div className={`app ${dragging ? "dragging" : ""} ${narrow && mayWrite && selection.length > 0 ? "has-selection" : ""}`}>
      <header className="toolbar">
        <button
          type="button"
          className="icon-btn narrow-only"
          title="Filters"
          aria-label="Filters"
          aria-expanded={filtersOpen}
          aria-controls="filters"
          onClick={() => setFiltersOpen((o) => !o)}
        >
          <IconMenu />
        </button>
        {isDesktop() ? (
          <DesktopMenu status={status} loadingLabel={loadingShort} />
        ) : (
          <span className="brand-group">
            <h1 className="brand">apitorrent</h1>
            <span className={`conn-dot conn-${status}`} role="status" title={connLabel} aria-label={connLabel} />
          </span>
        )}
        <SpaceSwitcher />
        {mayWrite && (
          <>
            <button type="button" className="icon-btn primary" title="Add torrent" aria-label="Add torrent" onClick={() => setAdding([])}>
              <IconPlus />
            </button>
            <div className="button-group wide-only" role="group" aria-label="Torrent actions">
              <button
                type="button"
                className="icon-btn"
                disabled={selection.length === 0 || !selectionPaused}
                title={resumeTooltip}
                aria-label={resumeTooltip}
                onClick={() => runOnEach("resume", selection.filter((id) => state.torrents.get(id)?.state === "paused"), api.resume)}
              >
                <IconPlay />
              </button>
              <button
                type="button"
                className="icon-btn"
                disabled={selection.length === 0 || !selectionRunning}
                title="Pause"
                aria-label="Pause"
                onClick={() => runOnEach("pause", selection.filter((id) => state.torrents.get(id)?.state !== "paused"), api.pause)}
              >
                <IconPause />
              </button>
              <button
                type="button"
                className="icon-btn"
                disabled={selection.length === 0}
                title="Edit…"
                aria-label="Edit selected torrents"
                onClick={() => setEditing(selection)}
              >
                <IconEdit />
              </button>
              <button
                type="button"
                className="icon-btn"
                disabled={selection.length === 0}
                title="Recheck files"
                aria-label="Recheck files"
                onClick={() => runOnEach("recheck", selection, api.recheck)}
              >
                <IconRefresh />
              </button>
              <button
                type="button"
                className="icon-btn"
                disabled={selection.length === 0}
                title="Remove…"
                aria-label="Remove selected torrents"
                onClick={() => setRemoving(selection)}
              >
                <IconTrash />
              </button>
            </div>
            <div className="button-group wide-only" role="group" aria-label="Queue">
              <button type="button" className="icon-btn" disabled={selection.length === 0} title="Move to top of queue" aria-label="Move to the top of the queue" onClick={() => queueMove("top")}>
                <IconQueueTop />
              </button>
              <button type="button" className="icon-btn" disabled={selection.length === 0} title="Move up the queue" aria-label="Move up the queue" onClick={() => queueMove("up")}>
                <IconQueueUp />
              </button>
              <button type="button" className="icon-btn" disabled={selection.length === 0} title="Move down the queue" aria-label="Move down the queue" onClick={() => queueMove("down")}>
                <IconQueueDown />
              </button>
              <button type="button" className="icon-btn" disabled={selection.length === 0} title="Move to bottom of queue" aria-label="Move to the bottom of the queue" onClick={() => queueMove("bottom")}>
                <IconQueueBottom />
              </button>
            </div>
          </>
        )}
        {!mayWrite && <span className="badge">Read only</span>}
        <ToolbarMore
          items={[
            { label: "Settings", onSelect: () => navigate("/settings") },
            { label: "Rules", onSelect: () => navigate("/rules") },
            ...(spaceAdmin ? [{ label: "Plugins", onSelect: () => navigate("/plugins") }] : []),
          ]}
        />
        <div className="toolbar-end">
          <input
            type="search"
            className="search"
            placeholder="Search torrents, labels, trackers…"
            aria-label="Search torrents"
            value={view.search}
            onChange={(e) => setView({ ...view, search: e.target.value })}
          />
          <UpdateButton isAdmin={serverAdmin} />
          {auth.authDisabled && !isDesktop() && (
            <span className="badge badge-warn" title="No sign-in (development mode)">
              Dev
            </span>
          )}
          <span className="wide-only">
            <ThemeButton />
          </span>
          {(!isDesktop() || !auth.authDisabled) && (
            <button
              type="button"
              className="icon-btn"
              title={auth.user?.displayName ? `Account (${auth.user.displayName})` : "Account"}
              aria-label={auth.user?.displayName ? `Account (${auth.user.displayName})` : "Account"}
              onClick={() => navigate("/account")}
            >
              <IconUser />
            </button>
          )}
        </div>
      </header>
      <Sidebar
        open={filtersOpen}
        onClose={() => setFiltersOpen(false)}
        filter={view.filter}
        label={view.label}
        tracker={view.tracker ?? null}
        group={view.group ?? null}
        counts={counts}
        labels={labels}
        trackers={trackers}
        groups={groups}
        onFilter={(filter) => {
          setView({ ...view, filter });
          setFiltersOpen(false);
        }}
        onLabel={(label) => {
          setView({ ...view, label });
          setFiltersOpen(false);
        }}
        onTracker={(tracker) => {
          setView({ ...view, tracker });
          setFiltersOpen(false);
        }}
        onGroup={(group) => {
          setView({ ...view, group });
          setFiltersOpen(false);
        }}
        spaceAdmin={spaceAdmin}
        sessionDown={historyRef.current.sessionDown}
        sessionUp={historyRef.current.sessionUp}
        connectionsHistory={historyRef.current.connections}
        totalDown={totals.down}
        totalUp={totals.up}
        connections={connections}
      />
      <main className="main">
        {narrow ? (
          <TorrentCards
            rows={rows}
            selected={selected}
            sort={view.sort}
            onSort={onSort}
            focus={focus}
            onSelect={(ids, f) => {
              setSelected(ids);
              setFocus(f);
            }}
            onOpen={(id) => setFocus(id)}
            selectable={mayWrite}
            empty={empty}
          />
        ) : (
          <TorrentTable
            rows={rows}
            selected={selected}
            sort={view.sort}
            onSort={onSort}
            focus={focus}
            onSelect={(ids, f) => {
              setSelected(ids);
              setFocus(f);
            }}
            onOpen={openTorrentWindow}
            onClear={clearSelection}
            onKey={onKey}
            checkboxes={mayWrite && selectionStyle === "boxes"}
            empty={empty}
            history={historyRef.current.perTorrent}
          />
        )}
        {detailShown &&
          (narrow ? (
            <DetailPane summary={detailShown} sheet onClose={() => setFocus(null)} readOnly={!mayWrite} />
          ) : (
            <DetailPane summary={detailShown} onClose={clearSelection} onPopOut={() => openTorrentWindow(detailShown.id)} readOnly={!mayWrite} />
          ))}
      </main>
      {narrow && mayWrite && selection.length > 0 && (
        <div className="selection-bar" role="toolbar" aria-label={`${selection.length} selected`}>
          {/* The count shows above the list ("Clear 5 selected"), so the bar is all buttons. */}
          <button type="button" onClick={() => pauseOrResume(selection)}>
            {pauseResumeLabel}
          </button>
          <button type="button" onClick={() => setRemoving(selection)}>
            Remove
          </button>
          <button type="button" onClick={() => setEditing(selection)}>
            Edit…
          </button>
          <MenuButton
            label="⋯"
            name="More actions for the selection"
            up
            items={[
              { label: "Recheck files", onSelect: () => runOnEach("recheck", selection, api.recheck) },
              { label: "Move up the queue", onSelect: () => queueMove("up") },
              { label: "Move down the queue", onSelect: () => queueMove("down") },
            ]}
          />
        </div>
      )}
      <StatusBar rates={rates} selectedCount={narrow ? 0 : selection.length} onClearSelection={clearSelection} onStats={handleStats} />
      {adding && (
        <AddTorrent
          key={addingMagnet + adding.map((f) => f.name).join()}
          initialFiles={adding}
          initialMagnet={addingMagnet}
          onClose={() => {
            setAdding(null);
            setAddingMagnet("");
          }}
        />
      )}
      {removing && (
        <ConfirmRemove
          count={removing.length}
          onClose={() => setRemoving(null)}
          onConfirm={(deleteFiles) => {
            runOnEach("remove", removing, (id) => api.remove(id, deleteFiles));
            setRemoving(null);
          }}
        />
      )}
      {editing && (
        <BulkEdit
          ids={editing}
          names={names}
          labels={labels.map(([l]) => l)}
          folders={folders}
          onClose={() => setEditing(null)}
          onSelect={selectOnly}
        />
      )}
      {failures && (
        <BulkResult title={failures.title} report={failures.report} names={names} onClose={() => setFailures(null)} onSelect={selectOnly} />
      )}
    </div>
  );
}
