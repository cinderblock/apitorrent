import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import type { PluginInfo } from "../api/generated/PluginInfo";
import { formatRate } from "../format";
import { pluginsApi } from "../plugins/api";
import { navigate } from "../router";
import type { ExcludeStateFilter, StateFilter } from "../state/torrents";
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

interface Props {
  /** On a phone the sidebar is a drawer: whether it is showing. */
  open: boolean;
  onClose: () => void;
  filter: StateFilter;
  excludeFilters?: readonly ExcludeStateFilter[];
  label: string | null;
  excludeLabels?: readonly string[];
  tracker: string | null;
  excludeTrackers?: readonly string[];
  group: string | null;
  excludeGroups?: readonly string[];
  counts: Record<StateFilter, number>;
  labels: Array<[string, number]>;
  trackers: Array<[string, number]>;
  groups: Array<[string, number]>;
  onFilter: (f: StateFilter) => void;
  onToggleExcludeFilter?: (f: ExcludeStateFilter) => void;
  onLabel: (l: string | null) => void;
  onToggleExcludeLabel?: (l: string) => void;
  onTracker: (t: string | null) => void;
  onToggleExcludeTracker?: (t: string) => void;
  onGroup: (g: string | null) => void;
  onToggleExcludeGroup?: (g: string) => void;
  /** Right-click on a status (other than All) in the sidebar. */
  onStatusContextMenu?: (anchor: Point, status: ExcludeStateFilter, label: string) => void;
  /** Right-click on a label, group, or tracker in the sidebar. */
  onCategoryContextMenu?: (anchor: Point, kind: "label" | "group" | "tracker", value: string) => void;
  /** Whether this user can manage plugins (server admin or space admin). */
  spaceAdmin: boolean;
  /** Live session sparkline series. */
  sessionDown: readonly number[];
  sessionUp: readonly number[];
  connectionsHistory: readonly number[];
  totalDown: number;
  totalUp: number;
  connections: number | null;
}

