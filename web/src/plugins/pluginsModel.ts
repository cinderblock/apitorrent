// Pure grouping, filtering, and formatting helpers for the Plugins page.

import { t } from "@lingui/core/macro";

import type { PluginInfo } from "../api/generated/PluginInfo";
import { formatLocale } from "../i18n/format";

export type PluginFilter = "all" | "active" | "pending" | "disabled" | "failed";

export type PluginGroupKey = "failed" | "active" | "awaitingApproval" | "disabled";

export interface PluginGroup {
  key: PluginGroupKey;
  label: string;
  plugins: PluginInfo[];
}

export interface PluginCounts {
  all: number;
  active: number;
  pending: number;
  disabled: number;
  failed: number;
}

export function pluginDisplayName(p: PluginInfo): string {
  return (p.active ?? p.pending?.manifest)?.name ?? p.id;
}

export function isPluginActive(p: PluginInfo): boolean {
  return p.status === "running" || p.status === "starting";
}

export function isPluginPending(p: PluginInfo): boolean {
  return p.status === "awaitingApproval" || p.pending !== null;
}

export function countByFilter(plugins: PluginInfo[]): PluginCounts {
  let active = 0;
  let pending = 0;
  let disabled = 0;
  let failed = 0;
  for (const p of plugins) {
    if (isPluginActive(p)) active++;
    if (isPluginPending(p)) pending++;
    if (p.status === "disabled") disabled++;
    if (p.status === "failed") failed++;
  }
  return { all: plugins.length, active, pending, disabled, failed };
}

export function matchesPluginFilter(p: PluginInfo, filter: PluginFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "active":
      return isPluginActive(p);
    case "pending":
      return isPluginPending(p);
    case "disabled":
      return p.status === "disabled";
    case "failed":
      return p.status === "failed";
  }
}

export function matchesPluginQuery(p: PluginInfo, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const manifest = p.active ?? p.pending?.manifest;
  const fields = [p.id, manifest?.name, manifest?.description, manifest?.author];
  return fields.some((f) => typeof f === "string" && f.toLowerCase().includes(q));
}

function sortByName(list: PluginInfo[]): PluginInfo[] {
  return [...list].sort((a, b) => pluginDisplayName(a).localeCompare(pluginDisplayName(b), formatLocale(), { sensitivity: "base" }));
}

const GROUP_ORDER: { key: PluginGroupKey; label: string; match: (p: PluginInfo) => boolean }[] = [
  { key: "failed", label: t`Needs attention`, match: (p) => p.status === "failed" },
  { key: "active", label: t({ message: "Active", context: "plugins that run" }), match: (p) => isPluginActive(p) },
  { key: "awaitingApproval", label: t`Waiting for approval`, match: (p) => p.status === "awaitingApproval" },
  { key: "disabled", label: t`Disabled`, match: (p) => p.status === "disabled" },
];

/**
 * Filter, search, and group plugins for display.
 * When `filter === "all"`, plugins are grouped by operational state so active plugins,
 * pending approvals, errors, and disabled plugins are immediately distinct.
 */
export function groupPlugins(plugins: PluginInfo[], filter: PluginFilter, query: string): PluginGroup[] {
  const visible = plugins.filter((p) => matchesPluginFilter(p, filter) && matchesPluginQuery(p, query));
  if (filter !== "all") {
    if (visible.length === 0) return [];
    const key: PluginGroupKey =
      filter === "pending" ? "awaitingApproval" : filter === "failed" ? "failed" : filter === "disabled" ? "disabled" : "active";
    return [{ key, label: "", plugins: sortByName(visible) }];
  }

  const groups: PluginGroup[] = [];
  for (const spec of GROUP_ORDER) {
    const matching = sortByName(visible.filter(spec.match));
    if (matching.length > 0) {
      groups.push({ key: spec.key, label: spec.label, plugins: matching });
    }
  }
  return groups;
}

/** Short human-readable date for card footers (full local + UTC goes in the tooltip). */
export function formatShortDate(ms: number): string {
  return new Date(ms).toLocaleDateString(formatLocale(), { dateStyle: "medium" });
}

/** Whether `updatedAt` is meaningfully later than `installedAt` (more than 1 minute apart). */
export function hasDistinctUpdateTime(installedAt: number, updatedAt: number): boolean {
  return Math.abs(updatedAt - installedAt) >= 60_000;
}
