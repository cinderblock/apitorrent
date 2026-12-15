import { useEffect, useState } from "react";

import type { PluginInfo } from "../api/generated/PluginInfo";
import { formatRate } from "../format";
import { pluginsApi } from "../plugins/api";
import { navigate } from "../router";
import type { StateFilter } from "../state/torrents";
import type { Point } from "./contextMenuModel";
import { IconPlugins, IconRules, IconSettings } from "./Icons";
import { BandwidthSparkline, SingleSparkline } from "./Sparkline";

const FILTERS: Array<[StateFilter, string]> = [
  ["all", "All"],
  ["active", "Active"],
  ["downloading", "Downloading"],
  ["seeding", "Seeding"],
  ["paused", "Paused"],
  ["queued", "Queued"],
  ["checking", "Checking"],
  ["moving", "Moving"],
  ["metadata", "Fetching metadata"],
  ["error", "Errors"],
];

const PLUGIN_STATUS_TITLE: Record<PluginInfo["status"], string> = {
  running: "Running",
  starting: "Starting",
  disabled: "Disabled",
  failed: "Stopped on an error",
  awaitingApproval: "Waiting for approval",
};

interface Props {
  /** On a phone the sidebar is a drawer: whether it is showing. */
  open: boolean;
  onClose: () => void;
  filter: StateFilter;
  label: string | null;
  tracker: string | null;
  group: string | null;
  counts: Record<StateFilter, number>;
  labels: Array<[string, number]>;
  trackers: Array<[string, number]>;
  groups: Array<[string, number]>;
  onFilter: (f: StateFilter) => void;
  onLabel: (l: string | null) => void;
  onTracker: (t: string | null) => void;
  onGroup: (g: string | null) => void;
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
  label,
  tracker,
  group,
  counts,
  labels,
  trackers,
  groups,
  onFilter,
  onLabel,
  onTracker,
  onGroup,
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
      <nav id="filters" className={`sidebar ${open ? "open" : ""}`} aria-label="Filters and navigation">
        <div className="sidebar-scroll">
          <h2>Status</h2>
          <ul>
            {FILTERS.map(([f, name]) => {
              const count = counts[f];
              const empty = f !== "all" && count === 0;
              return (
                <li key={f}>
                  <button
                    type="button"
                    className={`filter ${filter === f ? "active" : ""} ${empty ? "filter-empty" : ""}`}
                    aria-pressed={filter === f}
                    onClick={() => onFilter(f)}
                  >
                    <span className="filter-name">{name}</span>
                    <span className="count">{count}</span>
                  </button>
                </li>
              );
            })}
          </ul>
          {labels.length > 0 && (
            <>
              <h2>Labels</h2>
              <ul>
                <li>
                  <button type="button" className={`filter ${label === null ? "active" : ""}`} aria-pressed={label === null} onClick={() => onLabel(null)}>
                    <span className="filter-name">Any</span>
                  </button>
                </li>
                {labels.map(([l, n]) => (
                  <li key={l}>
                    <button
                      type="button"
                      className={`filter ${label === l ? "active" : ""}`}
                      aria-pressed={label === l}
                      title={l}
                      onClick={() => onLabel(l)}
                      onContextMenu={(e) => {
                        if (e.shiftKey || !onCategoryContextMenu) return;
                        e.preventDefault();
                        e.stopPropagation();
                        onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "label", l);
                      }}
                    >
                      <span className="filter-name">{l}</span>
                      <span className="count">{n}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
          {groups.length > 0 && (
            <>
              <h2>Groups</h2>
              <ul>
                <li>
                  <button type="button" className={`filter ${group === null ? "active" : ""}`} aria-pressed={group === null} onClick={() => onGroup(null)}>
                    <span className="filter-name">Any</span>
                  </button>
                </li>
                {groups.map(([g, n]) => (
                  <li key={g}>
                    <button
                      type="button"
                      className={`filter ${group === g ? "active" : ""}`}
                      aria-pressed={group === g}
                      title={g}
                      onClick={() => onGroup(g)}
                      onContextMenu={(e) => {
                        if (e.shiftKey || !onCategoryContextMenu) return;
                        e.preventDefault();
                        e.stopPropagation();
                        onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "group", g);
                      }}
                    >
                      <span className="filter-name">{g}</span>
                      <span className="count">{n}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
          {trackers.length > 0 && (
            <>
              <h2>Trackers</h2>
              <ul>
                <li>
                  <button type="button" className={`filter ${tracker === null ? "active" : ""}`} aria-pressed={tracker === null} onClick={() => onTracker(null)}>
                    <span className="filter-name">Any</span>
                  </button>
                </li>
                {trackers.map(([host, n]) => (
                  <li key={host}>
                    <button
                      type="button"
                      className={`filter ${tracker === host ? "active" : ""}`}
                      aria-pressed={tracker === host}
                      title={host}
                      onClick={() => onTracker(host)}
                      onContextMenu={(e) => {
                        if (e.shiftKey || !onCategoryContextMenu) return;
                        e.preventDefault();
                        e.stopPropagation();
                        onCategoryContextMenu({ x: e.clientX, y: e.clientY }, "tracker", host);
                      }}
                    >
                      <span className="filter-name">{host}</span>
                      <span className="count">{n}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
          {spaceAdmin && plugins.length > 0 && (
            <>
              <h2>Plugins</h2>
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
          <div className="sidebar-activity" aria-label="Transfer and connection activity">
            <div className="sidebar-activity-row">
              <span className="spark-down-text">↓ {formatRate(totalDown) || "0 B/s"}</span>
              <span className="spark-up-text">↑ {formatRate(totalUp) || "0 B/s"}</span>
            </div>
            <BandwidthSparkline down={sessionDown} up={sessionUp} width={160} height={28} className="sparkline-wide" label="Session bandwidth" />
            {connections !== null && (
              <>
                <div className="sidebar-activity-row sidebar-activity-conn">
                  <span className="muted">Connections</span>
                  <span className="count">{connections}</span>
                </div>
                <SingleSparkline values={connectionsHistory} width={160} height={18} className="sparkline-wide" label="Active connections" />
              </>
            )}
          </div>

          <div className="sidebar-nav" role="group" aria-label="Workspace">
            <button
              type="button"
              className="sidebar-nav-btn"
              onClick={() => {
                onClose();
                navigate("/rules");
              }}
            >
              <IconRules size={15} />
              <span>Rules</span>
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
                <span>Plugins</span>
                {pluginAttention && <span className="nav-dot" title="Plugin needs attention" aria-label="Needs attention" />}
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
              <span>Settings</span>
            </button>
          </div>
        </div>
      </nav>
    </>
  );
}
