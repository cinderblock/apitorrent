import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import { SPACE_TONE_COUNT } from "../spaces/spaceSwitcherModel";
import type { DesktopState, ProfileView } from "./bridge";
import { ServerSwitcherControl } from "./ServerSwitcher";
import { ServersPageView } from "./ServersPage";
import {
  connectionStatusLabel,
  filterServers,
  serverActivity,
  serverHost,
  serverMetaParts,
  serverTone,
} from "./serverSwitcherModel";

const SEEDBOX: ProfileView = {
  id: "p-seedbox",
  name: "Seedbox",
  mode: "remote",
  baseUrl: "https://seedbox.example.com:8742",
  trust: { kind: "os" },
  mappings: [{ remote: "/srv/torrents", local: "Z:\\torrents" }],
  hasToken: true,
  device: { id: "dev-1", name: "Workstation" },
};

const NAS: ProfileView = {
  id: "p-nas",
  name: "Home NAS",
  mode: "remote",
  baseUrl: "https://nas.local",
  trust: { kind: "pinned", spkiSha256: "a".repeat(64) },
  mappings: [],
  hasToken: false,
  device: null,
};

const LOCAL: ProfileView = {
  id: "p-local",
  name: "This computer",
  mode: "local",
  dataDir: null,
  downloadDir: null,
  peerPort: 0,
  lan: null,
  hasToken: false,
};

const STATE: DesktopState = {
  version: "0.4.0",
  platform: "windows",
  profiles: [SEEDBOX, NAS, LOCAL],
  activeId: SEEDBOX.id,
  connection: { profileId: SEEDBOX.id, local: false, lan: null },
  connectError: null,
  notice: null,
};

describe("serverSwitcherModel", () => {
  test("pins local profiles to tone 0 and hashes remote profiles stably", () => {
    expect(serverTone(LOCAL)).toBe(0);
    const tone = serverTone(SEEDBOX);
    expect(tone).toBeGreaterThanOrEqual(1);
    expect(tone).toBeLessThan(SPACE_TONE_COUNT);
    expect(serverTone(SEEDBOX)).toBe(tone);
  });

  test("extracts host for remote servers and null for local profiles", () => {
    expect(serverHost(SEEDBOX)).toBe("seedbox.example.com:8742");
    expect(serverHost(NAS)).toBe("nas.local");
    expect(serverHost(LOCAL)).toBeNull();
  });

  test("builds concise metadata summaries for remote and local servers", () => {
    expect(serverMetaParts(SEEDBOX)).toEqual(["Signed in as Workstation", "1 folder mapping"]);
    expect(serverMetaParts(NAS)).toEqual(["Pinned key"]);
    expect(serverMetaParts(LOCAL)).toEqual(["Runs on this computer"]);
  });

  test("filters by every query word across name, host, device, and mode", () => {
    const list = [SEEDBOX, NAS, LOCAL];
    expect(filterServers(list, "").map((p) => p.id)).toEqual([SEEDBOX.id, NAS.id, LOCAL.id]);
    expect(filterServers(list, "workstation").map((p) => p.id)).toEqual([SEEDBOX.id]);
    expect(filterServers(list, "nas local").map((p) => p.id)).toEqual([NAS.id]);
    expect(filterServers(list, "this computer").map((p) => p.id)).toEqual([LOCAL.id]);
    expect(filterServers(list, "seedbox nas")).toEqual([]);
  });

  test("prioritizes live/connecting on active server and error on unsigned-in remotes", () => {
    expect(serverActivity(SEEDBOX, true, "live")).toBe("live");
    expect(serverActivity(SEEDBOX, true, "reconnecting")).toBe("connecting");
    expect(serverActivity(SEEDBOX, true)).toBe("idle");
    expect(serverActivity(NAS, false)).toBe("error");
    expect(serverActivity(LOCAL, false)).toBe("idle");
    expect(connectionStatusLabel("live", null)).toBe("Connected");
    expect(connectionStatusLabel("live", "Loading 2/5")).toBe("Loading 2/5");
    expect(connectionStatusLabel("reconnecting", null)).toBe("Reconnecting…");
  });
});

