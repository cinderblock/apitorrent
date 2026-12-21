import { beforeAll, describe, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "../../test/render";

import type { Channel } from "@tauri-apps/api/core";
import { mockIPC } from "@tauri-apps/api/mocks";

import { api, requestIn } from "../api/client";
import { setTransport } from "../api/transport";
import { desktop, type AppUpdateView, type DesktopState, type ProfileView, type SyncEvent } from "./bridge";
import { parseLocators } from "../components/StorageRootsSection";
import { toBatch } from "./links";
import { currentNotices } from "./notices";
import {
  defaultProfileName,
  initialSignInMethod,
  looksLikeTlsError,
  newLocal,
  newRemote,
  normalizeServerUrl,
  primarySubmitState,
  ProfileEditor,
  suggestionNote,
} from "./ProfileEditor";
import { ProfilesPanel } from "./ProfilesPanel";
import { apiPath, DesktopSocket, desktopTransport } from "./transport";
import { splitList } from "./util";

const SYNC_URL = "ws://app.invalid/api/v1/sync?chunks=1";

beforeAll(() => {
  // The Tauri mocks install themselves on `window`.
  (globalThis as { window?: unknown }).window ??= globalThis;
});

interface Call {
  cmd: string;
  args: Record<string, unknown>;
}

/** Record every command; answer with `answer`. */
function recordIpc(answer: (c: Call) => unknown): Call[] {
  const calls: Call[] = [];
  mockIPC((cmd, args) => {
    const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
    calls.push(call);
    return answer(call);
  });
  return calls;
}

describe("helpers", () => {
  test("apiPath keeps the path and query only", () => {
    expect(apiPath("/api/v1/torrents?deleteFiles=true")).toBe("/api/v1/torrents?deleteFiles=true");
    expect(apiPath("http://tauri.localhost/api/v1/info")).toBe("/api/v1/info");
  });

  test("splitList", () => {
    expect(splitList(" 10.0.0.1, 10.0.0.0/8  fd00::/8,,")).toEqual(["10.0.0.1", "10.0.0.0/8", "fd00::/8"]);
    expect(splitList("")).toEqual([]);
  });

  test("incoming links become files, magnets and notices", async () => {
    const before = currentNotices().length;
    const batch = toBatch([
      { kind: "magnet", uri: "magnet:?xt=urn:btih:abc" },
      { kind: "torrentFile", name: "a.torrent", data: btoa("d4:infoe") },
      { kind: "problem", message: "couldn't open b.torrent" },
    ]);
    expect(batch.magnets).toEqual(["magnet:?xt=urn:btih:abc"]);
    expect(batch.files).toHaveLength(1);
    expect(batch.files[0]!.name).toBe("a.torrent");
    expect(await batch.files[0]!.text()).toBe("d4:infoe");
    expect(currentNotices().length).toBe(before + 1);
    expect(currentNotices().at(-1)!.text).toBe("couldn't open b.torrent");
  });
});

describe("the desktop transport", () => {
  test("API requests go to the app, not the network", async () => {
    const calls = recordIpc(() => ({ status: 200, contentType: "application/json", body: '{"version":"1","apiVersion":1,"capabilities":[]}' }));
    setTransport(desktopTransport);
    const info = await api.info();
    expect(info.version).toBe("1");
    expect(calls).toEqual([{ cmd: "api_request", args: { method: "GET", path: "/api/v1/info", body: null, contentType: null } }]);
  });

  test("bodies, content types, empty responses and errors pass through", async () => {
    const calls = recordIpc(({ args }) =>
      args.method === "DELETE"
        ? { status: 204, contentType: null, body: "" }
        : { status: 409, contentType: "application/json", body: '{"code":"duplicate","message":"the torrent is already added"}' },
    );
    setTransport(desktopTransport);
    await api.remove("abc", "delete");
    expect(calls[0]!.args).toMatchObject({ method: "DELETE", path: "/api/v1/torrents/abc?deleteFiles=true&trash=false" });
    await expect(api.add({ source: { kind: "magnet", uri: "magnet:?x" }, paused: false, label: null, savePath: null, filePriorities: null, unwantedPolicy: "hold" })).rejects.toMatchObject({
      status: 409,
      code: "duplicate",
    });
    expect(calls[1]!.args.contentType).toBe("application/json");
    expect(JSON.parse(calls[1]!.args.body as string).source.uri).toBe("magnet:?x");
  });

  test("the sync socket runs over a channel", async () => {
    let channel: Channel<SyncEvent> | null = null;
    const calls = recordIpc(({ cmd, args }) => {
      if (cmd === "sync_open") {
        channel = args.channel as Channel<SyncEvent>;
        return 7;
      }
      return null;
    });
    const socket = new DesktopSocket(SYNC_URL);
    const messages: unknown[] = [];
    const closes: number[] = [];
    socket.onmessage = (e) => messages.push(e.data);
    socket.onclose = (e) => closes.push(e.code);
    await Bun.sleep(0);
    expect(channel).not.toBeNull();
    channel!.onmessage({ event: "open" });
    channel!.onmessage({ event: "message", data: '{"type":"snapshot"}' });
    expect(messages).toEqual(['{"type":"snapshot"}']);
    // The server ended the credential: the UI sees the same close code as a browser would.
    channel!.onmessage({ event: "close", code: 4401, reason: "credential no longer valid" });
    expect(closes).toEqual([4401]);
    // Nothing more is delivered after a close, and closing again does nothing.
    channel!.onmessage({ event: "message", data: "late" });
    socket.close();
    expect(messages).toHaveLength(1);
    expect(closes).toEqual([4401]);
    expect(calls.map((c) => c.cmd)).toEqual(["sync_open"]);
    expect(calls[0]!.args.chunks).toBe(true);
    expect(calls[0]!.args.space).toBeNull();
  });

  test("a space's requests and sync socket stay in that space", async () => {
    const calls = recordIpc(({ cmd }) =>
      cmd === "sync_open" ? 3 : { status: 202, contentType: "application/json", body: '{"id":1}' },
    );
    setTransport(desktopTransport);
    await requestIn("tv", "POST", "/import/deluge/jobs", {});
    expect(calls[0]!.args).toMatchObject({ method: "POST", path: "/s/tv/api/v1/import/deluge/jobs" });
    new DesktopSocket("ws://app.invalid/s/tv/api/v1/sync?chunks=1");
    expect(calls[1]).toMatchObject({ cmd: "sync_open", args: { space: "tv" } });
  });

  test("closing from the page closes the app's side", async () => {
    const calls = recordIpc(({ cmd }) => (cmd === "sync_open" ? 9 : null));
    const socket = new DesktopSocket(SYNC_URL);
    const closes: number[] = [];
    socket.onclose = (e) => closes.push(e.code);
    await Bun.sleep(0);
    socket.close();
    await Bun.sleep(0);
    expect(closes).toEqual([1000]);
    expect(calls).toContainEqual({ cmd: "sync_close", args: { id: 9 } });
  });

  test("closing before the app answered still closes the app's side", async () => {
    let release: (id: number) => void = () => {};
    const calls = recordIpc(({ cmd }) => (cmd === "sync_open" ? new Promise<number>((r) => (release = r)) : null));
    const socket = new DesktopSocket(SYNC_URL);
    socket.close();
    release(11);
    await Bun.sleep(0);
    await Bun.sleep(0);
    expect(calls).toContainEqual({ cmd: "sync_close", args: { id: 11 } });
  });
});

describe("app updates", () => {
  test("check and install call the app's commands", async () => {
    const view: AppUpdateView = {
      currentVersion: "0.1.0",
      latestVersion: "0.2.0",
      available: true,
      notes: null,
      installsEnabled: true,
      installsDisabledReason: null,
      error: null,
    };
    const calls = recordIpc((c) => (c.cmd === "app_update_check" ? view : null));
    expect(await desktop.appUpdateCheck()).toEqual(view);
    await desktop.appUpdateCheck(true);
    await desktop.appUpdateInstall();
    expect(calls.map((c) => [c.cmd, c.args.force])).toEqual([
      ["app_update_check", false],
      ["app_update_check", true],
      ["app_update_install", undefined],
    ]);
  });
});

describe("the folder picker", () => {
  test("asks the app, and passes a cancel through as null", async () => {
    const calls = recordIpc(({ args }) => (args.start === "C:\\Downloads" ? "D:\\Torrents" : null));
    expect(await desktop.pickFolder("Download folder", "C:\\Downloads")).toBe("D:\\Torrents");
    expect(await desktop.pickFolder("Data folder")).toBeNull();
    expect(calls).toEqual([
      { cmd: "pick_folder", args: { title: "Download folder", start: "C:\\Downloads" } },
      { cmd: "pick_folder", args: { title: "Data folder", start: null } },
    ]);
  });
});

describe("mapping suggestions", () => {
  const base = { remote: "/srv/t", local: null, verified: false, via: null, locators: [] };
  test("say what's missing, or nothing when verified", () => {
    expect(suggestionNote({ ...base, local: "Z:\t", verified: true })).toBeNull();
    expect(suggestionNote({ ...base, local: "\\\\nas\\t", via: "smb://nas/t", locators: ["smb://nas/t"] })).toContain("can't be read through \\\\nas\\t");
    expect(suggestionNote({ ...base, locators: ["nfs://nas/srv/t"] })).toContain("Mount that share");
    expect(suggestionNote(base)).toContain("Settings → Files → Storage roots");
  });

  test("locators are edited one per line", () => {
    expect(parseLocators(" \\\\nas\\a,b \r\n\n smb://nas/t \n")).toEqual(["\\\\nas\\a,b", "smb://nas/t"]);
  });
});

describe("adding and editing a server", () => {
  test("normalizeServerUrl adds https:// only when no scheme is typed", () => {
    expect(normalizeServerUrl("")).toBe("");
    expect(normalizeServerUrl("   ")).toBe("");
    expect(normalizeServerUrl("seedbox.example.com")).toBe("https://seedbox.example.com");
    expect(normalizeServerUrl("seedbox.example.com:8742/torrents")).toBe("https://seedbox.example.com:8742/torrents");
    expect(normalizeServerUrl("https://seedbox.example.com")).toBe("https://seedbox.example.com");
    expect(normalizeServerUrl("http://localhost:8742")).toBe("http://localhost:8742");
    expect(normalizeServerUrl("ftp://example.com")).toBe("ftp://example.com");
  });

  test("defaultProfileName derives the hostname from a server URL", () => {
    expect(defaultProfileName("https://seedbox.example.com:8742/torrents")).toBe("seedbox.example.com");
    expect(defaultProfileName("seedbox.example.com")).toBe("seedbox.example.com");
    expect(defaultProfileName("http://localhost:8742")).toBe("localhost");
    expect(defaultProfileName("https://")).toBe("");
    expect(defaultProfileName("")).toBe("");
  });

  test("looksLikeTlsError flags certificate trust failures only", () => {
    expect(looksLikeTlsError("invalid peer certificate: UnknownIssuer")).toBe(true);
    expect(looksLikeTlsError("self-signed certificate in certificate chain")).toBe(true);
    expect(looksLikeTlsError("TLS handshake failed")).toBe(true);
    expect(looksLikeTlsError("connection refused")).toBe(false);
    expect(looksLikeTlsError("that registration token has expired")).toBe(false);
  });

  test("initialSignInMethod leads with browser approval unless editing an API-token profile", () => {
    const remote = newRemote();
    if (remote.mode !== "remote") throw new Error("expected remote");
    expect(initialSignInMethod(remote)).toBe("browser");
    expect(initialSignInMethod({ ...remote, id: "1", hasToken: true, device: { id: "d1", name: "PC" } })).toBe("browser");
    expect(initialSignInMethod({ ...remote, id: "1", hasToken: true, device: null })).toBe("apiToken");
    expect(initialSignInMethod(newLocal())).toBe("browser");
  });

  test("primarySubmitState matches the active route and whether connecting right away", () => {
    const base = {
      isNew: true,
      autoConnect: true,
      mode: "remote" as const,
      signInMethod: "token" as const,
      hasRegToken: true,
      hasApiToken: false,
      hasPairing: false,
      busyLabel: null,
    };
    expect(primarySubmitState(base)).toEqual({ label: "Register & connect", primary: true });
    expect(primarySubmitState({ ...base, autoConnect: false })).toEqual({ label: "Register & save", primary: true });
    expect(primarySubmitState({ ...base, isNew: false })).toEqual({ label: "Register & save", primary: true });
    expect(primarySubmitState({ ...base, isNew: false, hasRegToken: false })).toEqual({ label: "Save", primary: true });
    expect(primarySubmitState({ ...base, signInMethod: "apiToken", hasApiToken: true })).toEqual({ label: "Save & connect", primary: true });
    expect(primarySubmitState({ ...base, signInMethod: "apiToken", autoConnect: false })).toEqual({ label: "Save", primary: true });
    expect(primarySubmitState({ ...base, signInMethod: "browser", hasPairing: true })).toEqual({ label: "Save & connect", primary: true });
    expect(primarySubmitState({ ...base, mode: "local" })).toEqual({ label: "Save & start", primary: true });
    expect(primarySubmitState({ ...base, busyLabel: "Connecting…" })).toEqual({ label: "Connecting…", primary: true });
  });

  test("new server form keeps certificate and mappings collapsed and leads with browser approval", () => {
    const html = renderToStaticMarkup(
      createElement(ProfileEditor, {
        initial: newRemote(),
        connected: false,
        autoConnect: true,
        onSaved: () => {},
        onCancel: () => {},
      }),
    );
    expect(html).toContain("Certificate: Standard HTTPS");
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('role="radiogroup" aria-label="Sign-in method"');
    expect(html).toContain('role="radio" aria-checked="true">Approve in browser</button>');
    expect(html).toContain(">Registration token</button>");
    expect(html).toContain(">API token</button>");
    expect(html).toContain("Folder mappings (optional)");
    expect(html).not.toContain("<select");
    expect(html).not.toContain("title=");
    expect(html).not.toContain("Pair with the code");
  });

  test("editing a pinned-key API-token profile opens certificate settings and selects API token", () => {
    const existing: ProfileView = {
      id: "p1",
      name: "Seedbox",
      mode: "remote",
      baseUrl: "https://seedbox.example.com",
      trust: { kind: "pinned", spkiSha256: "a".repeat(64) },
      mappings: [],
      hasToken: true,
      device: null,
    };
    const html = renderToStaticMarkup(
      createElement(ProfileEditor, {
        initial: existing,
        connected: false,
        autoConnect: false,
        onSaved: () => {},
        onCancel: () => {},
      }),
    );
    expect(html).toContain("Certificate: Self-signed (key pinned)");
    expect(html).toContain("Pinned key");
    expect(html).toContain(">Pin key</button>");
    expect(html).toContain('role="radio" aria-checked="true">API token</button>');
  });

  test("ProfilesPanel highlights Add a server when empty and uses non-overlapping labels", () => {
    const empty: DesktopState = {
      version: "0.3.0",
      platform: "windows",
      profiles: [],
      activeId: null,
      connection: null,
      connectError: null,
      notice: null,
    };
    const emptyHtml = renderToStaticMarkup(createElement(ProfilesPanel, { state: empty, onChanged: () => {} }));
    expect(emptyHtml).toContain('class="primary">Add a server</button>');

    const withProfile: DesktopState = {
      ...empty,
      profiles: [
        {
          id: "p1",
          name: "Seedbox",
          mode: "remote",
          baseUrl: "https://seedbox.example.com",
          trust: { kind: "pinned", spkiSha256: "a".repeat(64) },
          mappings: [],
          hasToken: false,
          device: null,
        },
      ],
    };
    const listHtml = renderToStaticMarkup(createElement(ProfilesPanel, { state: withProfile, onChanged: () => {} }));
    expect(listHtml).toContain("not signed in");
    expect(listHtml).toContain("pinned key");
    expect(listHtml).not.toContain("paired key");
    expect(listHtml).not.toContain("no API token saved");
  });

  test("ProfilesPanel says Connected only while the live connection is up", () => {
    const state: DesktopState = {
      version: "0.3.0",
      platform: "windows",
      profiles: [
        {
          id: "p1",
          name: "Seedbox",
          mode: "remote",
          baseUrl: "https://seedbox.example.com",
          trust: { kind: "os" },
          mappings: [],
          hasToken: true,
          device: null,
        },
      ],
      activeId: "p1",
      connection: { profileId: "p1", local: false, lan: null },
      connectError: null,
      notice: null,
    };
    const html = (status?: "connecting" | "live" | "reconnecting") =>
      renderToStaticMarkup(createElement(ProfilesPanel, { state, status, onChanged: () => {} }));
    expect(html("live")).toContain(">Connected</span>");
    expect(html("connecting")).toContain(">Connecting…</span>");
    expect(html("reconnecting")).toContain(">Reconnecting…</span>");
    for (const s of ["connecting", "reconnecting", undefined] as const) expect(html(s)).not.toContain(">Connected<");
  });
});
