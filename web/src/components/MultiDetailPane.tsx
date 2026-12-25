// Multi-torrent bottom detail panel: shown when 2+ torrents are selected.
// General offers a grouped Common-vs-Differences table (for any selection count) plus a capped
// side-by-side Compare table (up to 8 torrents), with inline bulk editing for key fields and an
// "Edit all…" button for the full BulkEdit dialog. Files uses the combined folder tree view;
// Trackers and Peers aggregate across selected torrents, with an auto-load cap for large selections.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Plural, Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { BulkEdit } from "../api/generated/BulkEdit";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentSettings } from "../api/generated/TorrentSettings";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { describeError } from "../auth/flow";
import { formatBytes, formatDateTime, formatPercent, formatRate, formatRatio, fromKiB, NO_RATE, toKiB } from "../format";
import {
  clampDetailHeight,
  DEFAULT_DETAIL_HEIGHT,
  loadDetailHeight,
  saveDetailHeight,
} from "../state/detailHeight";
import { CopyableValue } from "./CopyableValue";
import { ContextMenu } from "./ContextMenu";
import type { Point } from "./contextMenuModel";
import type { DetailTab } from "./DetailPane";
import { FilesTreeTab } from "./FilesTreeTab";
import { IconBan, IconCopy, IconEdit, IconFilter } from "./Icons";
import {
  aggregatePeers,
  aggregateTrackers,
  AUTO_LOAD_DETAIL_CAP,
  buildSelectionOverview,
  CHIP_PREVIEW_LIMIT,
  COMPARE_MAX_TORRENTS,
  formatLimitsBrief,
  formatSeedLimitsBrief,
  limitsKey,
  seedLimitsKey,
  summarizeBuckets,
  summarizeNumbers,
  summarizeSetMembers,
  torrentStatusInfo,
  type AggregatedPeer,
  type AggregatedTracker,
  type BucketSummary,
  type BucketTone,
  type SetMemberSummary,
  type ValueBucket,
} from "./multiDetailModel";
import { copyText, showToast } from "./Toast";

/** The tabs that make sense for several torrents at once. */
type MultiTab = Exclude<DetailTab, "pieces">;

const TAB_NAMES: Record<MultiTab, string> = {
  general: tr`General`,
  files: tr`Files`,
  peers: tr`Peers`,
  trackers: tr`Trackers`,
};

function multiTab(tab: DetailTab | undefined): MultiTab {
  return tab === undefined || tab === "pieces" ? "general" : tab;
}

function copy(text: string, what?: string) {
  void copyText(text, what);
}

function unwantedLabel(p: UnwantedPolicy): string {
  return p === "hold" ? tr`Move to the held area` : tr`Delete`;
}

