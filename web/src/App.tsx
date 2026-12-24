import { plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent } from "react";

import { api } from "./api/client";
import type { AuthStatus } from "./api/generated/AuthStatus";
import type { BulkReport } from "./api/generated/BulkReport";
import type { QueuePlaceRequest } from "./api/generated/QueuePlaceRequest";
import type { SavedFilter } from "./api/generated/SavedFilter";
import type { SessionStats } from "./api/generated/SessionStats";
import type { TagEdit } from "./api/generated/TagEdit";
import type { TorrentSummary } from "./api/generated/TorrentSummary";
import { SyncClient } from "./api/sync";
import { describeError } from "./auth/flow";
import { startsAfter } from "./components/clients";
import { ActiveFiltersBar, hasActiveFilters } from "./components/ActiveFiltersBar";
import { AddTorrent } from "./components/AddTorrent";
import { isAddable } from "./components/addTorrentModel";
import { announceMessage, WAITS_MS } from "./components/announce";
import { BulkEdit, BulkResult } from "./components/BulkEdit";
import { buildChartMenuEntries, buildChartMenuHeader } from "./components/chartMenuModel";
import { ConfirmRemove } from "./components/ConfirmRemove";
import { ContextMenu } from "./components/ContextMenu";
import { shouldAllowNativeContextMenu, type ContextMenuEntry, type Point } from "./components/contextMenuModel";
import { DetailPane, type DetailTab } from "./components/DetailPane";
import { DownloadDetail } from "./components/DownloadDetail";
import { downloadOf, editRowTags, isDownloadId, isResumable, isRunning, rowActions, serverId, withDownloads } from "./state/downloads";
import { MultiDetailPane } from "./components/MultiDetailPane";
import { EmptyStart, loadingCount, loadingText } from "./components/EmptyStart";
import {
  IconBan,
  IconCheck,
  IconColumns,
  IconEdit,
  IconFilter,
  IconMenu,
  IconPause,
  IconPlay,
  IconPlus,
  IconRefresh,
  IconTrash,
  IconUser,
  IconX,
} from "./components/Icons";
import { QuickLabelDialog } from "./components/QuickLabelDialog";
import { rootOf } from "./components/renameModel";
import { RenameTorrentDialog } from "./components/RenameTorrentDialog";
import { QuickTagsDialog } from "./components/QuickTagsDialog";
import { SaveFilters, type SavedFilterForm } from "./components/SaveFilters";
import { ShortcutsDialog } from "./components/ShortcutsDialog";
import { Sidebar } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ThemeButton } from "./components/ThemePicker";
import { copyText, showToast, ToastHost } from "./components/Toast";
import { exportTorrents } from "./components/exportTorrents";
import { saveTorrentFiles } from "./components/fileContent";
import { MenuButton, ToolbarMore } from "./components/ToolbarMore";
import { Tooltip } from "./components/Tooltip";
import { TorrentCards } from "./components/TorrentCards";
import { useCapability } from "./components/capabilities";
import { CrossSeedDialog } from "./components/CrossSeedDialog";
import { canCrossSeed } from "./components/crossSeedModel";
import { showMakePack } from "./components/createTorrentDialog";
import { looksLikeEpisode } from "./components/packModel";
import { TorrentContextMenu } from "./components/TorrentContextMenu";
import { resolveContextSelection, shouldShowQueueActions } from "./components/torrentMenuModel";
import { TransferDialog } from "./components/TransferDialog";
import { TorrentTable } from "./components/TorrentTable";
import { UpdateButton } from "./components/Updates";
import { openWebUrl } from "./components/WebLink";
import { ServerSwitcher } from "./desktop/ServerSwitcher";
import { isDesktop } from "./desktop/bridge";
import { useIncomingLinks } from "./desktop/links";
import { runPathAction } from "./desktop/PathActions";
import { formatRate, formatTime, NO_RATE } from "./format";
import { navigate } from "./router";
import { openImport } from "./settings/SettingsPage";
import { SpaceSwitcher } from "./spaces/SpaceSwitcher";
import { spacesApi } from "./spaces/api";
import { atLeast, useSpaceContext } from "./spaces/context";
import { eachOf } from "./state/bulkEdit";
import { resetChartOptions, updateChartOptions, useChartOptions } from "./state/chartOptions";
import { openTorrentWindow, useDetailsMode } from "./state/details";
import {
  clearSessionHistory,
  CONN_SAMPLE_SECS,
  createHistory,
  RATE_SAMPLE_SECS,
  recordConnections,
  recordRates,
  seriesPeak,
  sliceHistoryWindow,
  type ChartSamples,
} from "./state/history";
import { applyFilters, savedFor, useSavedFilters } from "./state/savedFilters";
import { useSelectionStyle } from "./state/selectionStyle";
import {
  clearAllViewFilters,
  countByFilter,
  countVisible,
  groups as groupCounts,
  categoryFilter,
  hasCategory,
  labels as labelCounts,
  matchesFilter,
  setCategoryFilter,
  setStatusFilter,
  toggleExcludeCategory,
  toggleExcludeStatus,
  tags as tagCounts,
  toggleTagFilter,
  trackers as trackerCounts,
  visibleTorrents,
  type ExcludeStateFilter,
  type SortKey,
  type View,
  type CategoryFilterKind,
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
  "speed",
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
  "completedAt",
  "importedAt",
]);

/** The list before anything is picked. */
const EVERYTHING: View = {
  filter: "all",
  excludeFilters: [],
  label: null,
  excludeLabels: [],
  tags: [],
  excludeTags: [],
  tracker: null,
  excludeTrackers: [],
  group: null,
  excludeGroups: [],
  search: "",
  sort: { key: "addedAt", descending: true },
};

const CATEGORY_NAME: Record<CategoryFilterKind, string> = { label: tr`Label`, tag: tr`Tag`, group: tr`Group`, tracker: tr`Tracker` };

/** The title over the torrents an action failed on. */
const FAILED = {
  pause: (n: number) => plural(n, { one: "Couldn't pause # download", other: "Couldn't pause # downloads" }),
  resume: (n: number) => plural(n, { one: "Couldn't resume # download", other: "Couldn't resume # downloads" }),
  force: (n: number) => plural(n, { one: "Couldn't force start # download", other: "Couldn't force start # downloads" }),
  unforce: (n: number) => plural(n, { one: "Couldn't turn off force start for # download", other: "Couldn't turn off force start for # downloads" }),
  move: (n: number) => plural(n, { one: "Couldn't move # download", other: "Couldn't move # downloads" }),
  label: (n: number) => plural(n, { one: "Couldn't label # download", other: "Couldn't label # downloads" }),
  tags: (n: number) => plural(n, { one: "Couldn't change the tags of # download", other: "Couldn't change the tags of # downloads" }),
  recheck: (n: number) => plural(n, { one: "Couldn't recheck # torrent", other: "Couldn't recheck # torrents" }),
  remove: (n: number) => plural(n, { one: "Couldn't remove # download", other: "Couldn't remove # downloads" }),
};

