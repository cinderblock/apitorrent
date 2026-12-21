import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import type { PluginInfo } from "../api/generated/PluginInfo";
import { formatRate, NO_RATE } from "../format";
import { pluginsApi } from "../plugins/api";
import { navigate } from "../router";
import type { CategoryFilterKind, ExcludeStateFilter, StateFilter } from "../state/torrents";
import type { Point } from "./contextMenuModel";
import { IconBan, IconPlugins, IconRules, IconSettings } from "./Icons";
import { BandwidthSparkline, SingleSparkline } from "./Sparkline";
import "./detailUx.css";

export const STATUS_FILTERS: Array<[StateFilter, string]> = [
  ["all", tr`All`],
  ["active", tr`Active`],
  ["downloading", tr`Downloading`],
  ["seeding", tr`Seeding`],
  ["paused", tr`Paused`],
  ["queued", tr`Queued`],
  ["checking", tr`Checking`],
  ["moving", tr`Moving`],
  ["metadata", tr`Fetching metadata`],
  ["error", tr`Errors`],
];

const PLUGIN_STATUS_TITLE: Record<PluginInfo["status"], string> = {
  running: tr`Running`,
  starting: tr`Starting`,
  disabled: tr`Disabled`,
  failed: tr`Stopped on an error`,
  awaitingApproval: tr`Waiting for approval`,
};

interface CategorySectionProps {
  title: string;
  kind: CategoryFilterKind;
  values: ReadonlyArray<[string, number]>;
  included: readonly string[];
  excluded: readonly string[];
  /** Show only torrents with this value; `null` shows them all. */
  onPick: (value: string | null) => void;
  /** Ask for this value too, or stop asking for it. Only where a torrent can have several. */
  onAlso?: (value: string) => void;
  onToggleExclude?: (value: string) => void;
  onContextMenu?: (anchor: Point, kind: CategoryFilterKind, value: string) => void;
}

/** One kind of value to filter by (labels, tags, groups, or trackers), with counts. */
function CategorySection({ title, kind, values, included, excluded, onPick, onAlso, onToggleExclude, onContextMenu }: CategorySectionProps) {
  if (values.length === 0) return null;
  const any = included.length === 0 && excluded.length === 0;
  return (
    <>
      <h2>{title}</h2>
      <ul>
        <li>
          <button type="button" className={`filter ${any ? "active" : ""}`} aria-pressed={any} onClick={() => onPick(null)}>
            <span className="filter-name"><Trans>Any</Trans></span>
          </button>
        </li>
        {values.map(([name, n]) => {
          const isActive = included.includes(name);
          const isExcluded = excluded.includes(name);
          return (
            <li key={name}>
              <button
                type="button"
                className={`filter ${isActive ? "active" : ""} ${isExcluded ? "excluded" : ""}`}
                aria-pressed={isActive || isExcluded}
                aria-label={isExcluded ? tr`Excluded: ${name}` : undefined}
                title={
                  isExcluded
                    ? tr`Excluded: ${name} — click to include, Alt+click to remove`
                    : onAlso
                      ? tr`${name} — Ctrl+click to combine with others, Alt+click or right-click to exclude`
                      : tr`${name} — Alt+click or right-click to exclude`
                }
                onClick={(e) => {
                  if (e.altKey && onToggleExclude) {
                    e.preventDefault();
                    onToggleExclude(name);
                  } else if ((e.ctrlKey || e.metaKey) && onAlso) {
                    onAlso(name);
                  } else {
                    onPick(name);
                  }
                }}
                onContextMenu={(e) => {
                  if (e.shiftKey || !onContextMenu) return;
                  e.preventDefault();
                  e.stopPropagation();
                  onContextMenu({ x: e.clientX, y: e.clientY }, kind, name);
                }}
              >
                <span className="filter-label">
                  {isExcluded && <IconBan size={12} className="filter-exclude-icon" />}
                  <span className="filter-name">{name}</span>
                </span>
                <span className="count">{n}</span>
              </button>
            </li>
          );
        })}
      </ul>
    </>
  );
}

/** One saved filter in the sidebar, with how many torrents it shows. */
export interface SidebarSaved {
  id: number;
  name: string;
  count: number;
  /** The list shows it now. */
  active: boolean;
}