export function Sidebar({
  open,
  onClose,
  filter,
  excludeFilters = [],
  label,
  excludeLabels = [],
  tracker,
  excludeTrackers = [],
  group,
  excludeGroups = [],
  counts,
  labels,
  trackers,
  groups,
  onFilter,
  onToggleExcludeFilter,
  onLabel,
  onToggleExcludeLabel,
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
          {labels.length > 0 && (
            <>
              <h2><Trans>Labels</Trans></h2>
              <ul>
                <li>
                  <button
                    type="button"
                    className={`filter ${label === null && excludeLabels.length === 0 ? "active" : ""}`}
                    aria-pressed={label === null && excludeLabels.length === 0}
                    onClick={() => onLabel(null)}
                  >
                    <span className="filter-name"><Trans>Any</Trans></span>
                  </button>
                </li>
                {labels.map(([l, n]) => {
                  const isActive = label === l;
                  const isExcluded = excludeLabels.includes(l);
                  return (
                    <li key={l}>
                      <button
                        type="button"
                        className={`filter ${isActive ? "active" : ""} ${isExcluded ? "excluded" : ""}`}
                        aria-pressed={isActive || isExcluded}
                        aria-label={isExcluded ? tr`Excluded: ${l}` : undefined}
                        title={
                          isExcluded
                            ? tr`Excluded: ${{ name: l }} — click to include, Alt+click to remove`
                            : tr`${{ name: l }} — Alt+click or right-click to exclude`
                        }
                        onClick={(e) => {
                          if (e.altKey && onToggleExcludeLabel) {
                            e.preventDefault();
                            onToggleExcludeLabel(l);
                            return;
                          }
                          onLabel(l);
                        }}
                        onContextMenu={(e) => {
                          if (e.shiftKey || !onCategoryContextMenu) return;
                          e.preventDefault();
                          e.stopPropagation();
                          onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "label", l);
                        }}
                      >
                        <span className="filter-label">
                          {isExcluded && <IconBan size={12} className="filter-exclude-icon" />}
                          <span className="filter-name">{l}</span>
                        </span>
                        <span className="count">{n}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
          {groups.length > 0 && (
            <>
              <h2><Trans>Groups</Trans></h2>
              <ul>
                <li>
                  <button
                    type="button"
                    className={`filter ${group === null && excludeGroups.length === 0 ? "active" : ""}`}
                    aria-pressed={group === null && excludeGroups.length === 0}
                    onClick={() => onGroup(null)}
                  >
                    <span className="filter-name"><Trans>Any</Trans></span>
                  </button>
                </li>
                {groups.map(([g, n]) => {
                  const isActive = group === g;
                  const isExcluded = excludeGroups.includes(g);
                  return (
                    <li key={g}>
                      <button
                        type="button"
                        className={`filter ${isActive ? "active" : ""} ${isExcluded ? "excluded" : ""}`}
                        aria-pressed={isActive || isExcluded}
                        aria-label={isExcluded ? tr`Excluded: ${g}` : undefined}
                        title={
                          isExcluded
                            ? tr`Excluded: ${{ name: g }} — click to include, Alt+click to remove`
                            : tr`${{ name: g }} — Alt+click or right-click to exclude`
                        }
                        onClick={(e) => {
                          if (e.altKey && onToggleExcludeGroup) {
                            e.preventDefault();
                            onToggleExcludeGroup(g);
                            return;
                          }
                          onGroup(g);
                        }}
                        onContextMenu={(e) => {
                          if (e.shiftKey || !onCategoryContextMenu) return;
                          e.preventDefault();
                          e.stopPropagation();
                          onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "group", g);
                        }}
                      >
                        <span className="filter-label">
                          {isExcluded && <IconBan size={12} className="filter-exclude-icon" />}
                          <span className="filter-name">{g}</span>
                        </span>
                        <span className="count">{n}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
          {trackers.length > 0 && (
            <>
              <h2><Trans>Trackers</Trans></h2>
              <ul>
                <li>
                  <button
                    type="button"
                    className={`filter ${tracker === null && excludeTrackers.length === 0 ? "active" : ""}`}
                    aria-pressed={tracker === null && excludeTrackers.length === 0}
                    onClick={() => onTracker(null)}
                  >
                    <span className="filter-name"><Trans>Any</Trans></span>
                  </button>
                </li>
                {trackers.map(([host, n]) => {
                  const isActive = tracker === host;
                  const isExcluded = excludeTrackers.includes(host);
                  return (
                    <li key={host}>
                      <button
                        type="button"
                        className={`filter ${isActive ? "active" : ""} ${isExcluded ? "excluded" : ""}`}
                        aria-pressed={isActive || isExcluded}
                        aria-label={isExcluded ? tr`Excluded: ${host}` : undefined}
                        title={
                          isExcluded
                            ? tr`Excluded: ${{ name: host }} — click to include, Alt+click to remove`
                            : tr`${{ name: host }} — Alt+click or right-click to exclude`
                        }
                        onClick={(e) => {
                          if (e.altKey && onToggleExcludeTracker) {
                            e.preventDefault();
                            onToggleExcludeTracker(host);
                            return;
                          }
                          onTracker(host);
                        }}
                        onContextMenu={(e) => {
                          if (e.shiftKey || !onCategoryContextMenu) return;
                          e.preventDefault();
                          e.stopPropagation();
                          onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "tracker", host);
                        }}
                      >
                        <span className="filter-label">
                          {isExcluded && <IconBan size={12} className="filter-exclude-icon" />}
                          <span className="filter-name">{host}</span>
                        </span>
                        <span className="count">{n}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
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
            <div className="sidebar-activity-row">
              <span className="spark-down-text">↓ {formatRate(totalDown) || "0 B/s"}</span>
              <span className="spark-up-text">↑ {formatRate(totalUp) || "0 B/s"}</span>
            </div>
            <BandwidthSparkline down={sessionDown} up={sessionUp} width={160} height={28} className="sparkline-wide" label={tr`Session bandwidth`} />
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