export function App({ status: auth }: { status: AuthStatus }) {
  useWindowTitle();
  useEffect(() => {
    sync.acquire();
    return () => sync.release();
  }, []);
  const { state: synced, downloads, status } = useSyncExternalStore(sync.subscribe, sync.getSnapshot);
  // One list of torrents and other downloads.
  const state = useMemo(() => ({ ...synced, torrents: withDownloads(synced.torrents, downloads) }), [synced, downloads]);
  const space = useSpaceContext();
  // Without a space context (an older daemon), the instance role decides, as before.
  const serverAdmin = space ? space.serverAdmin : auth.authDisabled || auth.user?.role === "admin";
  // A space's admins get its space-aware plugins, its members and its invitations.
  const spaceAdmin = serverAdmin || space?.current.role === "admin";
  // Viewers read only: no add, pause, remove or queue controls, and no editors in the details.
  const mayWrite = space ? atLeast(space.current.role, "user") : auth.authDisabled || auth.user?.role !== "viewer";
  // Adding can target any space the caller may write to, even from a read-only space.
  const mayAdd = mayWrite || Boolean(space?.spaces.some((s) => atLeast(s.role, "user")));

  const [view, setView] = useState<View>(EVERYTHING);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [focus, setFocus] = useState<string | null>(null);
  const [adding, setAdding] = useState<File[] | null>(null);
  const [addingMagnet, setAddingMagnet] = useState("");
  const [removing, setRemoving] = useState<string[] | null>(null);
  const [editing, setEditing] = useState<string[] | null>(null);
  const [labeling, setLabeling] = useState<string[] | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [crossSeeding, setCrossSeeding] = useState<string | null>(null);
  const crossSeeds = useCapability("cross-seed");
  const [tagging, setTagging] = useState<string[] | null>(null);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [speedsOpen, setSpeedsOpen] = useState(false);
  const [searchFocused, setSearchFocused] = useState(false);
  const [queueLimits, setQueueLimits] = useState<{ maxActiveSeeds: number; maxActive: number }>({
    maxActiveSeeds: 0,
    maxActive: 0,
  });
  const currentSpaceSlug = space?.current.slug ?? null;
  useEffect(() => {
    let live = true;
    const reqs: Promise<{ maxActiveSeeds: number; maxActive: number }>[] = [
      api.settings().then(
        (s) => ({ maxActiveSeeds: s.queue.maxActiveSeeds, maxActive: s.queue.maxActive }),
        () => ({ maxActiveSeeds: 0, maxActive: 0 }),
      ),
    ];
    if (serverAdmin && currentSpaceSlug) {
      reqs.push(
        spacesApi.get(currentSpaceSlug).then(
          (sp) => ({ maxActiveSeeds: sp.settings.maxActiveSeeds, maxActive: sp.settings.maxActive }),
          () => ({ maxActiveSeeds: 0, maxActive: 0 }),
        ),
      );
    }
    void Promise.all(reqs).then((results) => {
      if (!live) return;
      setQueueLimits({
        maxActiveSeeds: Math.max(...results.map((r) => r.maxActiveSeeds)),
        maxActive: Math.max(...results.map((r) => r.maxActive)),
      });
    });
    return () => {
      live = false;
    };
  }, [serverAdmin, currentSpaceSlug]);
  const hasQueuedSeed = useMemo(() => {
    for (const t of state.torrents.values()) {
      if (t.state === "queued" && t.progress >= 1) return true;
    }
    return false;
  }, [state.torrents]);
  const seedQueueLimited = queueLimits.maxActiveSeeds > 0 || queueLimits.maxActive > 0 || hasQueuedSeed;
  const [tabRequest, setTabRequest] = useState<{ tab: DetailTab; seq: number } | null>(null);
  const tabSeq = useRef(0);
  const searchInput = useRef<HTMLInputElement>(null);
  const [menu, setMenu] = useState<
    | { kind: "torrents"; anchor: Point; ids: string[] }
    | { kind: "empty"; anchor: Point; openColumns: () => void }
    | { kind: "category"; anchor: Point; category: CategoryFilterKind; value: string }
    | { kind: "status"; anchor: Point; status: ExcludeStateFilter; label: string }
    | { kind: "saved"; anchor: Point; id: number }
    | { kind: "chart"; anchor: Point }
    | null
  >(null);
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
  const chartOptions = useChartOptions();
  /** What the activity chart showed when it was paused. */
  const [frozenChart, setFrozenChart] = useState<ChartSamples | null>(null);

  useEffect(() => {
    const sample = () => {
      if (torrentsRef.current.size === 0 && historyRef.current.sessionDown.length === 0) return;
      recordRates(historyRef.current, torrentsRef.current);
      setHistoryTick((n) => n + 1);
    };
    const timer = setInterval(sample, RATE_SAMPLE_SECS * 1000);
    return () => clearInterval(timer);
  }, []);

  const handleStats = useCallback((stats: SessionStats) => {
    setConnections(stats.connections);
    recordConnections(historyRef.current, stats.connections);
    setHistoryTick((n) => n + 1);
  }, []);

  // Magnet links, and .torrent and .nzb files, the OS hands the desktop app.
  useIncomingLinks(({ files, magnets }) => {
    setAddingMagnet(magnets.join("\n"));
    setAdding(files);
  });

  const rows = useMemo(() => visibleTorrents(state.torrents, view), [state.torrents, view]);

  const saved = useSavedFilters(status === "live");
  // The saved filter picked last, and what is being done to one beside the chips.
  const [pickedSaved, setPickedSaved] = useState<number | null>(null);
  const [savedForm, setSavedForm] = useState<SavedFilterForm>(null);
  const savedShown = savedFor(view, saved.list ?? [], pickedSaved);
  // The form goes with what it was opened for.
  const staleForm = savedForm === "save" ? savedShown !== null || !hasActiveFilters(view) : savedForm !== null && savedShown === null;
  useEffect(() => {
    if (staleForm) setSavedForm(null);
  }, [staleForm]);
  const savedCounts = useMemo(
    () => (saved.list ?? []).map((s) => ({ id: s.id, name: s.name, count: countVisible(state.torrents, applyFilters(EVERYTHING, s.filters)) })),
    [saved.list, state.torrents],
  );

  // What the list shows with no rows: why, and how to add some. "No torrents" only once a
  // complete, current snapshot says so; until then it's loading. A filtered list is settled
  // once the whole list has come: a later resync loads over it without a word here.
  const loading = state.loading ? loadingText(state.loading) : null;
  const empty =
    state.torrents.size > 0 ? (
      <>{loading && !state.complete ? tr`No torrents match this view yet. ${loading}` : tr`No torrents match this view.`}</>
    ) : loading ? (
      <>{loading}</>
    ) : status === "reconnecting" ? (
      <><Trans>Can&apos;t reach the daemon. Trying again…</Trans></>
    ) : status === "connecting" ? (
      <><Trans>Connecting…</Trans></>
    ) : state.revision === null ? (
      <><Trans>Loading…</Trans></>
    ) : (
      <EmptyStart mayWrite={mayWrite} mayImport={spaceAdmin} narrow={narrow} onAdd={() => setAdding([])} onImport={openImport} />
    );
  const counts = useMemo(() => countByFilter(state.torrents), [state.torrents]);
  const labels = useMemo(() => labelCounts(state.torrents), [state.torrents]);
  const tags = useMemo(() => tagCounts(state.torrents), [state.torrents]);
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

  const chart: ChartSamples = frozenChart ?? {
    down: historyRef.current.sessionDown,
    up: historyRef.current.sessionUp,
    connections: historyRef.current.connections,
    totalDown: totals.down,
    totalUp: totals.up,
    connectionsNow: connections,
  };
  const chartShown = {
    down: sliceHistoryWindow(chart.down, chartOptions.windowSecs, RATE_SAMPLE_SECS),
    up: sliceHistoryWindow(chart.up, chartOptions.windowSecs, RATE_SAMPLE_SECS),
    connections: sliceHistoryWindow(chart.connections, chartOptions.windowSecs, CONN_SAMPLE_SECS),
  };
  const chartMenuState = {
    options: chartOptions,
    paused: frozenChart !== null,
    hasHistory: chart.down.length > 0 || chart.up.length > 0 || chart.connections.length > 0,
    peakDown: seriesPeak(chartShown.down),
    peakUp: seriesPeak(chartShown.up),
    peakConnections: seriesPeak(chartShown.connections),
    connectionsAvailable: chart.connectionsNow !== null,
  };

  // Forget selected torrents that have been removed.
  useEffect(() => {
    if ([...selected].some((id) => !state.torrents.has(id))) {
      setSelected(new Set([...selected].filter((id) => state.torrents.has(id))));
    }
  }, [state.torrents, selected]);

  const rates = (
    <>
      <span aria-label={tr`Download rate`}>↓ {formatRate(totals.down) || NO_RATE}</span>
      <span aria-label={tr`Upload rate`}>↑ {formatRate(totals.up) || NO_RATE}</span>
    </>
  );

  const focused = focus ? state.torrents.get(focus) : undefined;
  const selection = [...selected];
  const selectedTorrents = useMemo(() => {
    if (selected.size === 0) return [];
    const out: TorrentSummary[] = [];
    const seen = new Set<string>();
    for (const r of rows) {
      if (selected.has(r.id)) {
        out.push(r);
        seen.add(r.id);
      }
    }
    for (const id of selected) {
      if (!seen.has(id)) {
        const t = state.torrents.get(id);
        if (t) out.push(t);
      }
    }
    return out;
  }, [rows, selected, state.torrents]);
  // The bottom panel shows the single selected torrent, or the multi-torrent comparison panel
  // when 2+ are selected, unless details open in windows only. A phone shows the focused card as a sheet.
  const singleDetail = narrow
    ? focused
    : detailsMode === "panel" && selectedTorrents.length === 1
      ? selectedTorrents[0]
      : undefined;
  const singleDownload = singleDetail ? downloadOf(singleDetail) : null;
  const comparable = selectedTorrents.filter((t) => downloadOf(t) === null);
  const multiDetails = !narrow && detailsMode === "panel" && comparable.length > 1 ? comparable : undefined;

  // What only torrents can do leaves other downloads out.
  const torrentIds = selection.filter((id) => !isDownloadId(id));
  const openRow = (id: string) => {
    if (!isDownloadId(id)) openTorrentWindow(id);
  };

  function clearSelection() {
    setSelected(new Set());
    setFocus(null);
  }

  /** Run an action on each torrent, and show the ones it failed on. */
  const runOnEach = useCallback((what: keyof typeof FAILED, ids: string[], action: (id: string) => Promise<unknown>, parallel?: number) => {
    void eachOf(ids, action, parallel).then((report) => {
      if (report.failed.length > 0) {
        setFailures({ title: FAILED[what](report.failed.length), report });
      }
    });
  }, []);

  /** Ask for announces in one request; a tracker that wants more time is named, with when. */
  const announce = useCallback((ids: string[]) => {
    const failed = (title: string, report: BulkReport) => setFailures({ title, report });
    const title = (n: number) => tr`Couldn't announce ${plural(n, { one: "# torrent", other: "# torrents" })}`;
    api.announce(ids).then(
      (report) => {
        const said = announceMessage(report, formatTime);
        if (said) showToast(said.text, "info", said.waits ? WAITS_MS : undefined);
        if (report.failed.length > 0) failed(title(report.failed.length), { updated: report.torrents.map((t) => t.id), failed: report.failed });
      },
      (e: unknown) => showToast(tr`Couldn't announce: ${{ error: describeError(e) ?? "" }}`, "err"),
    );
  }, []);

  const can = useCallback(
    (id: string, what: (row: TorrentSummary) => boolean) => {
      const row = state.torrents.get(id);
      return row !== undefined && what(row);
    },
    [state.torrents],
  );

  const pauseOrResume = useCallback(
    (ids: string[]) => {
      const anyRunning = ids.some((id) => can(id, isRunning));
      runOnEach(anyRunning ? "pause" : "resume", ids, anyRunning ? rowActions.pause : rowActions.resume);
    },
    [can, runOnEach],
  );

  /** Move `ids` in the queue, keeping their order: going up, the top one moves first. */
  const queueMoveIds = useCallback(
    (idsToMove: readonly string[], to: "top" | "up" | "down" | "bottom") => {
      const ids = [...idsToMove].sort((a, b) => (state.torrents.get(a)?.queuePosition ?? 0) - (state.torrents.get(b)?.queuePosition ?? 0));
      const ordered = to === "down" || to === "top" ? ids.reverse() : ids;
      // One at a time: each move depends on where the previous one left the queue.
      runOnEach("move", ordered, (id) => rowActions.queueMove(id, to), 1);
    },
    [state.torrents, runOnEach],
  );

  /** Place dragged rows in the queue, in one request; a failure names each of them. */
  const queuePlace = useCallback((req: QueuePlaceRequest) => {
    api.queuePlace({ ...req, ids: req.ids.map(serverId), anchor: serverId(req.anchor) }).catch((e: unknown) => {
      const code = typeof e === "object" && e !== null && "code" in e ? String(e.code) : "error";
      const message = e instanceof Error ? e.message : String(e);
      const n = req.ids.length;
      setFailures({
        title: tr`Couldn't move ${plural(n, { one: "# download", other: "# downloads" })}`,
        report: { updated: [], failed: req.ids.map((id) => ({ id, code, message })) },
      });
    });
  }, []);

  function queueMove(to: "top" | "up" | "down" | "bottom") {
    queueMoveIds(selection, to);
  }

  const applyLabel = useCallback(
    (ids: string[], label: string | null) => {
      runOnEach("label", ids, (id) => rowActions.setLabel(id, label));
      const { length: count } = ids;
      showToast(
        label
          ? plural(count, { one: `Set label "${label}"`, other: `Set label "${label}" on # downloads` })
          : plural(count, { one: "Cleared label", other: "Cleared label on # downloads" }),
        "ok",
      );
    },
    [runOnEach],
  );

  const applyTags = useCallback((ids: string[], edit: TagEdit) => {
    editRowTags(ids, edit).then(
      (report) => {
        if (report.failed.length > 0) setFailures({ title: FAILED.tags(report.failed.length), report });
      },
      (e: unknown) => showToast(tr`Couldn't change the tags: ${{ problem: describeError(e) ?? "" }}`, "err"),
    );
  }, []);

  const openTorrentMenu = useCallback(
    (anchor: Point, clickedId: string) => {
      const next = resolveContextSelection(selected, clickedId);
      setSelected(next.ids);
      setFocus(next.focus);
      setMenu({ kind: "torrents", anchor, ids: [...next.ids] });
    },
    [selected],
  );

  const menuSaved = menu?.kind === "saved" ? saved.list?.find((s) => s.id === menu.id) : undefined;

  const clearAllFilters = useCallback(() => {
    setView((v) => clearAllViewFilters(v));
  }, []);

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

  // Resuming a torrent another client still has pauses it there first: say so in the tooltip.
  const selectionWaiting = selection.flatMap((id) => state.torrents.get(id)?.waitingIn?.client ?? []);
  const selectionRunning = selection.some((id) => can(id, isRunning));
  const selectionPaused = selection.some((id) => can(id, isResumable));
  const resumeTooltip = selectionWaiting.length > 0 ? tr`Resume (${{ selectionWaiting: startsAfter(selectionWaiting) }})` : tr`Resume`;
  const spaceKey = tr({ message: "Space", context: "key on the keyboard" });
  const pauseResumeLabel = selectionWaiting.length > 0 && !selectionRunning ? resumeTooltip : tr`Pause / Resume`;
  const loadingShort = state.loading ? loadingCount(state.loading) : null;
  const connLabel =
    status === "live" ? (loadingShort ?? tr`Live`) : status === "connecting" ? tr`Connecting…` : tr`Reconnecting…`;

  const selectedSize = useMemo(
    () => selection.reduce((sum, id) => sum + (state.torrents.get(id)?.size ?? 0), 0),
    [selection, state.torrents],
  );

  // Global shortcuts: `/` or Ctrl+F focuses search; `?` opens the keyboard shortcuts sheet.
  useEffect(() => {
    const onGlobalKey = (e: globalThis.KeyboardEvent) => {
      if (document.querySelector("dialog[open], .ctx-menu")) return;
      const target = e.target as HTMLElement | null;
      const editable =
        target !== null &&
        (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable);
      if ((e.key === "f" || e.key === "F") && (e.ctrlKey || e.metaKey) && !e.altKey) {
        e.preventDefault();
        searchInput.current?.focus();
        searchInput.current?.select();
        return;
      }
      if (editable) return;
      if (e.key === "/" && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        searchInput.current?.focus();
        searchInput.current?.select();
      } else if (e.key === "?" && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        setShortcutsOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", onGlobalKey);
    return () => window.removeEventListener("keydown", onGlobalKey);
  }, []);

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape" && (selection.length > 0 || focus !== null)) {
      e.preventDefault();
      clearSelection();
      return;
    }
    if ((e.key === "a" || e.key === "A") && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      if (rows.length > 0) setSelected(new Set(rows.map((r) => r.id)));
      return;
    }
    if (selection.length === 0) return;
    if (!mayWrite) return;
    if (e.key === "Delete") {
      e.preventDefault();
      setRemoving(selection);
    } else if (e.key === " ") {
      e.preventDefault();
      pauseOrResume(selection);
    } else if ((e.key === "e" || e.key === "E") && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      if (torrentIds.length > 0) setEditing(torrentIds);
    } else if (e.key === "F2" && selection.length === 1 && torrentIds.length === 1) {
      e.preventDefault();
      setRenaming(selection[0]!);
    }
  }

  const labelNames = useMemo(() => labels.map(([l]) => l), [labels]);
  const tagNames = useMemo(() => tags.map(([t]) => t), [tags]);

  const torrentMenuActions = useMemo(
    () => ({
      mayWrite,
      seedQueueLimited,
      labels: labelNames,
      tags: tagNames,
      onResume: (ids: string[]) => runOnEach("resume", ids, rowActions.resume),
      onPause: (ids: string[]) => runOnEach("pause", ids, rowActions.pause),
      onForceStart: (ids: string[], on: boolean) => runOnEach(on ? "force" : "unforce", ids, (id) => rowActions.forceStart(id, on)),
      onRecheck: (ids: string[]) => runOnEach("recheck", ids, api.recheck),
      onAnnounce: announce,
      onOpenWindow: openTorrentWindow,
      onInspectTab: (id: string, tab: DetailTab) => {
        setSelected(new Set([id]));
        setFocus(id);
        if (!narrow && detailsMode === "window") {
          openTorrentWindow(id);
        } else {
          setTabRequest({ tab, seq: ++tabSeq.current });
        }
      },
      onOpenLocal: (t: TorrentSummary) => (t.unfinishedDir ? runPathAction("open", t.unfinishedDir) : runPathAction("open", t.savePath, rootOf(t))),
      onRevealLocal: (t: TorrentSummary) => (t.unfinishedDir ? runPathAction("reveal", t.unfinishedDir) : runPathAction("reveal", t.savePath, rootOf(t))),
      onBrowseWeb: openWebUrl,
      onSaveFiles: (t: TorrentSummary) => {
        saveTorrentFiles(t).catch((e: unknown) => showToast(tr`Couldn't download: ${{ error: describeError(e) ?? "" }}`, "err"));
      },
      onEdit: (ids: string[]) => setEditing(ids),
      onRename: (id: string) => setRenaming(id),
      onMakePack: showMakePack,
      crossSeeds,
      onCrossSeed: (id: string) => setCrossSeeding(id),
      onExport: (ts: TorrentSummary[]) => {
        void exportTorrents(ts).then(
          (said) => said && showToast(said),
          (e: unknown) => showToast(tr`Couldn't save the .torrent: ${{ error: describeError(e) ?? "" }}`, "err"),
        );
      },
      onSetLabel: applyLabel,
      onNewLabel: (ids: string[]) => setLabeling(ids),
      onEditTags: applyTags,
      onNewTags: (ids: string[]) => setTagging(ids),
      onQueueMove: queueMoveIds,
      onCopyNames: (ts: TorrentSummary[]) => {
        void copyText(ts.map((t) => t.name).join("\n"), plural({ count: ts.length }, { one: "name", other: "# names" }));
      },
      onCopyMagnet: (t: TorrentSummary) => {
        void api.detail(t.id).then(
          (d) => copyText(d.magnet, tr`magnet link`),
          (e: unknown) => showToast(tr`Couldn't load magnet link: ${{ error: describeError(e) ?? "" }}`, "err"),
        );
      },
      onCopyHashes: (ts: TorrentSummary[]) => {
        void copyText(
          ts.map((t) => t.infoHashV1 ?? t.infoHashV2 ?? t.id).join("\n"),
          plural({ count: ts.length }, { one: "info-hash", other: "# info-hashes" }),
        );
      },
      onCopyPaths: (ts: TorrentSummary[]) => {
        void copyText(ts.map((t) => t.savePath).join("\n"), plural({ count: ts.length }, { one: "save path", other: "# save paths" }));
      },
      onCopyTracker: (tracker: string) => {
        void copyText(tracker, tr`tracker`);
      },
      onFilterLabel: (l: string) => setView((v) => setCategoryFilter(v, "label", l)),
      onFilterTag: (t: string) => setView((v) => setCategoryFilter(v, "tag", t)),
      onFilterGroup: (g: string) => setView((v) => setCategoryFilter(v, "group", g)),
      onFilterTracker: (t: string) => setView((v) => setCategoryFilter(v, "tracker", t)),
      onExcludeLabel: (l: string) => setView((v) => toggleExcludeCategory(v, "label", l)),
      onExcludeTag: (t: string) => setView((v) => toggleExcludeCategory(v, "tag", t)),
      onExcludeGroup: (g: string) => setView((v) => toggleExcludeCategory(v, "group", g)),
      onExcludeTracker: (t: string) => setView((v) => toggleExcludeCategory(v, "tracker", t)),
      onRemove: (ids: string[]) => setRemoving(ids),
    }),
    [mayWrite, crossSeeds, seedQueueLimited, labelNames, tagNames, runOnEach, narrow, detailsMode, applyLabel, applyTags, queueMoveIds],
  );

  function buildEmptyMenuEntries(openColumns: () => void): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    if (mayWrite) {
      entries.push({
        kind: "action",
        id: "add-torrent",
        label: tr`Add download…`,
        icon: <IconPlus size={14} />,
        onSelect: () => setAdding([]),
      });
    }
    if (rows.length > 0) {
      entries.push({
        kind: "action",
        id: "select-all",
        label: tr`Select all (${{ count: rows.length }})`,
        icon: <IconCheck size={14} />,
        shortcut: tr`Ctrl+A`,
        onSelect: () => setSelected(new Set(rows.map((r) => r.id))),
      });
    }
    if (selection.length > 0) {
      entries.push({
        kind: "action",
        id: "clear-selection",
        label: tr`Clear selection`,
        icon: <IconX size={14} />,
        shortcut: tr`Esc`,
        onSelect: clearSelection,
      });
    }
    if (hasActiveFilters(view)) {
      entries.push(
        { kind: "separator" },
        {
          kind: "action",
          id: "clear-filters",
          label: tr`Clear all filters`,
          icon: <IconFilter size={14} />,
          onSelect: clearAllFilters,
        },
      );
    }
    entries.push(
      { kind: "separator" },
      {
        kind: "action",
        id: "choose-columns",
        label: tr`Choose columns…`,
        icon: <IconColumns size={14} />,
        onSelect: openColumns,
      },
    );
    return entries;
  }

  function buildCategoryMenuEntries(category: CategoryFilterKind, value: string): ContextMenuEntry[] {
    const matching = [...state.torrents.values()].filter((t) => hasCategory(t, category, value));
    const matchingIds = matching.map((t) => t.id);
    const pausedIds = matching.filter(isResumable).map((t) => t.id);
    const runningIds = matching.filter(isRunning).map((t) => t.id);
    const { included, excluded } = categoryFilter(view, category);
    const isIncluded = included.includes(value);
    const isExcluded = excluded.includes(value);
    // Tags combine: another can be asked for besides the ones the list is filtered by.
    const also: ContextMenuEntry[] =
      category === "tag" && included.length > 0 && !isIncluded
        ? [
            {
              kind: "action",
              id: "cat-also",
              label: tr`Also filter by "${value}"`,
              icon: <IconFilter size={14} />,
              shortcut: tr`Ctrl+Click`,
              onSelect: () => {
                setView((v) => toggleTagFilter(v, value));
                setFiltersOpen(false);
              },
            },
          ]
        : [];
    const entries: ContextMenuEntry[] = [
      {
        kind: "action",
        id: "cat-filter",
        label: tr`Filter by "${value}"`,
        icon: <IconFilter size={14} />,
        checked: isIncluded,
        onSelect: () => {
          setView((v) => (category === "tag" && isIncluded ? toggleTagFilter(v, value) : setCategoryFilter(v, category, isIncluded ? null : value)));
          setFiltersOpen(false);
        },
      },
      ...also,
      {
        kind: "action",
        id: "cat-exclude",
        label: isExcluded ? tr`Stop excluding "${value}"` : tr`Exclude "${value}"`,
        icon: <IconBan size={14} />,
        checked: isExcluded,
        shortcut: tr`Alt+Click`,
        onSelect: () => {
          setView((v) => toggleExcludeCategory(v, category, value));
          setFiltersOpen(false);
        },
      },
      { kind: "separator" },
      {
        kind: "action",
        id: "cat-select",
        label: tr`Select all (${{ count: matching.length }})`,
        icon: <IconCheck size={14} />,
        disabled: matching.length === 0,
        onSelect: () => {
          setSelected(new Set(matchingIds));
          setFocus(matchingIds[0] ?? null);
        },
      },
    ];
    if (mayWrite && matching.length > 0) {
      entries.push({ kind: "separator" });
      if (pausedIds.length > 0) {
        entries.push({
          kind: "action",
          id: "cat-resume",
          label: tr`Resume all (${{ count: pausedIds.length }})`,
          icon: <IconPlay size={14} />,
          onSelect: () => runOnEach("resume", pausedIds, rowActions.resume),
        });
      }
      if (runningIds.length > 0) {
        entries.push({
          kind: "action",
          id: "cat-pause",
          label: tr`Pause all (${{ count: runningIds.length }})`,
          icon: <IconPause size={14} />,
          onSelect: () => runOnEach("pause", runningIds, rowActions.pause),
        });
      }
    }
    return entries;
  }

  /** Filter the list by a saved filter, and perhaps start on changing it. */
  function showSaved(s: SavedFilter, form: SavedFilterForm = null) {
    setView((v) => applyFilters(v, s.filters));
    setPickedSaved(s.id);
    setSavedForm(form);
    setFiltersOpen(false);
  }

  function buildSavedMenuEntries(s: SavedFilter): ContextMenuEntry[] {
    return [
      {
        kind: "action",
        id: "saved-filter",
        label: tr`Filter by "${{ value: s.name }}"`,
        icon: <IconFilter size={14} />,
        checked: savedShown?.id === s.id,
        onSelect: () => showSaved(s),
      },
      { kind: "separator" },
      {
        kind: "action",
        id: "saved-rename",
        label: tr`Rename…`,
        icon: <IconEdit size={14} />,
        onSelect: () => showSaved(s, "rename"),
      },
      {
        kind: "action",
        id: "saved-delete",
        label: tr`Delete…`,
        icon: <IconTrash size={14} />,
        onSelect: () => showSaved(s, "delete"),
      },
    ];
  }

  function buildStatusMenuEntries(status: ExcludeStateFilter, label: string): ContextMenuEntry[] {
    const matching = [...state.torrents.values()].filter((t) => matchesFilter(t, status));
    const matchingIds = matching.map((t) => t.id);
    const pausedIds = matching.filter(isResumable).map((t) => t.id);
    const runningIds = matching.filter(isRunning).map((t) => t.id);
    const isIncluded = view.filter === status;
    const isExcluded = view.excludeFilters?.includes(status) ?? false;
    const entries: ContextMenuEntry[] = [
      {
        kind: "action",
        id: "status-filter",
        label: tr`Filter by "${label}"`,
        icon: <IconFilter size={14} />,
        checked: isIncluded,
        onSelect: () => {
          setView((v) => setStatusFilter(v, isIncluded ? "all" : status));
          setFiltersOpen(false);
        },
      },
      {
        kind: "action",
        id: "status-exclude",
        label: isExcluded ? tr`Stop excluding "${label}"` : tr`Exclude "${label}"`,
        icon: <IconBan size={14} />,
        checked: isExcluded,
        shortcut: tr`Alt+Click`,
        onSelect: () => {
          setView((v) => toggleExcludeStatus(v, status));
          setFiltersOpen(false);
        },
      },
      { kind: "separator" },
      {
        kind: "action",
        id: "status-select",
        label: tr`Select all (${{ count: matching.length }})`,
        icon: <IconCheck size={14} />,
        disabled: matching.length === 0,
        onSelect: () => {
          setSelected(new Set(matchingIds));
          setFocus(matchingIds[0] ?? null);
        },
      },
    ];
    if (mayWrite && matching.length > 0) {
      entries.push({ kind: "separator" });
      if (pausedIds.length > 0) {
        entries.push({
          kind: "action",
          id: "status-resume",
          label: tr`Resume all (${{ count: pausedIds.length }})`,
          icon: <IconPlay size={14} />,
          onSelect: () => runOnEach("resume", pausedIds, rowActions.resume),
        });
      }
      if (runningIds.length > 0) {
        entries.push({
          kind: "action",
          id: "status-pause",
          label: tr`Pause all (${{ count: runningIds.length }})`,
          icon: <IconPause size={14} />,
          onSelect: () => runOnEach("pause", runningIds, rowActions.pause),
        });
      }
    }
    return entries;
  }

  // Drop .torrent and .nzb files anywhere on the window.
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
      const files = Array.from(e.dataTransfer?.files ?? []).filter((f) => isAddable(f.name));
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
    <div
      className={`app ${dragging ? "dragging" : ""} ${narrow && mayWrite && selection.length > 0 ? "has-selection" : ""}`}
      onContextMenu={(e) => {
        const sel = window.getSelection()?.toString() ?? "";
        if (!shouldAllowNativeContextMenu(e.target, e.shiftKey, sel)) {
          e.preventDefault();
        }
      }}
    >
      <header className="toolbar">
        <Tooltip label={tr`Filters`} className="narrow-only">
          <button
            type="button"
            className="icon-btn"
            aria-label={tr`Filters`}
            aria-expanded={filtersOpen}
            aria-controls="filters"
            onClick={() => setFiltersOpen((o) => !o)}
          >
            <IconMenu />
          </button>
        </Tooltip>
        {isDesktop() ? (
          <ServerSwitcher status={status} loadingLabel={loadingShort} />
        ) : (
          <span className="brand-group">
            <h1 className="brand">apitorrent</h1>
            <Tooltip label={connLabel}>
              <span className={`conn-dot conn-${status}`} role="status" aria-label={connLabel} />
            </Tooltip>
          </span>
        )}
        <SpaceSwitcher />
        {mayAdd && (
          <Tooltip label={tr`Add download`}>
            <button type="button" className="icon-btn primary" aria-label={tr`Add download`} onClick={() => setAdding([])}>
              <IconPlus />
            </button>
          </Tooltip>
        )}
        {mayWrite && (
          <>
            <div className="button-group wide-only" role="group" aria-label={tr`Torrent actions`}>
              <Tooltip
                label={tr`Resume`}
                detail={selectionWaiting.length > 0 ? startsAfter(selectionWaiting) : undefined}
                shortcut={!selectionRunning && selectionPaused ? spaceKey : undefined}
              >
                <button
                  type="button"
                  className="icon-btn"
                  disabled={selection.length === 0 || !selectionPaused}
                  aria-label={resumeTooltip}
                  onClick={() => runOnEach("resume", selection.filter((id) => can(id, isResumable)), rowActions.resume)}
                >
                  <IconPlay />
                </button>
              </Tooltip>
              <Tooltip label={tr`Pause`} shortcut={selectionRunning ? spaceKey : undefined}>
                <button
                  type="button"
                  className="icon-btn"
                  disabled={selection.length === 0 || !selectionRunning}
                  aria-label={tr`Pause`}
                  onClick={() => runOnEach("pause", selection.filter((id) => can(id, isRunning)), rowActions.pause)}
                >
                  <IconPause />
                </button>
              </Tooltip>
              <Tooltip label={tr`Edit…`} shortcut={tr`E`}>
                <button
                  type="button"
                  className="icon-btn"
                  disabled={torrentIds.length === 0}
                  aria-label={tr`Edit selected torrents`}
                  onClick={() => setEditing(torrentIds)}
                >
                  <IconEdit />
                </button>
              </Tooltip>
              <Tooltip label={tr`Recheck files`}>
                <button
                  type="button"
                  className="icon-btn"
                  disabled={torrentIds.length === 0}
                  aria-label={tr`Recheck files`}
                  onClick={() => runOnEach("recheck", torrentIds, api.recheck)}
                >
                  <IconRefresh />
                </button>
              </Tooltip>
              <Tooltip label={tr`Remove…`} shortcut={tr`Del`}>
                <button
                  type="button"
                  className="icon-btn"
                  disabled={selection.length === 0}
                  aria-label={tr`Remove selected torrents`}
                  onClick={() => setRemoving(selection)}
                >
                  <IconTrash />
                </button>
              </Tooltip>
            </div>
          </>
        )}
        {!mayWrite && <span className="badge"><Trans>Read only</Trans></span>}
        <ToolbarMore
          items={[
            { label: tr`Settings`, onSelect: () => navigate("/settings") },
            { label: tr`Rules`, onSelect: () => navigate("/rules") },
            ...(spaceAdmin ? [{ label: tr`Plugins`, onSelect: () => navigate("/plugins") }] : []),
          ]}
        />
        <div className="toolbar-end">
          <Tooltip
            label={tr`Search torrents`}
            detail={tr`Filter by name, label, tag, group, or tracker. Prefix a term with - to exclude (e.g. -tracker.org).`}
            shortcut="/"
            disabled={searchFocused}
            className="toolbar-search-wrap"
          >
            <input
              ref={searchInput}
              type="search"
              className="search"
              placeholder={tr`Search names, labels, tags… (/)`}
              aria-label={tr`Search torrents`}
              value={view.search}
              onFocus={() => setSearchFocused(true)}
              onBlur={() => setSearchFocused(false)}
              onChange={(e) => setView({ ...view, search: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  if (view.search) setView((v) => ({ ...v, search: "" }));
                  else e.currentTarget.blur();
                }
              }}
            />
          </Tooltip>
          <UpdateButton isAdmin={serverAdmin} />
          {auth.authDisabled && !isDesktop() && (
            <Tooltip label={tr`No sign-in (development mode)`}>
              <span className="badge badge-warn">
                <Trans>Dev</Trans>
              </span>
            </Tooltip>
          )}
          <span className="wide-only">
            <ThemeButton />
          </span>
          {(!isDesktop() || !auth.authDisabled) && (
            <Tooltip label={tr`Account`} detail={auth.user?.displayName || undefined}>
              <button
                type="button"
                className="icon-btn"
                aria-label={auth.user?.displayName ? tr`Account (${{ displayName: auth.user.displayName }})` : tr`Account`}
                onClick={() => navigate("/account")}
              >
                <IconUser />
              </button>
            </Tooltip>
          )}
        </div>
      </header>
      <Sidebar
        saved={savedCounts.map((s) => ({ ...s, active: s.id === savedShown?.id }))}
        onSaved={(id) => {
          const picked = saved.list?.find((s) => s.id === id);
          if (picked) {
            showSaved(picked);
            return;
          }
          clearAllFilters();
          setPickedSaved(null);
          setFiltersOpen(false);
        }}
        onSavedContextMenu={(anchor, id) => setMenu({ kind: "saved", anchor, id })}
        open={filtersOpen}
        onClose={() => setFiltersOpen(false)}
        filter={view.filter}
        excludeFilters={view.excludeFilters}
        label={view.label}
        excludeLabels={view.excludeLabels}
        includeTags={view.tags ?? []}
        excludeTags={view.excludeTags}
        tracker={view.tracker ?? null}
        excludeTrackers={view.excludeTrackers}
        group={view.group ?? null}
        excludeGroups={view.excludeGroups}
        counts={counts}
        labels={labels}
        tags={tags}
        trackers={trackers}
        groups={groups}
        onFilter={(filter) => {
          setView((v) => setStatusFilter(v, filter));
          setFiltersOpen(false);
        }}
        onToggleExcludeFilter={(f) => setView((v) => toggleExcludeStatus(v, f))}
        onLabel={(label) => {
          setView((v) => setCategoryFilter(v, "label", label));
          setFiltersOpen(false);
        }}
        onToggleExcludeLabel={(l) => setView((v) => toggleExcludeCategory(v, "label", l))}
        onTag={(tag) => {
          setView((v) => setCategoryFilter(v, "tag", tag));
          setFiltersOpen(false);
        }}
        onAlsoTag={(t) => setView((v) => toggleTagFilter(v, t))}
        onToggleExcludeTag={(t) => setView((v) => toggleExcludeCategory(v, "tag", t))}
        onTracker={(tracker) => {
          setView((v) => setCategoryFilter(v, "tracker", tracker));
          setFiltersOpen(false);
        }}
        onToggleExcludeTracker={(t) => setView((v) => toggleExcludeCategory(v, "tracker", t))}
        onGroup={(group) => {
          setView((v) => setCategoryFilter(v, "group", group));
          setFiltersOpen(false);
        }}
        onToggleExcludeGroup={(g) => setView((v) => toggleExcludeCategory(v, "group", g))}
        onStatusContextMenu={(anchor, status, label) => setMenu({ kind: "status", anchor, status, label })}
        onCategoryContextMenu={(anchor, category, value) => setMenu({ kind: "category", anchor, category, value })}
        onChartContextMenu={(anchor) => setMenu({ kind: "chart", anchor })}
        chartOptions={chartOptions}
        chartPaused={frozenChart !== null}
        spaceAdmin={spaceAdmin}
        sessionDown={chartShown.down}
        sessionUp={chartShown.up}
        connectionsHistory={chartShown.connections}
        totalDown={chart.totalDown}
        totalUp={chart.totalUp}
        connections={chart.connectionsNow}
        onOpenSpeeds={() => setSpeedsOpen(true)}
      />
      <main className="main">
        <div className="table-area">
          <ActiveFiltersBar
            view={view}
            shown={rows.length}
            total={state.torrents.size}
            onClearFilter={() => setView((v) => ({ ...v, filter: "all" }))}
            onClearLabel={() => setView((v) => ({ ...v, label: null }))}
            onClearTag={(t) => setView((v) => toggleTagFilter(v, t))}
            onClearGroup={() => setView((v) => ({ ...v, group: null }))}
            onClearTracker={() => setView((v) => ({ ...v, tracker: null }))}
            onClearSearch={() => setView((v) => ({ ...v, search: "" }))}
            onRemoveExcludeFilter={(f) => setView((v) => toggleExcludeStatus(v, f))}
            onRemoveExcludeLabel={(l) => setView((v) => toggleExcludeCategory(v, "label", l))}
            onRemoveExcludeTag={(t) => setView((v) => toggleExcludeCategory(v, "tag", t))}
            onRemoveExcludeGroup={(g) => setView((v) => toggleExcludeCategory(v, "group", g))}
            onRemoveExcludeTracker={(t) => setView((v) => toggleExcludeCategory(v, "tracker", t))}
            onInvertFilter={(f, excluded) => setView((v) => (excluded ? setStatusFilter(v, f) : toggleExcludeStatus(v, f)))}
            onInvertLabel={(l, excluded) => setView((v) => (excluded ? setCategoryFilter(v, "label", l) : toggleExcludeCategory(v, "label", l)))}
            onInvertTag={(t) => setView((v) => (v.excludeTags?.includes(t) ? toggleTagFilter(v, t) : toggleExcludeCategory(v, "tag", t)))}
            onInvertGroup={(g, excluded) => setView((v) => (excluded ? setCategoryFilter(v, "group", g) : toggleExcludeCategory(v, "group", g)))}
            onInvertTracker={(t, excluded) => setView((v) => (excluded ? setCategoryFilter(v, "tracker", t) : toggleExcludeCategory(v, "tracker", t)))}
            onClearAll={clearAllFilters}
          >
            <SaveFilters
              view={view}
              saved={saved}
              picked={pickedSaved}
              onPicked={setPickedSaved}
              form={savedForm}
              onForm={setSavedForm}
            />
          </ActiveFiltersBar>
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
              onRowContextMenu={openTorrentMenu}
              selectable={mayWrite}
              empty={empty}
            />
          ) : (
            <TorrentTable
              rows={rows}
              selected={selected}
              sort={view.sort}
              onSort={onSort}
              onSetSort={(sort) => setView((v) => ({ ...v, sort }))}
              focus={focus}
              onSelect={(ids, f) => {
                setSelected(ids);
                setFocus(f);
              }}
              onOpen={openRow}
              onClear={clearSelection}
              onKey={onKey}
              onRowContextMenu={openTorrentMenu}
              onEmptyContextMenu={(anchor, openColumns) => setMenu({ kind: "empty", anchor, openColumns })}
              checkboxes={mayWrite && selectionStyle === "boxes"}
              empty={empty}
              history={historyRef.current.perTorrent}
              chartOptions={chartOptions}
              onQueuePlace={mayWrite ? queuePlace : undefined}
            />
          )}
        </div>
        {singleDetail && singleDownload && (
          <DownloadDetail
            key={singleDetail.id}
            row={singleDetail}
            download={singleDownload}
            sheet={narrow}
            readOnly={!mayWrite}
            onClose={narrow ? () => setFocus(null) : clearSelection}
          />
        )}
        {singleDetail && !singleDownload &&
          (narrow ? (
            <DetailPane summary={singleDetail} sheet tabRequest={tabRequest} onClose={() => setFocus(null)} readOnly={!mayWrite} />
          ) : (
            <DetailPane
              summary={singleDetail}
              resizable
              tabRequest={tabRequest}
              onClose={clearSelection}
              onPopOut={() => openTorrentWindow(singleDetail.id)}
              readOnly={!mayWrite}
            />
          ))}
        {multiDetails && (
          <MultiDetailPane
            torrents={multiDetails}
            labels={labelNames}
            resizable
            tabRequest={tabRequest}
            readOnly={!mayWrite}
            onClose={clearSelection}
            onSelectSubset={(ids) => {
              setSelected(new Set(ids));
              setFocus(ids[0] ?? null);
            }}
            onEditAll={mayWrite ? () => setEditing(multiDetails.map((t) => t.id)) : undefined}
          />
        )}
      </main>
      {narrow && mayWrite && selection.length > 0 && (
        <div className="selection-bar" role="toolbar" aria-label={tr`${{ count: selection.length }} selected`}>
          {/* The count shows above the list ("Clear 5 selected"), so the bar is all buttons. */}
          <button type="button" onClick={() => pauseOrResume(selection)}>
            {pauseResumeLabel}
          </button>
          <button type="button" onClick={() => setRemoving(selection)}>
            <Trans>Remove</Trans>
          </button>
          <button type="button" disabled={torrentIds.length === 0} onClick={() => setEditing(torrentIds)}>
            <Trans>Edit…</Trans>
          </button>
          {(torrentIds.length > 0 || shouldShowQueueActions(selectedTorrents, seedQueueLimited)) && (
            <MenuButton
              label="⋯"
              name={tr`More actions for the selection`}
              up
              items={[
                ...(torrentIds.length > 0
                  ? [
                      { label: tr`Recheck files`, onSelect: () => runOnEach("recheck", torrentIds, api.recheck) },
                      { label: tr`Announce now`, onSelect: () => announce(torrentIds) },
                    ]
                  : []),
                ...(shouldShowQueueActions(selectedTorrents, seedQueueLimited)
                  ? [
                      { label: tr`Move up the queue`, onSelect: () => queueMove("up") },
                      { label: tr`Move down the queue`, onSelect: () => queueMove("down") },
                    ]
                  : []),
                ...(torrentIds.length > 1 || (torrentIds.length === 1 && looksLikeEpisode(state.torrents.get(torrentIds[0]!)?.name ?? ""))
                  ? [{ label: tr`Make a pack…`, onSelect: () => showMakePack(torrentIds) }]
                  : []),
                ...(crossSeeds && selection.length === 1 && torrentIds.length === 1 && canCrossSeed(state.torrents.get(selection[0]!) ?? { size: 0, progress: 0, network: "internet" })
                  ? [{ label: tr`Cross-seed…`, onSelect: () => setCrossSeeding(selection[0]!) }]
                  : []),
              ]}
            />
          )}
        </div>
      )}
      <StatusBar
        rates={
          <button type="button" className="statusbar-rates-open" aria-label={tr`Speeds and totals`} onClick={() => setSpeedsOpen(true)}>
            {rates}
          </button>
        }
        selectedCount={narrow ? 0 : selection.length}
        selectedSize={narrow ? 0 : selectedSize}
        onClearSelection={clearSelection}
        onOpenShortcuts={() => setShortcutsOpen(true)}
        onStats={handleStats}
        serverAdmin={serverAdmin}
      />
      {menu?.kind === "torrents" && (
        <TorrentContextMenu
          anchor={menu.anchor}
          torrents={menu.ids.map((id) => state.torrents.get(id)).filter((t): t is TorrentSummary => t !== undefined)}
          actions={torrentMenuActions}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "empty" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Torrent list actions`}
          entries={buildEmptyMenuEntries(menu.openColumns)}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "category" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for ${{ category: CATEGORY_NAME[menu.category] }} ${{ value: menu.value }}`}
          header={{
            title: menu.value,
            subtitle: CATEGORY_NAME[menu.category],
          }}
          entries={buildCategoryMenuEntries(menu.category, menu.value)}
          onClose={() => setMenu(null)}
        />
      )}
      {menuSaved && menu && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for the saved filter ${{ name: menuSaved.name }}`}
          header={{ title: menuSaved.name, subtitle: tr`Saved filter` }}
          entries={buildSavedMenuEntries(menuSaved)}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "status" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for status ${{ label: menu.label }}`}
          header={{
            title: menu.label,
            subtitle: tr`Status`,
          }}
          entries={buildStatusMenuEntries(menu.status, menu.label)}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "chart" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Activity chart options`}
          header={buildChartMenuHeader(chartMenuState)}
          entries={buildChartMenuEntries(chartMenuState, {
            onUpdate: updateChartOptions,
            onTogglePause: () =>
              setFrozenChart(frozenChart ? null : { ...chart, down: [...chart.down], up: [...chart.up], connections: [...chart.connections] }),
            onClearHistory: () => {
              clearSessionHistory(historyRef.current);
              setFrozenChart((prev) => prev && { ...prev, down: [], up: [], connections: [] });
              setHistoryTick((n) => n + 1);
            },
            onReset: resetChartOptions,
          })}
          onClose={() => setMenu(null)}
        />
      )}
      {adding && (
        <AddTorrent
          key={addingMagnet + adding.map((f) => f.name).join()}
          initialFiles={adding}
          initialMagnet={addingMagnet}
          labels={labelNames}
          tags={tagNames}
          folders={folders}
          onClose={() => {
            setAdding(null);
            setAddingMagnet("");
          }}
        />
      )}
      {removing && (
        <ConfirmRemove
          count={removing.length}
          names={removing.map((id) => state.torrents.get(id)?.name).filter((n): n is string => Boolean(n))}
          totalSize={removing.reduce((acc, id) => acc + (state.torrents.get(id)?.size ?? 0), 0)}
          onClose={() => setRemoving(null)}
          onConfirm={(files) => {
            runOnEach("remove", removing, (id) => rowActions.remove(id, files));
            setRemoving(null);
          }}
        />
      )}
      {renaming !== null && (
        <RenameTorrentDialog id={renaming} name={state.torrents.get(renaming)?.name ?? ""} onClose={() => setRenaming(null)} />
      )}
      {crossSeeding !== null && (
        <CrossSeedDialog id={crossSeeding} name={state.torrents.get(crossSeeding)?.name ?? ""} serverAdmin={serverAdmin} onClose={() => setCrossSeeding(null)} />
      )}
      {labeling && (
        <QuickLabelDialog
          count={labeling.length}
          initialLabel={labeling.length === 1 ? (state.torrents.get(labeling[0]!)?.label ?? "") : ""}
          suggestions={labelNames}
          onApply={(label) => applyLabel(labeling, label)}
          onClose={() => setLabeling(null)}
        />
      )}
      {tagging && (
        <QuickTagsDialog count={tagging.length} suggestions={tagNames} onAdd={(add) => applyTags(tagging, { add })} onClose={() => setTagging(null)} />
      )}
      {shortcutsOpen && <ShortcutsDialog mayWrite={mayWrite} onClose={() => setShortcutsOpen(false)} />}
      {speedsOpen && (
        <TransferDialog
          space={space && space.spaces.length > 1 ? space.current.name : null}
          serverAdmin={serverAdmin}
          onClose={() => setSpeedsOpen(false)}
        />
      )}
      {editing && (
        <BulkEdit
          ids={editing}
          names={names}
          labels={labelNames}
          tags={tagNames}
          folders={folders}
          onClose={() => setEditing(null)}
          onSelect={selectOnly}
        />
      )}
      {failures && (
        <BulkResult title={failures.title} report={failures.report} names={names} onClose={() => setFailures(null)} onSelect={selectOnly} />
      )}
      <ToastHost />
    </div>
  );
}