describe("ServerSwitcherControl", () => {
  const target = { id: SEEDBOX.id, name: SEEDBOX.name, detail: "seedbox.example.com:8742", local: false };

  test("renders compact trigger matching SpaceSwitcher with live status dot and no modal", () => {
    const html = renderToStaticMarkup(
      <ServerSwitcherControl
        target={target}
        state={STATE}
        status="live"
        onSwitch={async () => {}}
      />,
    );
    expect(html).toContain('class="space-switcher server-switcher"');
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain("Seedbox");
    expect(html).toContain("space-activity-live");
    expect(html).not.toContain("space-switcher-menu");
    expect(html).not.toContain("<dialog");
  });

  test("says Connected only while the live connection is up", () => {
    const html = (status?: "connecting" | "live" | "reconnecting") =>
      renderToStaticMarkup(<ServerSwitcherControl target={target} state={STATE} status={status} initialOpen onSwitch={async () => {}} />);
    expect(html("live")).toContain(">Connected</span>");
    expect(html("connecting")).toContain(">Connecting…</span>");
    expect(html("reconnecting")).toContain(">Reconnecting…</span>");
    for (const s of ["connecting", "reconnecting", undefined] as const) {
      expect(html(s)).not.toContain(">Connected<");
      expect(html(s)).not.toContain("space-activity-live");
    }
  });

  test("renders rich open popover with saved servers, badges, and Manage servers footer link", () => {
    const html = renderToStaticMarkup(
      <ServerSwitcherControl
        target={target}
        state={STATE}
        status="live"
        initialOpen
        onSwitch={async () => {}}
      />,
    );
    expect(html).toContain('aria-expanded="true"');
    expect(html).toContain("space-switcher-menu");
    expect(html).toContain("Servers");
    expect(html).toContain(">3<");
    expect(html).toContain("Connected");
    expect(html).toContain("seedbox.example.com:8742");
    expect(html).toContain("Signed in as Workstation");
    expect(html).toContain("1 folder mapping");
    expect(html).toContain("Home NAS");
    expect(html).toContain("Not signed in");
    expect(html).toContain("Pinned key");
    expect(html).toContain("Local");
    expect(html).toContain("Manage servers");
    expect(html).toContain('href="/servers"');
    // Fewer than 5 servers: no filter input clutter.
    expect(html).not.toContain('aria-label="Filter servers"');
    expect(html).not.toContain("<dialog");
  });

  test("shows filter input when 5 or more servers are saved", () => {
    const many: ProfileView[] = [1, 2, 3, 4, 5].map((i) => ({
      ...SEEDBOX,
      id: `p-${i}`,
      name: `Server ${i}`,
      baseUrl: `https://s${i}.example.com`,
    }));
    const html = renderToStaticMarkup(
      <ServerSwitcherControl
        target={target}
        state={{ ...STATE, profiles: many, connection: { profileId: "p-1", local: false, lan: null } }}
        status="live"
        initialOpen
        onSwitch={async () => {}}
      />,
    );
    expect(html).toContain('aria-label="Filter servers"');
  });
});

describe("ServersPageView", () => {
  test("renders full-page server management mirroring SpacesPage without modals", () => {
    const html = renderToStaticMarkup(
      <ServersPageView
        state={STATE}
        onChanged={() => {}}
        onBack={() => {}}
        backLabel="← Torrents"
      />,
    );
    expect(html).toContain("← Torrents");
    expect(html).toContain("Add server…");
    expect(html).toContain("Run on this computer");
    expect(html).toContain("Seedbox");
    // Choosing a server contacts nothing, so the page doesn't claim a connection.
    expect(html).toContain("Current");
    expect(html).not.toContain("Connected");
    expect(html).toContain("Disconnect");
    expect(html).toContain("Home NAS");
    expect(html).toContain("Connect");
    expect(html).toContain("Edit…");
    expect(html).toContain("Remove…");
    expect(html).not.toContain("<dialog");
  });

  test("renders inline ProfileEditor inside the page when editing a server", () => {
    const html = renderToStaticMarkup(
      <ServersPageView
        state={STATE}
        initialEditing={SEEDBOX}
        onChanged={() => {}}
        onBack={() => {}}
        backLabel="← Torrents"
      />,
    );
    expect(html).toContain("server-editor");
    expect(html).toContain("Edit Seedbox");
    expect(html).not.toContain("<dialog");
  });
});