/** Fetch `POST /torrents/settings` once for all selected IDs. */
function useBulkSettings(ids: readonly string[], revision: number) {
  const [settings, setSettings] = useState<TorrentSettings[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const idsKey = ids.join("\0");

  useEffect(() => {
    let live = true;
    const list = idsKey ? idsKey.split("\0") : [];
    if (list.length === 0) {
      setSettings([]);
      setError(null);
      return;
    }
    api.torrentSettings(list).then(
      (res) => {
        if (live) {
          setSettings(res);
          setError(null);
        }
      },
      (e: unknown) => {
        if (live) setError(describeError(e));
      },
    );
    return () => {
      live = false;
    };
  }, [idsKey, revision]);

  return { settings, error };
}

/**
 * Fetch per-torrent `TorrentDetail`s for up to `targetCount` selected torrents, with modest
 * concurrency and progressive updates so large selections stay responsive.
 */
function useMultiDetails(
  torrents: readonly TorrentSummary[],
  enabled: boolean,
  targetCount: number,
  nudge: number,
) {
  const [details, setDetails] = useState<Map<string, TorrentDetail>>(() => new Map());
  const [loading, setLoading] = useState(false);
  const [loadedCount, setLoadedCount] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const targetIds = useMemo(
    () => (enabled ? torrents.slice(0, targetCount).map((t) => t.id) : []),
    [torrents, enabled, targetCount],
  );
  const targetKey = targetIds.join("\0");
  // Keep a ref so we can prune removed IDs cleanly without extra renders.
  const cacheRef = useRef<Map<string, TorrentDetail>>(new Map());

  useEffect(() => {
    if (!enabled || targetIds.length === 0) {
      setLoading(false);
      setLoadedCount(0);
      setError(null);
      return;
    }

    let cancelled = false;
    const wanted = new Set(targetIds);
    // Keep already-cached details for IDs still in target unless explicitly nudged.
    const nextCache = new Map<string, TorrentDetail>();
    if (nudge === 0) {
      for (const [id, d] of cacheRef.current) {
        if (wanted.has(id)) nextCache.set(id, d);
      }
    }
    cacheRef.current = nextCache;
    setDetails(new Map(nextCache));

    const toFetch = targetIds.filter((id) => !nextCache.has(id));
    if (toFetch.length === 0) {
      setLoadedCount(targetIds.length);
      setLoading(false);
      setError(null);
      return;
    }

    setLoading(true);
    setLoadedCount(nextCache.size);
    setError(null);

    let cursor = 0;
    let firstErr: string | null = null;
    const workers = Math.min(6, toFetch.length);

    async function worker() {
      while (!cancelled && cursor < toFetch.length) {
        const id = toFetch[cursor++]!;
        try {
          const d = await api.detail(id);
          if (cancelled) return;
          cacheRef.current.set(id, d);
          setDetails(new Map(cacheRef.current));
          setLoadedCount(cacheRef.current.size);
        } catch (e) {
          if (!firstErr) firstErr = describeError(e);
        }
      }
    }

    void Promise.all(Array.from({ length: workers }, worker)).then(() => {
      if (cancelled) return;
      setLoading(false);
      if (firstErr) setError(firstErr);
    });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [targetKey, enabled, nudge]);

  return { details, loading, loadedCount, targetTotal: targetIds.length, error };
}

/** Clickable value chips for a mixed property, or a plain value when every torrent agrees. */
function BucketValue<T>({
  summary,
  total,
  mono = false,
  onSelectSubset,
  copyable = false,
}: {
  summary: BucketSummary<T>;
  total: number;
  mono?: boolean;
  onSelectSubset?: (ids: string[]) => void;
  copyable?: boolean;
}) {
  const [expanded, setExpanded] = useState(false);

  if (summary.kind === "empty") {
    return <span className="muted">—</span>;
  }

  if (summary.kind === "same") {
    const b = summary.bucket;
    return (
      <span className="multi-same">
        <span className={toneClass(b.tone)}>
          {mono ? <code>{b.label}</code> : b.label}
        </span>
        {copyable && (
          <button type="button" className="detail-copy-btn" onClick={() => copy(b.label)}>
            <IconCopy size={12} /> <Trans>Copy</Trans>
          </button>
        )}
        <span className="multi-all-badge muted">
          {tr`all ${{ count: total }}`}
        </span>
      </span>
    );
  }

  const visible = expanded ? summary.buckets : summary.buckets.slice(0, CHIP_PREVIEW_LIMIT);
  const hidden = summary.buckets.length - visible.length;

  return (
    <div className="multi-mixed">
      <span className="multi-mixed-badge">
        {tr`Mixed (${{ count: summary.buckets.length }})`}
      </span>
      <div className="multi-chips">
        {visible.map((b: ValueBucket<T>) => (
          <button
            key={b.key}
            type="button"
            className={`multi-chip ${toneChipClass(b.tone)} ${mono ? "multi-chip-mono" : ""}`}
            disabled={!onSelectSubset}
            title={
              onSelectSubset
                ? tr`Select only these ${plural({ count: b.count }, { one: "# torrent", other: "# torrents" })}: ${{ value: b.label }}`
                : b.label
            }
            onClick={() => onSelectSubset?.(b.ids)}
          >
            <span className="multi-chip-label" dir="auto">{b.label}</span>
            <span className="multi-chip-count">{b.count}</span>
          </button>
        ))}
        {hidden > 0 && (
          <button type="button" className="link multi-more-btn" onClick={() => setExpanded(true)}>
            {tr`+${{ count: hidden }} more`}
          </button>
        )}
        {expanded && summary.buckets.length > CHIP_PREVIEW_LIMIT && (
          <button type="button" className="link multi-more-btn" onClick={() => setExpanded(false)}>
            <Trans>Show fewer</Trans>
          </button>
        )}
      </div>
    </div>
  );
}

function SetMemberChips({
  members,
  emptyText,
  onSelectSubset,
}: {
  members: readonly SetMemberSummary[];
  emptyText: string;
  onSelectSubset?: (ids: string[]) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  if (members.length === 0) return <span className="muted">{emptyText}</span>;

  const visible = expanded ? members : members.slice(0, CHIP_PREVIEW_LIMIT + 2);
  const hidden = members.length - visible.length;

  return (
    <div className="multi-chips">
      {visible.map((m) => (
        <button
          key={m.key}
          type="button"
          className={`multi-chip ${m.all ? "multi-chip-all" : ""}`}
          disabled={!onSelectSubset}
          title={
            onSelectSubset
              ? tr`Select ${plural({ count: m.count }, { one: "# torrent", other: "# torrents" })} with "${{ value: m.label }}"`
              : m.label
          }
          onClick={() => onSelectSubset?.(m.ids)}
        >
          <span className="multi-chip-label" dir="auto">{m.label}</span>
          <span className="multi-chip-count">{m.all ? tr`all` : m.count}</span>
        </button>
      ))}
      {hidden > 0 && (
        <button type="button" className="link multi-more-btn" onClick={() => setExpanded(true)}>
          {tr`+${{ count: hidden }} more`}
        </button>
      )}
      {expanded && members.length > CHIP_PREVIEW_LIMIT + 2 && (
        <button type="button" className="link multi-more-btn" onClick={() => setExpanded(false)}>
          <Trans>Show fewer</Trans>
        </button>
      )}
    </div>
  );
}

function toneClass(tone?: BucketTone): string {
  if (tone === "err") return "error-text";
  if (tone === "ok") return "trackers-stat-ok";
  if (tone === "warn") return "multi-tone-warn";
  return "";
}

function toneChipClass(tone?: BucketTone): string {
  if (tone === "err") return "multi-chip-err";
  if (tone === "warn") return "multi-chip-warn";
  if (tone === "ok") return "multi-chip-ok";
  return "";
}

function BulkLabelInline({
  ids,
  summary,
  suggestions,
  onSaved,
}: {
  ids: readonly string[];
  summary: BucketSummary<string | null>;
  suggestions: readonly string[];
  onSaved: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(nextLabel: string) {
    setBusy(true);
    setError(null);
    try {
      const report = await api.bulkEdit({ ids: [...ids], label: nextLabel.trim() });
      setEditing(false);
      onSaved();
      if (report.failed.length > 0) {
        showToast(tr`Updated ${{ ok: report.updated.length }} of ${{ total: ids.length }}; ${{ failed: report.failed.length }} failed`, "err");
      } else {
        showToast(
          nextLabel.trim()
            ? tr`Set label "${{ label: nextLabel.trim() }}" on ${plural({ count: ids.length }, { one: "# torrent", other: "# torrents" })}`
            : tr`Cleared label on ${plural({ count: ids.length }, { one: "# torrent", other: "# torrents" })}`,
          "ok",
        );
      }
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  if (!editing) {
    return (
      <button
        type="button"
        className="link multi-inline-action"
        onClick={() => {
          setValue(summary.kind === "same" ? (summary.bucket.value ?? "") : "");
          setError(null);
          setEditing(true);
        }}
      >
        <Trans>Change</Trans>
      </button>
    );
  }

  return (
    <form
      className="inline-edit multi-inline-form"
      onSubmit={(e) => {
        e.preventDefault();
        void submit(value);
      }}
    >
      <input
        list="multi-bulk-labels"
        aria-label={tr`Label for selected torrents`}
        placeholder={summary.kind === "mixed" ? tr`Mixed` : tr`none`}
        value={value}
        disabled={busy}
        onChange={(e) => setValue(e.target.value)}
      />
      <datalist id="multi-bulk-labels">
        {suggestions.map((l) => (
          <option key={l} value={l} />
        ))}
      </datalist>
      <button type="submit" disabled={busy}>
        <Trans>Save</Trans>
      </button>
      <button type="button" disabled={busy} onClick={() => void submit("")}>
        <Trans>Clear</Trans>
      </button>
      <button type="button" disabled={busy} onClick={() => setEditing(false)}>
        <Trans>Cancel</Trans>
      </button>
      {error && <span className="error-text">{said(error)}</span>}
    </form>
  );
}

function BulkLimitsInline({
  ids,
  settings,
  onSaved,
}: {
  ids: readonly string[];
  settings: readonly TorrentSettings[];
  onSaved: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [down, setDown] = useState("");
  const [up, setUp] = useState("");
  const [peers, setPeers] = useState("");
  const [slots, setSlots] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function open() {
    const downs = new Set(settings.map((s) => s.limits.downloadRate));
    const ups = new Set(settings.map((s) => s.limits.uploadRate));
    const conns = new Set(settings.map((s) => s.limits.maxConnections));
    const upslots = new Set(settings.map((s) => s.limits.uploadSlots));
    setDown(downs.size === 1 ? String(toKiB([...downs][0]!)) : "");
    setUp(ups.size === 1 ? String(toKiB([...ups][0]!)) : "");
    setPeers(conns.size === 1 && [...conns][0] != null ? String([...conns][0]) : "");
    setSlots(upslots.size === 1 && [...upslots][0] != null ? String([...upslots][0]) : "");
    setError(null);
    setEditing(true);
  }

  async function save() {
    const limits: NonNullable<BulkEdit["limits"]> = {};
    let any = false;
    const parseNonNeg = (raw: string): number | null => {
      if (raw.trim() === "") return null;
      const n = Number(raw);
      return Number.isFinite(n) && n >= 0 ? Math.floor(n) : null;
    };
    const d = parseNonNeg(down);
    const u = parseNonNeg(up);
    const p = parseNonNeg(peers);
    const s = parseNonNeg(slots);
    if (d !== null) {
      limits.downloadRate = fromKiB(d);
      any = true;
    }
    if (u !== null) {
      limits.uploadRate = fromKiB(u);
      any = true;
    }
    if (p !== null) {
      limits.maxConnections = p;
      any = true;
    }
    if (s !== null) {
      limits.uploadSlots = s;
      any = true;
    }
    if (!any) {
      setEditing(false);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const report = await api.bulkEdit({ ids: [...ids], limits });
      setEditing(false);
      onSaved();
      if (report.failed.length > 0) {
        showToast(tr`Updated ${{ ok: report.updated.length }} of ${{ total: ids.length }}; ${{ failed: report.failed.length }} failed`, "err");
      } else {
        showToast(tr`Updated limits on ${plural({ count: ids.length }, { one: "# torrent", other: "# torrents" })}`, "ok");
      }
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  if (!editing) {
    return (
      <button type="button" className="link multi-inline-action" onClick={open}>
        <Trans>Change</Trans>
      </button>
    );
  }

  return (
    <form
      className="inline-edit multi-inline-form"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <label>
        ↓{" "}
        <input
          type="number"
          min={0}
          aria-label={tr`Download limit in KiB/s`}
          value={down}
          placeholder={tr`keep`}
          disabled={busy}
          onChange={(e) => setDown(e.target.value)}
        />
      </label>
      <label>
        ↑{" "}
        <input
          type="number"
          min={0}
          aria-label={tr`Upload limit in KiB/s`}
          value={up}
          placeholder={tr`keep`}
          disabled={busy}
          onChange={(e) => setUp(e.target.value)}
        />
      </label>
      <label>
        <Trans>Peers</Trans>{" "}
        <input
          type="number"
          min={0}
          aria-label={tr`Most peers`}
          value={peers}
          placeholder={tr`keep`}
          disabled={busy}
          onChange={(e) => setPeers(e.target.value)}
        />
      </label>
      <label>
        <Trans>Slots</Trans>{" "}
        <input
          type="number"
          min={0}
          aria-label={tr`Upload slots`}
          value={slots}
          placeholder={tr`keep`}
          disabled={busy}
          onChange={(e) => setSlots(e.target.value)}
        />
      </label>
      <button type="submit" disabled={busy}>
        <Trans>Save</Trans>
      </button>
      <button type="button" disabled={busy} onClick={() => setEditing(false)}>
        <Trans>Cancel</Trans>
      </button>
      <span className="muted">
        <Trans>KiB/s; empty keeps each torrent&apos;s own, 0 removes limit.</Trans>
      </span>
      {error && <span className="error-text">{said(error)}</span>}
    </form>
  );
}

function BulkUnwantedInline({
  ids,
  summary,
  onSaved,
}: {
  ids: readonly string[];
  summary: BucketSummary<UnwantedPolicy>;
  onSaved: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const current = summary.kind === "same" ? summary.bucket.value : "";

  async function apply(policy: UnwantedPolicy) {
    setBusy(true);
    try {
      const report = await api.bulkEdit({ ids: [...ids], unwantedPolicy: policy });
      onSaved();
      if (report.failed.length > 0) {
        showToast(tr`Updated ${{ ok: report.updated.length }} of ${{ total: ids.length }}; ${{ failed: report.failed.length }} failed`, "err");
      } else {
        showToast(tr`Updated deselected files policy on ${plural({ count: ids.length }, { one: "# torrent", other: "# torrents" })}`, "ok");
      }
    } catch (e) {
      showToast(describeError(e) ?? tr`Request failed`, "err");
    } finally {
      setBusy(false);
    }
  }

  return (
    <select
      aria-label={tr`What happens to deselected files`}
      value={current}
      disabled={busy}
      onChange={(e) => {
        const val = e.target.value;
        if (val === "hold" || val === "delete") void apply(val);
      }}
    >
      {current === "" && (
        <option value="" disabled>
          <Trans>Keep as is (Mixed)</Trans>
        </option>
      )}
      <option value="hold">
        <Trans>Move to the held area</Trans>
      </option>
      <option value="delete">
        <Trans>Delete</Trans>
      </option>
    </select>
  );
}

/** Multi-torrent General tab: grouped common-vs-differences summary table + capped Compare view. */
export function MultiGeneralTab({
  torrents,
  settings,
  labels,
  readOnly,
  onSelectSubset,
  onEditAll,
  onSettingsChanged,
  initialMode = "summary",
  initialDiffOnly = false,
}: {
  torrents: readonly TorrentSummary[];
  settings: readonly TorrentSettings[] | null;
  labels: readonly string[];
  readOnly: boolean;
  onSelectSubset?: (ids: string[]) => void;
  onEditAll?: () => void;
  onSettingsChanged?: () => void;
  initialMode?: "summary" | "compare";
  initialDiffOnly?: boolean;
}) {
  const canCompare = torrents.length >= 2 && torrents.length <= COMPARE_MAX_TORRENTS;
  const [mode, setMode] = useState<"summary" | "compare">(initialMode);
  const [diffOnly, setDiffOnly] = useState(initialDiffOnly);
  const effectiveMode = canCompare ? mode : "summary";

  const ids = useMemo(() => torrents.map((t) => t.id), [torrents]);
  const overview = useMemo(() => buildSelectionOverview(torrents), [torrents]);
  const settingsById = useMemo(() => new Map((settings ?? []).map((s) => [s.id, s])), [settings]);

  const statusSummary = useMemo(
    () =>
      summarizeBuckets(
        torrents,
        (t) => t.id,
        (t) => {
          const info = torrentStatusInfo(t);
          return { key: info.key, label: info.label, value: info.label, tone: info.tone };
        },
      ),
    [torrents],
  );
  const savePathSummary = useMemo(
    () =>
      summarizeBuckets(
        torrents,
        (t) => t.id,
        (t) => ({ key: t.savePath, label: t.savePath, value: t.savePath }),
      ),
    [torrents],
  );
  const unfinishedSummary = useMemo(() => {
    const anyUnfinished = torrents.some((t) => t.unfinishedDir);
    if (!anyUnfinished) return null;
    return summarizeBuckets(
      torrents,
      (t) => t.id,
      (t) => ({
        key: t.unfinishedDir ?? "",
        label: t.unfinishedDir ?? tr`Save folder`,
        value: t.unfinishedDir,
      }),
    );
  }, [torrents]);
  const labelSummary = useMemo(
    () =>
      summarizeBuckets(
        torrents,
        (t) => t.id,
        (t) => ({
          key: t.label ?? "",
          label: t.label ?? tr`None`,
          value: t.label,
        }),
      ),
    [torrents],
  );
  const tagMembers = useMemo(
    () => summarizeSetMembers(torrents, (t) => t.id, (t) => t.tags ?? []),
    [torrents],
  );
  const tagsDiffer = useMemo(() => {
    if (torrents.length <= 1) return false;
    const first = (torrents[0]!.tags ?? []).join("\0");
    return torrents.some((t) => (t.tags ?? []).join("\0") !== first);
  }, [torrents]);
  const groupSummary = useMemo(
    () =>
      summarizeBuckets(
        torrents,
        (t) => t.id,
        (t) => ({
          key: t.group ?? "",
          label: t.group ?? tr`None`,
          value: t.group,
        }),
      ),
    [torrents],
  );
  const trackerMembers = useMemo(
    () => summarizeSetMembers(torrents, (t) => t.id, (t) => t.trackers ?? []),
    [torrents],
  );
  const trackersDiffer = useMemo(() => {
    if (torrents.length <= 1) return false;
    const first = [...new Set(torrents[0]!.trackers ?? [])].sort().join("\0");
    return torrents.some((t) => [...new Set(t.trackers ?? [])].sort().join("\0") !== first);
  }, [torrents]);
  const privateSummary = useMemo(
    () =>
      summarizeBuckets(
        torrents,
        (t) => t.id,
        (t) => ({
          key: t.private ? "yes" : "no",
          label: t.private ? tr`Yes: trackers only` : tr`No (public)`,
          value: t.private,
        }),
      ),
    [torrents],
  );
  const limitsSummary = useMemo(() => {
    if (!settings) return null;
    return summarizeBuckets(
      settings,
      (s) => s.id,
      (s) => ({
        key: limitsKey(s.limits),
        label: formatLimitsBrief(s.limits),
        value: s.limits,
      }),
    );
  }, [settings]);
  const seedLimitsSummary = useMemo(() => {
    if (!settings) return null;
    return summarizeBuckets(
      settings,
      (s) => s.id,
      (s) => ({
        key: seedLimitsKey(s.seedLimits),
        label: formatSeedLimitsBrief(s.seedLimits),
        value: s.seedLimits,
      }),
    );
  }, [settings]);
  const unwantedSummary = useMemo(() => {
    if (!settings) return null;
    return summarizeBuckets(
      settings,
      (s) => s.id,
      (s) => ({
        key: s.unwantedPolicy,
        label: unwantedLabel(s.unwantedPolicy),
        value: s.unwantedPolicy,
      }),
    );
  }, [settings]);

  const addedRange = useMemo(() => summarizeNumbers(torrents.map((t) => t.addedAt)), [torrents]);
  const completedTimes = useMemo(
    () => torrents.map((t) => t.completedAt).filter((v): v is number => v != null),
    [torrents],
  );
  const completedRange = useMemo(() => summarizeNumbers(completedTimes), [completedTimes]);

  interface SummaryRowDef {
    key: string;
    label: string;
    differs: boolean;
    content: React.ReactNode;
    editor?: React.ReactNode;
  }

  const summaryRows: SummaryRowDef[] = [
    {
      key: "status",
      label: tr`Status`,
      differs: statusSummary.kind === "mixed",
      content: <BucketValue summary={statusSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
    },
    {
      key: "progress",
      label: tr`Progress`,
      differs: !overview.progressRange.allSame,
      content: (
        <div className="multi-progress-cell">
          <div className="file-progress">
            <span className="file-progress-bar" aria-hidden="true">
              <span
                className={`file-progress-fill ${overview.weightedProgress >= 1 ? "done" : ""}`}
                style={{ width: `${Math.min(100, overview.weightedProgress * 100)}%`, display: "block" }}
              />
            </span>
            <span>{formatPercent(overview.weightedProgress)}</span>
          </div>
          {!overview.progressRange.allSame && (
            <span className="muted">
              {tr`(${{ min: formatPercent(overview.progressRange.min) }} – ${{ max: formatPercent(overview.progressRange.max) }})`}
            </span>
          )}
        </div>
      ),
    },
    {
      key: "size",
      label: tr`Size`,
      differs: !overview.sizeRange.allSame,
      content: (
        <span className="multi-metric-line">
          <strong>{formatBytes(overview.totalSize)}</strong>{" "}
          <span className="muted">
            <Trans>total</Trans>
          </span>
          {!overview.sizeRange.allSame && (
            <span className="muted">
              {" "}
              · {formatBytes(overview.sizeRange.min)} – {formatBytes(overview.sizeRange.max)}
            </span>
          )}
          {overview.totalLibraryBytes > 0 && (
            <span className="muted">
              {" "}
              · {tr`${{ bytes: formatBytes(overview.totalLibraryBytes) }} from library`}
            </span>
          )}
        </span>
      ),
    },
    {
      key: "transfer",
      label: tr`Transfer`,
      differs: torrents.some((t) => t.downloaded !== torrents[0]!.downloaded || t.uploaded !== torrents[0]!.uploaded),
      content: (
        <span className="multi-metric-line">
          <span>
            <Trans>Down {ph({ downloaded: formatBytes(overview.totalDownloaded) })}</Trans>
          </span>
          <span className="muted"> · </span>
          <span>
            <Trans>
              Up {ph({ uploaded: formatBytes(overview.totalUploaded) })} (ratio {ph({ ratio: formatRatio(overview.totalUploaded, overview.totalDownloaded) })})
            </Trans>
          </span>
          {(overview.totalDownRate > 0 || overview.totalUpRate > 0) && (
            <span className="muted">
              {" "}
              · ↓ {formatRate(overview.totalDownRate) || NO_RATE} ↑ {formatRate(overview.totalUpRate) || NO_RATE}
            </span>
          )}
        </span>
      ),
    },
    {
      key: "peers",
      label: tr`Peers`,
      differs: torrents.some((t) => t.peers !== torrents[0]!.peers),
      content: (
        <span>
          {tr`${{ peers: overview.totalPeers }} connected, ${{ seeds: overview.totalSeeds }} of them seeds`}
        </span>
      ),
    },
    {
      key: "savePath",
      label: tr`Save path`,
      differs: savePathSummary.kind === "mixed",
      content: <BucketValue summary={savePathSummary} total={torrents.length} mono copyable onSelectSubset={onSelectSubset} />,
    },
    ...(unfinishedSummary
      ? [
          {
            key: "unfinishedDir",
            label: tr`Unfinished files`,
            differs: unfinishedSummary.kind === "mixed",
            content: <BucketValue summary={unfinishedSummary} total={torrents.length} mono onSelectSubset={onSelectSubset} />,
          },
        ]
      : []),
    {
      key: "label",
      label: tr`Label`,
      differs: labelSummary.kind === "mixed",
      content: <BucketValue summary={labelSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
      editor: !readOnly ? (
        <BulkLabelInline
          ids={ids}
          summary={labelSummary}
          suggestions={labels}
          onSaved={() => onSettingsChanged?.()}
        />
      ) : undefined,
    },
    {
      key: "tags",
      label: tr`Tags`,
      differs: tagsDiffer,
      content: <SetMemberChips members={tagMembers} emptyText={tr`None`} onSelectSubset={onSelectSubset} />,
    },
    {
      key: "group",
      label: tr`Group`,
      differs: groupSummary.kind === "mixed",
      content: <BucketValue summary={groupSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
    },
    {
      key: "trackers",
      label: tr`Trackers`,
      differs: trackersDiffer,
      content: <SetMemberChips members={trackerMembers} emptyText={tr`None`} onSelectSubset={onSelectSubset} />,
    },
    ...(limitsSummary
      ? [
          {
            key: "limits",
            label: tr`Limits`,
            differs: limitsSummary.kind === "mixed",
            content: <BucketValue summary={limitsSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
            editor:
              !readOnly && settings ? (
                <BulkLimitsInline ids={ids} settings={settings} onSaved={() => onSettingsChanged?.()} />
              ) : undefined,
          },
        ]
      : []),
    ...(seedLimitsSummary
      ? [
          {
            key: "seedLimits",
            label: tr`Seeding limits`,
            differs: seedLimitsSummary.kind === "mixed",
            content: <BucketValue summary={seedLimitsSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
          },
        ]
      : []),
    ...(unwantedSummary
      ? [
          {
            key: "unwanted",
            label: tr`Deselected files`,
            differs: unwantedSummary.kind === "mixed",
            content: readOnly ? (
              <BucketValue summary={unwantedSummary} total={torrents.length} onSelectSubset={onSelectSubset} />
            ) : (
              <div className="multi-unwanted-cell">
                <BulkUnwantedInline ids={ids} summary={unwantedSummary} onSaved={() => onSettingsChanged?.()} />
                {unwantedSummary.kind === "mixed" && (
                  <BucketValue summary={unwantedSummary} total={torrents.length} onSelectSubset={onSelectSubset} />
                )}
              </div>
            ),
          },
        ]
      : []),
    {
      key: "private",
      label: tr`Private`,
      differs: privateSummary.kind === "mixed",
      content: <BucketValue summary={privateSummary} total={torrents.length} onSelectSubset={onSelectSubset} />,
    },
    {
      key: "added",
      label: tr`Added`,
      differs: !addedRange.allSame,
      content: addedRange.allSame ? (
        <span>{formatDateTime(addedRange.min)}</span>
      ) : (
        <span>
          {formatDateTime(addedRange.min)} <span className="muted">–</span> {formatDateTime(addedRange.max)}
        </span>
      ),
    },
    ...(completedTimes.length > 0
      ? [
          {
            key: "completed",
            label: tr`Completed`,
            differs: completedTimes.length !== torrents.length || !completedRange.allSame,
            content: (
              <span>
                {completedTimes.length < torrents.length && (
                  <span className="muted">
                    {tr`${{ done: completedTimes.length }} of ${{ total: torrents.length }} · `}
                  </span>
                )}
                {completedRange.allSame
                  ? formatDateTime(completedRange.min)
                  : `${formatDateTime(completedRange.min)} – ${formatDateTime(completedRange.max)}`}
              </span>
            ),
          },
        ]
      : []),
  ];

  // Side-by-side Compare rows (when 2 <= N <= COMPARE_MAX_TORRENTS).
  interface CompareRowDef {
    key: string;
    label: string;
    differs: boolean;
    cells: React.ReactNode[];
    mono?: boolean;
  }

  const compareRows = useMemo((): CompareRowDef[] => {
    if (!canCompare) return [];
    const build = (
      key: string,
      label: string,
      rawKey: (t: TorrentSummary) => string,
      render: (t: TorrentSummary) => React.ReactNode,
      mono = false,
    ): CompareRowDef => {
      const keys = new Set(torrents.map(rawKey));
      return { key, label, differs: keys.size > 1, cells: torrents.map(render), mono };
    };

    const rows: CompareRowDef[] = [
      build(
        "status",
        tr`Status`,
        (t) => torrentStatusInfo(t).detail,
        (t) => {
          const info = torrentStatusInfo(t);
          return <span className={toneClass(info.tone)}>{info.detail}</span>;
        },
      ),
      build(
        "progress",
        tr`Progress`,
        (t) => formatPercent(t.progress),
        (t) => (
          <div className="file-progress">
            <span className="file-progress-bar" aria-hidden="true">
              <span
                className={`file-progress-fill ${t.progress >= 1 ? "done" : ""}`}
                style={{ width: `${Math.min(100, t.progress * 100)}%`, display: "block" }}
              />
            </span>
            <span>{formatPercent(t.progress)}</span>
          </div>
        ),
      ),
      build("size", tr`Size`, (t) => String(t.size), (t) => formatBytes(t.size)),
      build(
        "transfer",
        tr`Down / Up`,
        (t) => `${t.downloaded}|${t.uploaded}`,
        (t) => `${formatBytes(t.downloaded)} / ${formatBytes(t.uploaded)} (${formatRatio(t.uploaded, t.downloaded)})`,
      ),
      build(
        "speed",
        tr`Speed`,
        (t) => `${t.downloadRate}|${t.uploadRate}`,
        (t) =>
          t.downloadRate > 0 || t.uploadRate > 0 ? (
            <span>
              ↓ {formatRate(t.downloadRate) || NO_RATE} ↑ {formatRate(t.uploadRate) || NO_RATE}
            </span>
          ) : (
            <span className="muted">—</span>
          ),
      ),
      build("peers", tr`Peers`, (t) => `${t.peers}|${t.seeds}`, (t) => tr`${{ peers: t.peers }} (${{ seeds: t.seeds }} seeds)`),
      build("savePath", tr`Save path`, (t) => t.savePath, (t) => <code>{t.savePath}</code>, true),
      ...(torrents.some((t) => t.unfinishedDir)
        ? [
            build(
              "unfinishedDir",
              tr`Unfinished files`,
              (t) => t.unfinishedDir ?? "",
              (t) => (t.unfinishedDir ? <code>{t.unfinishedDir}</code> : <span className="muted">—</span>),
              true,
            ),
          ]
        : []),
      build("label", tr`Label`, (t) => t.label ?? "", (t) => t.label ?? <span className="muted">—</span>),
      build(
        "tags",
        tr`Tags`,
        (t) => (t.tags ?? []).join("\0"),
        (t) => ((t.tags ?? []).length > 0 ? (t.tags ?? []).join(", ") : <span className="muted">—</span>),
      ),
      build("group", tr`Group`, (t) => t.group ?? "", (t) => t.group ?? <span className="muted">—</span>),
      build(
        "trackers",
        tr`Trackers`,
        (t) => (t.trackers ?? []).join("\0"),
        (t) => ((t.trackers ?? []).length > 0 ? (t.trackers ?? []).join(", ") : <span className="muted">—</span>),
      ),
      ...(settings
        ? [
            build(
              "limits",
              tr`Limits`,
              (t) => {
                const s = settingsById.get(t.id);
                return s ? limitsKey(s.limits) : "";
              },
              (t) => {
                const s = settingsById.get(t.id);
                return s ? formatLimitsBrief(s.limits) : <span className="muted">—</span>;
              },
            ),
            build(
              "seedLimits",
              tr`Seeding limits`,
              (t) => {
                const s = settingsById.get(t.id);
                return s ? seedLimitsKey(s.seedLimits) : "";
              },
              (t) => {
                const s = settingsById.get(t.id);
                return s ? formatSeedLimitsBrief(s.seedLimits) : <span className="muted">—</span>;
              },
            ),
            build(
              "unwanted",
              tr`Deselected files`,
              (t) => settingsById.get(t.id)?.unwantedPolicy ?? "",
              (t) => {
                const s = settingsById.get(t.id);
                return s ? unwantedLabel(s.unwantedPolicy) : <span className="muted">—</span>;
              },
            ),
          ]
        : []),
      build("private", tr`Private`, (t) => String(t.private), (t) => (t.private ? tr`Yes` : tr`No`)),
      build("queue", tr`Queue`, (t) => `${t.queuePosition}|${t.forced}`, (t) => (t.forced ? tr`#${{ n: t.queuePosition + 1 }} (forced)` : `#${t.queuePosition + 1}`)),
      build("added", tr`Added`, (t) => String(t.addedAt), (t) => formatDateTime(t.addedAt)),
    ];
    return rows;
  }, [canCompare, torrents, settings, settingsById]);

  const diffCount =
    effectiveMode === "compare"
      ? compareRows.filter((r) => r.differs).length
      : summaryRows.filter((r) => r.differs).length;

  const shownSummaryRows = diffOnly ? summaryRows.filter((r) => r.differs) : summaryRows;
  const shownCompareRows = diffOnly ? compareRows.filter((r) => r.differs) : compareRows;

  return (
    <div className="multi-general">
      <div className="multi-overview-bar">
        <div className="multi-overview-stats">
          <strong>{plural({ count: overview.count }, { one: "# torrent", other: "# torrents" })}</strong>
          <span>{formatBytes(overview.totalSize)}</span>
          <span>{formatPercent(overview.weightedProgress)}</span>
          {overview.totalDownRate > 0 && <span>↓ {formatRate(overview.totalDownRate)}</span>}
          {overview.totalUpRate > 0 && <span>↑ {formatRate(overview.totalUpRate)}</span>}
          {overview.errorCount > 0 && (
            <span className="trackers-stat-err">
              {plural({ count: overview.errorCount }, { one: "# error", other: "# errors" })}
            </span>
          )}
          {overview.lowSpaceCount > 0 && (
            <span className="multi-tone-warn">
              {tr`${{ count: overview.lowSpaceCount }} low space`}
            </span>
          )}
          {overview.waitingCount > 0 && (
            <span className="multi-tone-warn">
              {tr`${{ count: overview.waitingCount }} in another client`}
            </span>
          )}
        </div>

        <div className="multi-overview-controls">
          <div className="segmented" role="group" aria-label={tr`Multi-torrent layout`}>
            <button
              type="button"
              className={effectiveMode === "summary" ? "active" : undefined}
              aria-pressed={effectiveMode === "summary"}
              onClick={() => setMode("summary")}
            >
              <Trans>Summary</Trans>
            </button>
            <button
              type="button"
              className={effectiveMode === "compare" ? "active" : undefined}
              aria-pressed={effectiveMode === "compare"}
              disabled={!canCompare}
              title={
                canCompare
                  ? tr`Compare selected torrents side by side`
                  : tr`Side-by-side compare is available for up to ${{ max: COMPARE_MAX_TORRENTS }} torrents`
              }
              onClick={() => setMode("compare")}
            >
              <Trans>Compare</Trans>
            </button>
          </div>
          <label className="check multi-diff-toggle">
            <input type="checkbox" checked={diffOnly} onChange={(e) => setDiffOnly(e.target.checked)} />
            <span>
              <Trans>Differences only ({ph({ count: diffCount })})</Trans>
            </span>
          </label>
          {!readOnly && onEditAll && (
            <button type="button" className="multi-edit-all-btn" onClick={onEditAll}>
              <IconEdit size={13} /> <Trans>Edit all…</Trans>
            </button>
          )}
        </div>
      </div>

      {!canCompare && mode === "compare" && (
        <p className="hint muted">
          <Trans>
            {ph({ count: torrents.length })} torrents selected — showing the grouped summary table (side-by-side compare supports up to{" "}
            {ph({ max: COMPARE_MAX_TORRENTS })}).
          </Trans>
        </p>
      )}

      {effectiveMode === "summary" ? (
        shownSummaryRows.length === 0 ? (
          <p className="muted">
            <Trans>All shown properties match across these {ph({ count: torrents.length })} torrents.</Trans>
          </p>
        ) : (
          <div className="multi-table-wrap">
            <table className="multi-table">
              <thead>
                <tr>
                  <th className="multi-col-prop">
                    <Trans>Property</Trans>
                  </th>
                  <th>
                    <Trans>Value / Differences</Trans>
                  </th>
                </tr>
              </thead>
              <tbody>
                {shownSummaryRows.map((row) => (
                  <tr key={row.key} className={row.differs ? "multi-row-diff" : "multi-row-same"}>
                    <th scope="row" className="multi-prop-cell">
                      <span>{row.label}</span>
                      {row.differs && <span className="multi-diff-dot" title={tr`Differs across selection`} aria-hidden="true" />}
                    </th>
                    <td className="multi-val-cell">
                      <div className="multi-val-line">
                        {row.content}
                        {row.editor}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )
      ) : shownCompareRows.length === 0 ? (
        <p className="muted">
          <Trans>All shown properties match across these {ph({ count: torrents.length })} torrents.</Trans>
        </p>
      ) : (
        <div className="compare-table-wrap">
          <table className="compare-table">
            <thead>
              <tr>
                <th className="compare-sticky-col">
                  <Trans>Property</Trans>
                </th>
                {torrents.map((t) => (
                  <th key={t.id} className="compare-torrent-col">
                    {onSelectSubset ? (
                      <button
                        type="button"
                        className="compare-torrent-btn"
                        title={tr`Inspect only "${{ name: t.name }}"`}
                        onClick={() => onSelectSubset([t.id])}
                      >
                        {t.name}
                      </button>
                    ) : (
                      <span className="compare-torrent-name" dir="auto" title={t.name}>
                        {t.name}
                      </span>
                    )}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {shownCompareRows.map((row) => (
                <tr key={row.key} className={row.differs ? "compare-row-diff" : "compare-row-same"}>
                  <th scope="row" className="compare-sticky-col">
                    <span>{row.label}</span>
                    {row.differs && <span className="multi-diff-dot" title={tr`Differs across selection`} aria-hidden="true" />}
                  </th>
                  {row.cells.map((cell, i) => (
                    <td key={torrents[i]!.id} className={row.mono ? "cell-path" : undefined}>
                      {cell}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/** Multi-torrent Trackers tab: aggregated by announce URL with torrent counts, status counts, and swarm stats. */
export function MultiTrackersTab({
  torrents,
  settingsById,
  detailsById,
  readOnly,
  statusCapNeeded,
  loadingDetails,
  loadedDetailsCount,
  targetDetailsTotal,
  onLoadAll,
  onLoadCap,
  onSelectSubset,
  onEditAll,
}: {
  torrents: readonly TorrentSummary[];
  settingsById: ReadonlyMap<string, TorrentSettings>;
  detailsById: ReadonlyMap<string, TorrentDetail>;
  readOnly: boolean;
  statusCapNeeded: boolean;
  loadingDetails: boolean;
  loadedDetailsCount: number;
  targetDetailsTotal: number;
  onLoadAll?: () => void;
  onLoadCap?: () => void;
  onSelectSubset?: (ids: string[]) => void;
  onEditAll?: () => void;
}) {
  const [menu, setMenu] = useState<{ anchor: Point; tracker: AggregatedTracker } | null>(null);
  const aggregated = useMemo(
    () => aggregateTrackers(torrents, settingsById, detailsById),
    [torrents, settingsById, detailsById],
  );

  if (aggregated.length === 0) {
    return (
      <div className="trackers-empty">
        <p className="muted">
          <Trans>None of the selected torrents lists a tracker.</Trans>
        </p>
        {!readOnly && onEditAll && (
          <button type="button" className="trackers-edit-btn" onClick={onEditAll}>
            <IconEdit size={13} /> <Trans>Edit trackers…</Trans>
          </button>
        )}
      </div>
    );
  }

  const sharedCount = aggregated.filter((t) => t.count === torrents.length).length;
  const totalErrors = aggregated.reduce((n, t) => n + t.errorCount, 0);

  return (
    <>
      <div className="trackers-bar">
        <div className="trackers-summary">
          <span>{plural({ count: aggregated.length }, { one: "# tracker", other: "# trackers" })}</span>
          {sharedCount > 0 && (
            <span>
              {tr`${{ count: sharedCount }} on all ${{ total: torrents.length }}`}
            </span>
          )}
          {totalErrors > 0 && (
            <span className="trackers-stat-err">
              {plural({ count: totalErrors }, { one: "# error", other: "# errors" })}
            </span>
          )}
          {loadingDetails && (
            <span className="muted">
              {tr`Loading live status (${{ done: loadedDetailsCount }}/${{ total: targetDetailsTotal }})…`}
            </span>
          )}
        </div>
        <div className="trackers-actions">
          {statusCapNeeded && onLoadCap && (
            <button type="button" className="trackers-edit-btn" onClick={onLoadCap}>
              {tr`Load status (first ${{ cap: AUTO_LOAD_DETAIL_CAP }})`}
            </button>
          )}
          {statusCapNeeded && onLoadAll && (
            <button type="button" className="trackers-edit-btn" onClick={onLoadAll}>
              {tr`Load all ${{ count: torrents.length }}`}
            </button>
          )}
          {!readOnly && onEditAll && (
            <button type="button" className="trackers-edit-btn" onClick={onEditAll}>
              <IconEdit size={13} /> <Trans>Edit trackers…</Trans>
            </button>
          )}
        </div>
      </div>

      <div className="trackers-table-wrap">
        <table className="trackers-table multi-trackers-table">
          <thead>
            <tr>
              <th>
                <Trans>Tracker</Trans>
              </th>
              <th className="multi-col-count">
                <Trans>Torrents</Trans>
              </th>
              <th>
                <Trans>Status</Trans>
              </th>
              <th className="end">
                <Trans>Swarm</Trans>
              </th>
            </tr>
          </thead>
          <tbody>
            {aggregated.map((t) => {
              const allHave = t.count === torrents.length;
              return (
                <tr
                  key={t.url}
                  className={t.errorCount > 0 ? "tracker-row tracker-row-error" : "tracker-row"}
                  onContextMenu={(e) => {
                    if (e.shiftKey) return;
                    e.preventDefault();
                    e.stopPropagation();
                    setMenu({ anchor: { x: e.clientX, y: e.clientY }, tracker: t });
                  }}
                >
                  <td className="tracker-cell-url">
                    <div className="tracker-head">
                      <span className="tracker-host" title={t.parsed.authority}>
                        {t.parsed.host}
                      </span>
                      {t.parsed.port && <span className="tracker-port">:{t.parsed.port}</span>}
                      {t.parsed.scheme && <span className="tracker-scheme">{t.parsed.scheme}</span>}
                      <button
                        type="button"
                        className="tracker-copy-btn"
                        title={tr`Copy announce URL`}
                        aria-label={tr`Copy announce URL for ${{ host: t.parsed.host }}`}
                        onClick={() => copy(t.url, tr`tracker URL`)}
                      >
                        <IconCopy size={12} /> <Trans>Copy</Trans>
                      </button>
                    </div>
                    {t.url !== t.parsed.host && (
                      <div className="tracker-raw-url" dir="ltr" title={t.url}>
                        <CopyableValue value={t.url} what={tr`tracker URL`} copyable={false} />
                      </div>
                    )}
                  </td>
                  <td>
                    <button
                      type="button"
                      className={`multi-chip ${allHave ? "multi-chip-all" : ""}`}
                      disabled={!onSelectSubset}
                      title={
                        onSelectSubset
                          ? tr`Select ${plural({ count: t.count }, { one: "# torrent", other: "# torrents" })} using ${{ host: t.parsed.host }}`
                          : undefined
                      }
                      onClick={() => onSelectSubset?.(t.torrentIds)}
                    >
                      {allHave ? tr`all ${{ count: torrents.length }}` : tr`${{ count: t.count }} of ${{ total: torrents.length }}`}
                    </button>
                  </td>
                  <td className="tracker-cell-status">
                    {t.statusLoadedCount === 0 ? (
                      <span className="muted">
                        <Trans>Status not loaded</Trans>
                      </span>
                    ) : (
                      <>
                        <div className="tracker-status-line">
                          {t.workingCount > 0 && (
                            <span className="tracker-badge tracker-badge-working">
                              <span className="tracker-dot" aria-hidden="true" />
                              {tr`${{ count: t.workingCount }} working`}
                            </span>
                          )}
                          {t.errorCount > 0 && (
                            <span className="tracker-badge tracker-badge-error">
                              <span className="tracker-dot" aria-hidden="true" />
                              {plural({ count: t.errorCount }, { one: "# error", other: "# errors" })}
                            </span>
                          )}
                          {t.pendingCount > 0 && (
                            <span className="tracker-badge tracker-badge-pending">
                              <span className="tracker-dot" aria-hidden="true" />
                              {tr`${{ count: t.pendingCount }} pending`}
                            </span>
                          )}
                        </div>
                        {t.errors[0] && (
                          <div className="tracker-error-msg">
                            {t.errors[0]}
                            {t.errors.length > 1 && (
                              <span className="muted"> {tr`(+${{ more: t.errors.length - 1 }} more)`}</span>
                            )}
                          </div>
                        )}
                        {t.warnings[0] && <div className="tracker-warning-msg">{t.warnings[0]}</div>}
                      </>
                    )}
                  </td>
                  <td className="tracker-cell-swarm end">
                    {t.maxSeeders != null ? (
                      <div className="tracker-swarm">
                        <Plural value={t.maxSeeders} one={<Trans><strong>#</strong> seed</Trans>} other={<Trans><strong>#</strong> seeds</Trans>} />
                        <span className="tracker-swarm-sep muted"> · </span>
                        <Plural value={t.maxLeechers ?? 0} one={<Trans><strong>#</strong> leecher</Trans>} other={<Trans><strong>#</strong> leechers</Trans>} />
                      </div>
                    ) : t.maxPeers != null ? (
                      <div className="tracker-swarm">
                        <Plural value={t.maxPeers} one={<Trans><strong>#</strong> peer</Trans>} other={<Trans><strong>#</strong> peers</Trans>} />
                      </div>
                    ) : (
                      <span className="muted">—</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {menu && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Tracker actions`}
          header={{
            title: menu.tracker.parsed.authority || menu.tracker.url,
            subtitle: tr`${{ count: menu.tracker.count }} of ${{ total: torrents.length }} torrents`,
          }}
          entries={[
            {
              kind: "action",
              id: "copy-url",
              label: tr`Copy announce URL`,
              icon: <IconCopy size={14} />,
              onSelect: () => copy(menu.tracker.url, tr`tracker URL`),
            },
            ...(onSelectSubset
              ? [
                  {
                    kind: "action" as const,
                    id: "select-using",
                    label: tr`Select ${plural({ count: menu.tracker.count }, { one: "# torrent", other: "# torrents" })}`,
                    icon: <IconFilter size={14} />,
                    onSelect: () => onSelectSubset(menu.tracker.torrentIds),
                  },
                ]
              : []),
            ...(!readOnly && onEditAll
              ? [
                  { kind: "separator" as const },
                  {
                    kind: "action" as const,
                    id: "edit-trackers",
                    label: tr`Edit trackers…`,
                    icon: <IconEdit size={14} />,
                    onSelect: onEditAll,
                  },
                ]
              : []),
          ]}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

/** Multi-torrent Peers tab: deduplicated by address across loaded torrents. */
export function MultiPeersTab({
  details,
  readOnly,
  refetch,
  onSelectSubset,
}: {
  details: readonly TorrentDetail[];
  readOnly: boolean;
  refetch: () => void;
  onSelectSubset?: (ids: string[]) => void;
}) {
  const [peerMenu, setPeerMenu] = useState<{ anchor: Point; peer: AggregatedPeer } | null>(null);
  const [banning, setBanning] = useState<string | null>(null);
  const peers = useMemo(() => aggregatePeers(details), [details]);

  if (peers.length === 0) {
    return (
      <p className="muted">
        <Trans>No peers connected across these torrents.</Trans>
      </p>
    );
  }

  const totalDown = peers.reduce((n, p) => n + p.downloadRate, 0);
  const totalUp = peers.reduce((n, p) => n + p.uploadRate, 0);

  async function banPeer(peer: AggregatedPeer) {
    setBanning(peer.address);
    try {
      await api.ban(peer.ip);
      showToast(tr`Banned ${{ ip: peer.ip }}`, "ok");
      refetch();
    } catch (e) {
      showToast(tr`Couldn't ban ${{ ip: peer.ip }}: ${{ error: describeError(e) ?? "" }}`, "err");
    } finally {
      setBanning(null);
    }
  }

  return (
    <>
      <div className="peers-summary">
        <span>{plural({ count: peers.length }, { one: "# unique peer", other: "# unique peers" })}</span>
        {totalDown > 0 && <span>↓ {formatRate(totalDown)}</span>}
        {totalUp > 0 && <span>↑ {formatRate(totalUp)}</span>}
        <span className="muted">
          <Trans>Right-click a peer for actions</Trans>
        </span>
      </div>
      <table className="files">
        <thead>
          <tr>
            <th>
              <Trans>Address</Trans>
            </th>
            <th>
              <Trans>Client</Trans>
            </th>
            <th>
              <Trans>Torrents</Trans>
            </th>
            <th>
              <Trans>Progress</Trans>
            </th>
            <th className="end">
              <Trans>Down</Trans>
            </th>
            <th className="end">
              <Trans>Up</Trans>
            </th>
            <th>
              <Trans>Flags</Trans>
            </th>
          </tr>
        </thead>
        <tbody>
          {peers.map((p) => (
            <tr
              key={p.address}
              onContextMenu={(e) => {
                if (e.shiftKey) return;
                e.preventDefault();
                e.stopPropagation();
                setPeerMenu({ anchor: { x: e.clientX, y: e.clientY }, peer: p });
              }}
            >
              <td className="cell-path">
                <CopyableValue value={p.address} what={tr`peer address`} />
                {p.flags.includes("W") && <span className="chip">WebRTC</span>}
                {!readOnly && (
                  <button
                    type="button"
                    className="peer-ban-btn"
                    disabled={banning === p.address}
                    title={tr`Ban ${{ ip: p.ip }}`}
                    onClick={() => void banPeer(p)}
                  >
                    <Trans>Ban</Trans>
                  </button>
                )}
              </td>
              <td>{p.client || <span className="muted"><Trans>unknown</Trans></span>}</td>
              <td>
                <button
                  type="button"
                  className="multi-chip"
                  disabled={!onSelectSubset}
                  title={p.torrentNames.join("\n")}
                  onClick={() => onSelectSubset?.(p.torrentIds)}
                >
                  {p.torrentIds.length === 1 ? (
                    <span className="multi-chip-label" dir="auto">{p.torrentNames[0]}</span>
                  ) : (
                    plural({ count: p.torrentIds.length }, { one: "# torrent", other: "# torrents" })
                  )}
                </button>
              </td>
              <td>{formatPercent(p.progress)}</td>
              <td className="end">{formatRate(p.downloadRate)}</td>
              <td className="end">{formatRate(p.uploadRate)}</td>
              <td>
                <code>{p.flags}</code>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {peerMenu && (
        <ContextMenu
          anchor={peerMenu.anchor}
          ariaLabel={tr`Actions for peer ${{ address: peerMenu.peer.address }}`}
          header={{
            title: peerMenu.peer.address,
            subtitle: peerMenu.peer.client || tr`Unknown client`,
          }}
          entries={[
            {
              kind: "action",
              id: "copy-address",
              label: tr`Copy address`,
              icon: <IconCopy size={14} />,
              onSelect: () => copy(peerMenu.peer.address, tr`peer address`),
            },
            ...(peerMenu.peer.ip !== peerMenu.peer.address
              ? [
                  {
                    kind: "action" as const,
                    id: "copy-ip",
                    label: tr`Copy IP (${{ ip: peerMenu.peer.ip }})`,
                    icon: <IconCopy size={14} />,
                    onSelect: () => copy(peerMenu.peer.ip, tr`peer IP`),
                  },
                ]
              : []),
            ...(!readOnly
              ? [
                  { kind: "separator" as const },
                  {
                    kind: "action" as const,
                    id: "ban-peer",
                    label: tr`Ban ${{ ip: peerMenu.peer.ip }}`,
                    icon: <IconBan size={14} />,
                    danger: true,
                    onSelect: () => void banPeer(peerMenu.peer),
                  },
                ]
              : []),
          ]}
          onClose={() => setPeerMenu(null)}
        />
      )}
    </>
  );
}

/** Prompt shown on Files / Peers when more than `AUTO_LOAD_DETAIL_CAP` torrents are selected. */
function DetailCapPrompt({
  total,
  what,
  onLoadCap,
  onLoadAll,
}: {
  total: number;
  what: "files" | "peers";
  onLoadCap: () => void;
  onLoadAll: () => void;
}) {
  return (
    <div className="multi-cap-banner">
      <p>
        {what === "files" ? (
          <Trans>
            <strong>{ph({ count: total })} torrents selected.</strong> File lists load automatically for up to{" "}
            {ph({ cap: AUTO_LOAD_DETAIL_CAP })} torrents so large selections stay quick.
          </Trans>
        ) : (
          <Trans>
            <strong>{ph({ count: total })} torrents selected.</strong> Peer lists load automatically for up to{" "}
            {ph({ cap: AUTO_LOAD_DETAIL_CAP })} torrents so large selections stay quick.
          </Trans>
        )}
      </p>
      <div className="multi-cap-actions">
        <button type="button" onClick={onLoadCap}>
          {tr`Load first ${{ cap: AUTO_LOAD_DETAIL_CAP }}`}
        </button>
        <button type="button" className="primary" onClick={onLoadAll}>
          {tr`Load all ${{ count: total }}`}
        </button>
      </div>
    </div>
  );
}

export interface MultiDetailPaneProps {
  torrents: readonly TorrentSummary[];
  labels: readonly string[];
  resizable?: boolean;
  tabRequest?: { tab: DetailTab; seq: number } | null;
  readOnly?: boolean;
  onClose?: () => void;
  onSelectSubset?: (ids: string[]) => void;
  onEditAll?: () => void;
}

export function MultiDetailPane({
  torrents,
  labels,
  resizable = false,
  tabRequest = null,
  readOnly = false,
  onClose,
  onSelectSubset,
  onEditAll,
}: MultiDetailPaneProps) {
  const [tab, setTab] = useState<MultiTab>(() => multiTab(tabRequest?.tab));
  const [height, setHeight] = useState<number>(loadDetailHeight);
  const [resizing, setResizing] = useState(false);
  const [settingsRev, setSettingsRev] = useState(0);
  const [detailNudge, setDetailNudge] = useState(0);

  // Explicit detail load target for selections exceeding AUTO_LOAD_DETAIL_CAP (reset when selection changes).
  const selectionKey = useMemo(() => torrents.map((t) => t.id).join("\0"), [torrents]);
  const [explicitLoadCount, setExplicitLoadCount] = useState<number>(0);
  useEffect(() => {
    setExplicitLoadCount(0);
  }, [selectionKey]);

  useEffect(() => {
    if (tabRequest) setTab(multiTab(tabRequest.tab));
  }, [tabRequest]);

  const ids = useMemo(() => torrents.map((t) => t.id), [torrents]);
  const { settings, error: settingsError } = useBulkSettings(ids, settingsRev);
  const settingsById = useMemo(() => new Map((settings ?? []).map((s) => [s.id, s])), [settings]);

  const withinCap = torrents.length <= AUTO_LOAD_DETAIL_CAP;
  const detailTargetCount = withinCap ? torrents.length : explicitLoadCount;
  const needsDetails = tab === "files" || tab === "peers" || tab === "trackers";
  const shouldLoadDetails = needsDetails && detailTargetCount > 0;

  const {
    details,
    loading: detailsLoading,
    loadedCount,
    targetTotal,
    error: detailsError,
  } = useMultiDetails(torrents, shouldLoadDetails, detailTargetCount, detailNudge);

  const refetchDetails = useCallback(() => {
    setDetailNudge((n) => n + 1);
    setSettingsRev((r) => r + 1);
  }, []);

  const loadedSources = useMemo(() => {
    const out: Array<{ summary: TorrentSummary; detail: TorrentDetail }> = [];
    for (const t of torrents) {
      const d = details.get(t.id);
      if (d && t.state !== "metadata") out.push({ summary: t, detail: d });
    }
    return out;
  }, [torrents, details]);

  const loadedDetailList = useMemo(
    () => torrents.map((t) => details.get(t.id)).filter((d): d is TorrentDetail => d !== undefined),
    [torrents, details],
  );

  const metadataCount = useMemo(
    () => torrents.filter((t) => t.state === "metadata").length,
    [torrents],
  );

  const totalSummaryPeers = useMemo(() => torrents.reduce((n, t) => n + t.peers, 0), [torrents]);
  const trackerCount = useMemo(() => {
    if (settings) {
      const urls = new Set<string>();
      for (const s of settings) {
        for (const u of s.trackers.flat()) urls.add(u);
      }
      return urls.size;
    }
    const hosts = new Set<string>();
    for (const t of torrents) {
      for (const h of t.trackers ?? []) hosts.add(h);
    }
    return hosts.size;
  }, [settings, torrents]);

  const loadedFilesCount = useMemo(
    () => (loadedSources.length > 0 ? loadedSources.reduce((n, s) => n + s.detail.files.length, 0) : undefined),
    [loadedSources],
  );

  const tabCounts: Partial<Record<MultiTab, number>> = {
    files: loadedFilesCount,
    peers: loadedDetailList.length > 0 ? aggregatePeers(loadedDetailList).length : totalSummaryPeers,
    trackers: trackerCount,
  };

  function startResize(e: ReactPointerEvent<HTMLDivElement>) {
    e.preventDefault();
    const startY = e.clientY;
    const startHeight = height;
    let latest = startHeight;
    setResizing(true);

    const move = (ev: globalThis.PointerEvent) => {
      latest = clampDetailHeight(startHeight + (startY - ev.clientY), window.innerHeight);
      setHeight(latest);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setResizing(false);
      saveDetailHeight(latest);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  return (
    <section
      className={`detail multi-detail ${resizable ? "detail-resizable" : ""} ${resizing ? "detail-resizing" : ""}`}
      style={resizable ? { height } : undefined}
      aria-label={tr`Details of ${{ count: torrents.length }} selected torrents`}
    >
      {resizable && (
        <div
          className="detail-resize"
          role="separator"
          aria-orientation="horizontal"
          aria-label={tr`Resize details panel`}
          aria-valuenow={height}
          tabIndex={0}
          title={tr`Drag to resize; double-click to reset height`}
          onPointerDown={startResize}
          onDoubleClick={() => {
            setHeight(DEFAULT_DETAIL_HEIGHT);
            saveDetailHeight(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowUp") {
              e.preventDefault();
              const next = clampDetailHeight(height + 24, window.innerHeight);
              setHeight(next);
              saveDetailHeight(next);
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              const next = clampDetailHeight(height - 24, window.innerHeight);
              setHeight(next);
              saveDetailHeight(next);
            }
          }}
        />
      )}

      <div className="tabs" role="tablist">
        {(["general", "files", "peers", "trackers"] as const).map((t) => {
          const count = tabCounts[t];
          return (
            <button
              key={t}
              type="button"
              role="tab"
              aria-selected={tab === t}
              className={`tab ${tab === t ? "active" : ""}`}
              onClick={() => setTab(t)}
            >
              {TAB_NAMES[t]}
              {count !== undefined && count > 0 && <span className="tab-count">{count}</span>}
            </button>
          );
        })}
        <span className="tabs-actions">
          <span className="multi-selection-pill">
            {plural({ count: torrents.length }, { one: "# selected", other: "# selected" })}
          </span>
          {onClose && (
            <button type="button" className="tabs-action" aria-label={tr`Close details`} onClick={onClose}>
              ✕
            </button>
          )}
        </span>
      </div>

      <div className="tab-body" role="tabpanel">
        {settingsError && <p className="error-text">{said(settingsError)}</p>}
        {detailsError && needsDetails && <p className="error-text">{said(detailsError)}</p>}

        {tab === "general" && (
          <MultiGeneralTab
            torrents={torrents}
            settings={settings}
            labels={labels}
            readOnly={readOnly}
            onSelectSubset={onSelectSubset}
            onEditAll={onEditAll}
            onSettingsChanged={() => setSettingsRev((r) => r + 1)}
          />
        )}

        {tab === "files" && (
          <>
            {!withinCap && explicitLoadCount === 0 ? (
              <DetailCapPrompt
                total={torrents.length}
                what="files"
                onLoadCap={() => setExplicitLoadCount(AUTO_LOAD_DETAIL_CAP)}
                onLoadAll={() => setExplicitLoadCount(torrents.length)}
              />
            ) : (
              <>
                {detailsLoading && (
                  <p className="muted multi-loading-note">
                    <Trans>
                      Loading files ({ph({ done: loadedCount })} of {ph({ total: targetTotal })} torrents)…
                    </Trans>
                  </p>
                )}
                {!withinCap && explicitLoadCount > 0 && explicitLoadCount < torrents.length && !detailsLoading && (
                  <div className="multi-partial-bar muted">
                    <span>
                      <Trans>
                        Showing files for the first {ph({ shown: explicitLoadCount })} of {ph({ total: torrents.length })} selected torrents.
                      </Trans>
                    </span>
                    <button type="button" className="link" onClick={() => setExplicitLoadCount(torrents.length)}>
                      {tr`Load all ${{ count: torrents.length }}`}
                    </button>
                  </div>
                )}
                {metadataCount > 0 && (
                  <p className="muted">
                    {plural(
                      { count: metadataCount },
                      { one: "# torrent is still fetching metadata.", other: "# torrents are still fetching metadata." },
                    )}
                  </p>
                )}
                {loadedSources.length > 0 ? (
                  <FilesTreeTab sources={loadedSources} refetch={refetchDetails} readOnly={readOnly} />
                ) : (
                  !detailsLoading && (
                    <p className="muted">
                      <Trans>No files available yet.</Trans>
                    </p>
                  )
                )}
              </>
            )}
          </>
        )}

        {tab === "peers" && (
          <>
            {!withinCap && explicitLoadCount === 0 ? (
              <DetailCapPrompt
                total={torrents.length}
                what="peers"
                onLoadCap={() => setExplicitLoadCount(AUTO_LOAD_DETAIL_CAP)}
                onLoadAll={() => setExplicitLoadCount(torrents.length)}
              />
            ) : (
              <>
                {detailsLoading && (
                  <p className="muted multi-loading-note">
                    <Trans>
                      Loading peers ({ph({ done: loadedCount })} of {ph({ total: targetTotal })} torrents)…
                    </Trans>
                  </p>
                )}
                {!withinCap && explicitLoadCount > 0 && explicitLoadCount < torrents.length && !detailsLoading && (
                  <div className="multi-partial-bar muted">
                    <span>
                      <Trans>
                        Showing peers for the first {ph({ shown: explicitLoadCount })} of {ph({ total: torrents.length })} selected torrents.
                      </Trans>
                    </span>
                    <button type="button" className="link" onClick={() => setExplicitLoadCount(torrents.length)}>
                      {tr`Load all ${{ count: torrents.length }}`}
                    </button>
                  </div>
                )}
                {(!detailsLoading || loadedDetailList.length > 0) && (
                  <MultiPeersTab
                    details={loadedDetailList}
                    readOnly={readOnly}
                    refetch={refetchDetails}
                    onSelectSubset={onSelectSubset}
                  />
                )}
              </>
            )}
          </>
        )}

        {tab === "trackers" && (
          <MultiTrackersTab
            torrents={torrents}
            settingsById={settingsById}
            detailsById={details}
            readOnly={readOnly}
            statusCapNeeded={!withinCap && explicitLoadCount < torrents.length}
            loadingDetails={detailsLoading}
            loadedDetailsCount={loadedCount}
            targetDetailsTotal={targetTotal}
            onLoadCap={!withinCap && explicitLoadCount === 0 ? () => setExplicitLoadCount(AUTO_LOAD_DETAIL_CAP) : undefined}
            onLoadAll={!withinCap && explicitLoadCount < torrents.length ? () => setExplicitLoadCount(torrents.length) : undefined}
            onSelectSubset={onSelectSubset}
            onEditAll={onEditAll}
          />
        )}
      </div>
    </section>
  );
}
