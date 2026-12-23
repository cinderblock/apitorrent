import { describe, expect, test } from "bun:test";

import type { PluginInfo } from "../api/generated/PluginInfo";
import type { PluginManifest } from "../api/generated/PluginManifest";
import { countByFilter, groupPlugins, hasDistinctUpdateTime, matchesPluginQuery } from "./pluginsModel";

function manifest(overrides: Partial<PluginManifest> = {}): PluginManifest {
  return {
    id: "example",
    name: "Example",
    version: "1.0.0",
    apiVersion: 1,
    description: "An example plugin",
    author: "apitorrent",
    homepage: null,
    capabilities: { network: [], networkFromSettings: [], localNetworkFromSettings: [], smtpFromSettings: [], api: [], routes: [], kv: false, schedule: false, roles: [] },
    settings: null,
    spaceAware: false,
    ...overrides,
  };
}

function plugin(overrides: Partial<PluginInfo> & { id: string }): PluginInfo {
  return {
    status: "running",
    enabled: true,
    active: manifest({ id: overrides.id, name: overrides.id }),
    granted: { network: [], networkFromSettings: [], localNetworkFromSettings: [], smtpFromSettings: [], api: [], routes: [], kv: false, schedule: false, roles: [] },
    pending: null,
    error: null,
    installedAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
    ...overrides,
  };
}

describe("pluginsModel", () => {
  const sample: PluginInfo[] = [
    plugin({
      id: "rss",
      status: "awaitingApproval",
      enabled: false,
      active: null,
      pending: { manifest: manifest({ id: "rss", name: "RSS feeds", description: "Polls feeds" }), newCapabilities: ["add torrents"] },
    }),
    plugin({
      id: "qbittorrent",
      status: "running",
      enabled: true,
      active: manifest({ id: "qbittorrent", name: "qBittorrent API", description: "Web API v2" }),
    }),
    plugin({
      id: "rpdl",
      status: "disabled",
      enabled: false,
      active: manifest({ id: "rpdl", name: "RPDL" }),
    }),
    plugin({
      id: "broken",
      status: "failed",
      enabled: true,
      active: manifest({ id: "broken", name: "Broken plugin" }),
      error: "crash",
    }),
    plugin({
      id: "remote-add",
      status: "running",
      enabled: true,
      active: manifest({ id: "remote-add", name: "Remote add" }),
      pending: { manifest: manifest({ id: "remote-add", name: "Remote add", version: "2.0.0" }), newCapabilities: ["extra"] },
    }),
  ];

  test("counts plugins across filters including active plugins with pending updates", () => {
    expect(countByFilter(sample)).toEqual({
      all: 5,
      active: 2,
      pending: 2,
      disabled: 1,
      failed: 1,
    });
  });

  test("groups all plugins in priority order and sorts alphabetically within groups", () => {
    const groups = groupPlugins(sample, "all", "");
    expect(groups.map((g) => [g.key, g.plugins.map((p) => p.id)])).toEqual([
      ["failed", ["broken"]],
      ["active", ["qbittorrent", "remote-add"]],
      ["awaitingApproval", ["rss"]],
      ["disabled", ["rpdl"]],
    ]);
  });

  test("pending filter includes both awaitingApproval and active plugins with a pending update", () => {
    const groups = groupPlugins(sample, "pending", "");
    expect(groups).toHaveLength(1);
    expect(groups[0]!.plugins.map((p) => p.id)).toEqual(["remote-add", "rss"]);
  });

  test("query matches name, id, description, and author case-insensitively", () => {
    expect(matchesPluginQuery(sample[0]!, "feeds")).toBe(true);
    expect(matchesPluginQuery(sample[1]!, "web api")).toBe(true);
    expect(matchesPluginQuery(sample[1]!, "nonexistent")).toBe(false);
  });

  test("hasDistinctUpdateTime ignores sub-minute differences", () => {
    expect(hasDistinctUpdateTime(1_700_000_000_000, 1_700_000_030_000)).toBe(false);
    expect(hasDistinctUpdateTime(1_700_000_000_000, 1_700_000_120_000)).toBe(true);
  });
});