interface Props {
  /** The person's saved filters, by name. */
  saved?: readonly SidebarSaved[];
  /** Show only what a saved filter does; `null` clears the filters. */
  onSaved?: (id: number | null) => void;
  onSavedContextMenu?: (anchor: Point, id: number) => void;
  /** On a phone the sidebar is a drawer: whether it is showing. */
  open: boolean;
  onClose: () => void;
  filter: StateFilter;
  excludeFilters?: readonly ExcludeStateFilter[];
  label: string | null;
  excludeLabels?: readonly string[];
  /** The tags asked for: a torrent must have all of them. */
  includeTags: readonly string[];
  excludeTags?: readonly string[];
  tracker: string | null;
  excludeTrackers?: readonly string[];
  group: string | null;
  excludeGroups?: readonly string[];
  counts: Record<StateFilter, number>;
  labels: Array<[string, number]>;
  tags: Array<[string, number]>;
  trackers: Array<[string, number]>;
  groups: Array<[string, number]>;
  onFilter: (f: StateFilter) => void;
  onToggleExcludeFilter?: (f: ExcludeStateFilter) => void;
  onLabel: (l: string | null) => void;
  onToggleExcludeLabel?: (l: string) => void;
  onTag: (t: string | null) => void;
  onAlsoTag: (t: string) => void;
  onToggleExcludeTag?: (t: string) => void;
  onTracker: (t: string | null) => void;
  onToggleExcludeTracker?: (t: string) => void;
  onGroup: (g: string | null) => void;
  onToggleExcludeGroup?: (g: string) => void;
  /** Right-click on a status (other than All) in the sidebar. */
  onStatusContextMenu?: (anchor: Point, status: ExcludeStateFilter, label: string) => void;
  /** Right-click on a label, tag, group, or tracker in the sidebar. */
  onCategoryContextMenu?: (anchor: Point, kind: CategoryFilterKind, value: string) => void;
  /** Whether this user can manage plugins (server admin or space admin). */
  spaceAdmin: boolean;
  /** Live session sparkline series. */
  sessionDown: readonly number[];
  sessionUp: readonly number[];
  connectionsHistory: readonly number[];
  /** A click on the transfer chart. */
  onOpenSpeeds?: () => void;
  totalDown: number;
  totalUp: number;
  connections: number | null;
}

export function Sidebar({
  saved = [],
  onSaved,
  onSavedContextMenu,
  open,
  onClose,
  filter,
  excludeFilters = [],
  label,
  excludeLabels = [],
  includeTags,
  excludeTags = [],
  tracker,
  excludeTrackers = [],
  group,
  excludeGroups = [],
  counts,
  labels,
  tags,
  trackers,
  groups,
  onFilter,
  onToggleExcludeFilter,
  onLabel,
  onToggleExcludeLabel,
  onTag,
  onAlsoTag,
  onToggleExcludeTag,
  onTracker,
  onToggleExcludeTracker,
  onGroup,
  onToggleExcludeGroup,
  onStatusContextMenu,
  onCategoryContextMenu,
  spaceAdmin,
  sessionDown,
  sessionUp,
  connectionsHistory,
  onOpenSpeeds,
  totalDown,
  totalUp,
  connections,
}: Props) {
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);

  useEffect(() => {
    if (!open) return;
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [open, onClose]);

  useEffect(() => {
    if (!spaceAdmin) {
      setPlugins([]);
      return;
    }
    let alive = true;
    const load = () => {
      pluginsApi.list().then(
        (list) => {
          if (alive) setPlugins(list);
        },
        () => {
          if (alive) setPlugins([]);
        },
      );
    };
    load();
    const timer = setInterval(load, 15_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [spaceAdmin]);

  const pluginAttention = plugins.some((p) => p.status === "failed" || p.status === "awaitingApproval");

  return (
    <>
      {open && <div className="drawer-backdrop" onClick={onClose} aria-hidden="true" />}
      <nav id="filters" className={`sidebar ${open ? "open" : ""}`} aria-label={tr`Filters and navigation`}>
        <div className="sidebar-scroll">
          <h2><Trans>Status</Trans></h2>
          <ul>
            {STATUS_FILTERS.map(([f, name]) => {
              const count = counts[f];
              const empty = f !== "all" && count === 0;
              const isAll = f === "all";
              const isExcluded = !isAll && excludeFilters.includes(f);
              const isActive = isAll ? filter === "all" && excludeFilters.length === 0 : filter === f;
              return (
                <li key={f}>
                  <button
                    type="button"
                    className={`filter ${isActive ? "active" : ""} ${isExcluded ? "excluded" : ""} ${empty ? "filter-empty" : ""}`}
                    aria-pressed={isActive || isExcluded}
                    aria-label={isExcluded ? tr`Excluded: ${name}` : undefined}
                    title={
                      isAll
                        ? tr`Show all statuses`
                        : isExcluded
                          ? tr`Excluded: ${name} — click to include, Alt+click to remove`
                          : tr`${name} — Alt+click or right-click to exclude`
                    }
                    onClick={(e) => {
                      if (!isAll && e.altKey && onToggleExcludeFilter) {
                        e.preventDefault();
                        onToggleExcludeFilter(f);
                        return;
                      }
                      onFilter(f);
                    }}
                    onContextMenu={(e) => {
                      if (isAll || e.shiftKey || !onStatusContextMenu) return;
                      e.preventDefault();
                      e.stopPropagation();
                      onStatusContextMenu({ x: e.clientX, y: e.clientY }, f, name);
                    }}
                  >
                    <span className="filter-label">
                      {isExcluded && <IconBan size={12} className="filter-exclude-icon" />}
                      <span className="filter-name">{name}</span>
                    </span>
                    <span className="count">{count}</span>
                  </button>
                </li>
              );
            })}
          </ul>
          {saved.length > 0 && (
            <>
              <h2><Trans>Saved filters</Trans></h2>
              <ul>
                {saved.map((s) => (
                  <li key={s.id}>
                    <button
                      type="button"
                      className={`filter ${s.active ? "active" : ""}`}
                      aria-pressed={s.active}
                      onClick={() => onSaved?.(s.active ? null : s.id)}
                      onContextMenu={(e) => {
                        if (e.shiftKey || !onSavedContextMenu) return;
                        e.preventDefault();
                        e.stopPropagation();
                        onSavedContextMenu({ x: e.clientX, y: e.clientY }, s.id);
                      }}
                    >
                      <span className="filter-name">{s.name}</span>
                      <span className="count">{s.count}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
          <CategorySection
            title={tr`Labels`}
            kind="label"
            values={labels}
            included={label === null ? [] : [label]}
            excluded={excludeLabels}
            onPick={onLabel}
            onToggleExclude={onToggleExcludeLabel}
            onContextMenu={onCategoryContextMenu}
          />
          <CategorySection
            title={tr`Tags`}
            kind="tag"
            values={tags}
            included={includeTags}
            excluded={excludeTags}
            onPick={onTag}
            onAlso={onAlsoTag}
            onToggleExclude={onToggleExcludeTag}
            onContextMenu={onCategoryContextMenu}
          />
          <CategorySection
            title={tr`Groups`}
            kind="group"
            values={groups}
            included={group === null ? [] : [group]}
            excluded={excludeGroups}
            onPick={onGroup}
            onToggleExclude={onToggleExcludeGroup}
            onContextMenu={onCategoryContextMenu}
          />
          <CategorySection
            title={tr`Trackers`}
            kind="tracker"
            values={trackers}
            included={tracker === null ? [] : [tracker]}
            excluded={excludeTrackers}
            onPick={onTracker}
            onToggleExclude={onToggleExcludeTracker}
            onContextMenu={onCategoryContextMenu}
          />
          {spaceAdmin && plugins.length > 0 && (
            <>
              <h2><Trans>Plugins</Trans></h2>
              <ul className="sidebar-plugins">
                {plugins.map((p) => {
                  const title = p.active?.name ?? p.pending?.manifest.name ?? p.id;
                  return (
                    <li key={p.id}>
                      <button
                        type="button"
                        className="filter sidebar-plugin"
                        title={`${title} — ${PLUGIN_STATUS_TITLE[p.status]}`}
                        onClick={() => {
                          onClose();
                          navigate(`/plugins#plugin-${encodeURIComponent(p.id)}`);
                        }}
                      >
                        <span className="sidebar-plugin-label">
                          <span className={`plugin-dot plugin-dot-${p.status}`} aria-hidden="true" />
                          <span className="filter-name">{title}</span>
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </div>

        <div className="sidebar-footer">
          <div className="sidebar-activity" aria-label={tr`Transfer and connection activity`}>
            <button type="button" className="sidebar-activity-open" aria-haspopup="dialog" onClick={onOpenSpeeds}>
              <span className="sidebar-activity-row">
                <span className="spark-down-text">↓ {formatRate(totalDown) || NO_RATE}</span>
                <span className="spark-up-text">↑ {formatRate(totalUp) || NO_RATE}</span>
              </span>
              <BandwidthSparkline down={sessionDown} up={sessionUp} width={160} height={28} className="sparkline-wide" label={tr`Session bandwidth. Open speeds and totals`} />
            </button>
            {connections !== null && (
              <>
                <div className="sidebar-activity-row sidebar-activity-conn">
                  <span className="muted"><Trans>Connections</Trans></span>
                  <span className="count">{connections}</span>
                </div>
                <SingleSparkline values={connectionsHistory} width={160} height={18} className="sparkline-wide" label={tr`Active connections`} />
              </>
            )}
          </div>

          <div className="sidebar-nav" role="group" aria-label={tr`Workspace`}>
            <button
              type="button"
              className="sidebar-nav-btn"
              onClick={() => {
                onClose();
                navigate("/rules");
              }}
            >
              <IconRules size={15} />
              <span><Trans>Rules</Trans></span>
            </button>
            {spaceAdmin && (
              <button
                type="button"
                className="sidebar-nav-btn"
                onClick={() => {
                  onClose();
                  navigate("/plugins");
                }}
              >
                <IconPlugins size={15} />
                <span><Trans>Plugins</Trans></span>
                {pluginAttention && <span className="nav-dot" title={tr`Plugin needs attention`} aria-label={tr`Needs attention`} />}
              </button>
            )}
            <button
              type="button"
              className="sidebar-nav-btn"
              onClick={() => {
                onClose();
                navigate("/settings");
              }}
            >
              <IconSettings size={15} />
              <span><Trans>Settings</Trans></span>
            </button>
          </div>
        </div>
      </nav>
    </>
  );
}
