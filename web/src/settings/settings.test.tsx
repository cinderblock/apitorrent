import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { BlocklistStatus } from "../api/generated/BlocklistStatus";
import type { Settings } from "../api/generated/Settings";
import type { WatchFolder } from "../api/generated/WatchFolder";
import type { WatchFolderStatus } from "../api/generated/WatchFolderStatus";
import { blocklistLines } from "./blocklist";
import { countriesLines } from "./peerCountries";
import {
  SECTIONS,
  dirtySections,
  draftProblems,
  filterSections,
  forSaving,
  listTitles,
  parseAmount,
  parseLabels,
  pickRateUnit,
  rateFrom,
  rateIn,
  visibleSections,
} from "./model";
import { FilesSection, GroupsSection, NetworkSection, TransfersSection } from "./ServerSections";
import { newChoice } from "./networks";
import { newWatchFolder } from "./watchFolders";
import { WatchFoldersView } from "./WatchFoldersCard";

const BASE: Settings = {
  downloadRate: 0,
  uploadRate: 0,
  maxConnections: 200,
  maxHalfOpen: 0,
  connectRate: 0,
  maxOpenFiles: 512,
  queue: { maxActiveDownloads: 3, maxActiveSeeds: 0, maxActive: 0, ignoreSlow: false, slowDownloadRate: 0, slowUploadRate: 0, slowAfterSecs: 60 },
  downloads: { ownSlots: null, downloadRate: 0 },
  usenet: { unpack: true, keepArchives: false },
  groups: [],
  naming: "portable",
  library: {
    enabled: true,
    allowCopy: false,
    partialReuse: false,
    fingerprintRate: 0,
    retireSuperseded: false,
    updatedVersions: "keepSeeding",
    dedupe: "report",
    folderRescanHours: 24,
    shareRate: 0,
  },
  crossSeed: { automatic: false, incomplete: "offer", pauseSecs: 60, perDay: 100, repeatDays: 30, folder: "" },
  encryption: "enabled",
  seedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
  peerPort: 51413,
  dhtPort: 51414,
  discovery: { dht: true, lsd: true, upnp: true, natpmp: true },
  fileOrder: { by: "off" },
  unfinished: { folder: "", ending: false },
  reserveSpace: false,
  skipFiles: { enabled: false, patterns: [] },
  topFolder: "asIs",
  minFreeSpace: 0,
  moveCompleted: { enabled: false, to: "", when: "eachFile", rules: [] },
  unpack: { enabled: false, to: "" },
  unpackPasswords: undefined,
  unpackPasswordCount: 0,
  proxy: {
    type: "none",
    host: "",
    port: 1080,
    way: { via: "asTorrents" },
    username: "",
    passwordSet: false,
    proxyHostnames: true,
    proxyPeers: true,
    proxyTrackers: true,
    force: false,
  },
  blocklist: { enabled: false, source: "", refreshHours: 24 },
  peerCountries: { enabled: true, file: "" },
  i2p: { enabled: false, host: "127.0.0.1", port: 7656, way: { via: "asTorrents" }, tunnelLength: 3, tunnelCount: 3 },
  mcp: { enabled: false },
  altSpeeds: { downloadRate: 0, uploadRate: 0, schedule: { enabled: false, periods: [] } },
  networks: { interfaces: [], privateOnAll: false },
  webrtc: { enabled: true, stunServer: "" },
  newTorrentTrackers: [],
  watchFolders: [],
  trash: { byDefault: false, keepDays: 30 },
  readOnlyFolder: { enabled: false, path: "", everyone: false },
  backup: { everyDays: 0, keep: 5, folder: "", encrypt: false, passphraseSet: false, includeTrash: false, includeSignInLog: false },
  media: { shared: [], folders: [], tvs: { enabled: false, interface: "", moreInterfaces: [], port: 8743, name: "", subtitles: true }, cache: { enabled: false, folder: "", maxSize: 50 * 1024 ** 3 }, covers: { enabled: false, tokenSet: false }, udp: { enabled: false, port: 8744 } },
};

const SOCKS5: Settings["proxy"] = { ...BASE.proxy, type: "socks5", host: "proxy.example", username: "me", passwordSet: true };

const group = (name: string, labels: string[]) => ({ name, labels, downloadRate: 0, uploadRate: 0, maxConnections: 0, seedLimits: null, fileOrder: null, moveCompleted: null, unpack: null });

describe("settings page model", () => {
  test("every Settings field belongs to exactly one section", () => {
    const owned = SECTIONS.flatMap((s) => s.fields);
    expect(new Set(owned).size).toBe(owned.length);
    expect([...owned].sort()).toEqual(Object.keys(BASE).sort() as (keyof Settings)[]);
  });

  test("unsaved changes are reported by section, in nav order", () => {
    expect(dirtySections(BASE, BASE)).toEqual([]);
    const draft = { ...BASE, encryption: "required" as const, uploadRate: 1024, queue: { ...BASE.queue, ignoreSlow: true } };
    expect(dirtySections(BASE, draft)).toEqual(["transfers", "network"]);
    expect(listTitles(["transfers"])).toBe("Transfers");
    expect(listTitles(["transfers", "network"])).toBe("Transfers and Network");
    expect(listTitles(["transfers", "seeding", "network"])).toBe("Transfers, Seeding, and Network");
  });

  test("problems match the daemon's checks and point at their section", () => {
    expect(draftProblems(BASE)).toEqual([]);
    expect(draftProblems({ ...BASE, peerPort: 7000, dhtPort: 7000 })).toEqual([{ section: "network", message: "The peer port and the DHT port must differ." }]);
    // Both automatic is fine.
    expect(draftProblems({ ...BASE, peerPort: 0, dhtPort: 0 })).toEqual([]);
    const groups = [group(" ", ["a"]), group("TV", ["tv"]), group("TV ", ["b"]), group("tv", ["tv"])];
    const problems = draftProblems({ ...BASE, groups });
    expect(problems.every((p) => p.section === "groups")).toBe(true);
    expect(problems.map((p) => p.message)).toEqual([
      "Group 1 needs a name.",
      'Two groups are called "TV".',
      'Label "tv" is in two groups (TV and tv).',
    ]);
    // An interface still to be named isn't saved as "any interface".
    for (const stunServer of ["", " stun.example.org ", "stun:stun.example.org:3478", "192.0.2.1:19302", "2001:db8::1", "[2001:db8::1]:3478"]) {
      expect(draftProblems({ ...BASE, webrtc: { enabled: true, stunServer } })).toEqual([]);
    }
    for (const stunServer of ["https://stun.example.org", "a b", "host:0", "host:70000", "user@host", "stun:"]) {
      expect(draftProblems({ ...BASE, webrtc: { enabled: true, stunServer } }).map((p) => p.section)).toEqual(["network"]);
    }
    expect(draftProblems({ ...BASE, networks: { interfaces: [newChoice()], privateOnAll: false } }).map((p) => p.section)).toEqual(["network"]);
    expect(draftProblems({ ...BASE, newTorrentTrackers: [["udp://t.example:1"], ["t.example"]] })).toEqual([
      { section: "network", message: "Trackers for new torrents: Not an http, https, udp, ws, or wss tracker URL: t.example" },
    ]);
    // A proxy needs a host and a port; while off, anything goes.
    expect(draftProblems({ ...BASE, proxy: { ...BASE.proxy, port: 0 } })).toEqual([]);
    expect(draftProblems({ ...BASE, proxy: { ...SOCKS5, host: " ", port: 0 } })).toEqual([
      { section: "network", message: "The proxy needs a host." },
      { section: "network", message: "The proxy needs a port." },
    ]);
  });

  test("move destinations must be full paths, in the settings and in groups", () => {
    const moveCompleted = { enabled: true, to: "public", when: "eachFile" as const, rules: [] };
    expect(draftProblems({ ...BASE, moveCompleted })).toEqual([{ section: "files", message: "The destination must be a full path: public" }]);
    // Checked even while off: the daemon refuses it either way.
    expect(draftProblems({ ...BASE, moveCompleted: { ...moveCompleted, enabled: false } })).toHaveLength(1);
    expect(draftProblems({ ...BASE, groups: [{ ...group("TV", ["tv"]), moveCompleted }] })).toEqual([
      { section: "groups", message: "TV: The destination must be a full path: public" },
    ]);
  });

  test("the folder for unfinished files must be a full path, and is sent trimmed", () => {
    const on = (folder: string) => ({ ...BASE, unfinished: { folder, ending: true } });
    expect(draftProblems(on("/srv/unfinished"))).toEqual([]);
    expect(draftProblems(on("  "))).toEqual([]);
    expect(draftProblems(on("unfinished"))).toEqual([{ section: "files", message: "The folder for unfinished files must be a full path: unfinished" }]);
    expect(forSaving(on(" /srv/unfinished ")).unfinished).toEqual({ folder: "/srv/unfinished", ending: true });
  });

  test("watch folders need a full path each, and are sent trimmed", () => {
    const on = (...paths: string[]) => draftProblems({ ...BASE, watchFolders: paths.map((path) => ({ ...newWatchFolder(1), path })) }).map((p) => p.message);
    expect(on("/srv/watch", "D:\\watch", "\\\\nas\\watch")).toEqual([]);
    expect(on("", "watch", "/srv/a", "/srv/a ")).toEqual([
      "Watch folder 1 needs a path.",
      "The watch folder must be a full path: watch",
      "/srv/a is watched more than once.",
    ]);
    const f: WatchFolder = { ...newWatchFolder(1), path: " /srv/watch ", options: { savePath: " ", label: " tv ", unwantedPolicy: "hold" } };
    expect(forSaving({ ...BASE, watchFolders: [f] }).watchFolders).toEqual([
      { ...newWatchFolder(1), path: "/srv/watch", options: { label: "tv", unwantedPolicy: "hold" } },
    ]);
  });

  test("each time range in the speed schedule needs a day", () => {
    const altSpeeds = { ...BASE.altSpeeds, schedule: { enabled: true, periods: [{ days: [], start: 0, end: 60 }] } };
    expect(draftProblems({ ...BASE, altSpeeds })).toEqual([{ section: "transfers", message: "Each time range in the speed schedule needs at least one day." }]);
  });

  test("a blocklist needs a URL or a full path, once it's on", () => {
    const on = (source: string) => draftProblems({ ...BASE, blocklist: { enabled: true, source, refreshHours: 24 } });
    for (const good of ["https://list.example/a.gz?pin=1", "/srv/list.p2p", "C:\\lists\\a.dat", "\\\\nas\\lists\\a.dat"]) expect(on(good)).toEqual([]);
    for (const bad of ["", " ", "lists/a.p2p", "ftp://list.example/a", "https://"]) expect(on(bad).map((p) => p.section)).toEqual(["bans"]);
    expect(draftProblems({ ...BASE, blocklist: { enabled: false, source: "junk", refreshHours: 24 } })).toEqual([]);
    expect(forSaving({ ...BASE, blocklist: { ...BASE.blocklist, source: " /srv/a " } }).blocklist.source).toBe("/srv/a");
  });

  test("a file with peers' countries needs a full path, while they're shown", () => {
    const using = (file: string, enabled = true) => draftProblems({ ...BASE, peerCountries: { enabled, file } });
    expect(using("")).toEqual([]);
    expect(using(" /srv/countries.mmdb ")).toEqual([]);
    expect(using("D:\\geo\\countries.mmdb")).toEqual([]);
    expect(using("countries.mmdb").map((p) => p.section)).toEqual(["network"]);
    expect(using("countries.mmdb", false)).toEqual([]);
    expect(forSaving({ ...BASE, peerCountries: { enabled: true, file: " /a.mmdb " } }).peerCountries.file).toBe("/a.mmdb");
  });

  test("the countries' status says which database, or what went wrong", () => {
    const status = { database: null, builtAt: null, downloading: false, error: null };
    expect(countriesLines({ ...status, database: "DBIP-Country-Lite", builtAt: Date.UTC(2026, 11, 1) }).text).toContain("DBIP-Country-Lite");
    expect(countriesLines({ ...status, error: "no such file" })).toEqual({ text: null, problem: "Countries can't be shown: no such file" });
    expect(countriesLines({ ...status, downloading: true, error: "earlier" }).problem).toBeNull();
    expect(countriesLines(status).problem).toBeNull();
  });

  test("the blocklist's status says what's blocked and what went wrong", () => {
    const status: BlocklistStatus = {
      ranges: 2,
      fixedRanges: 0,
      plugins: [],
      skipped: 1,
      updatedAt: 1,
      fromEarlierSource: false,
      refreshing: false,
      error: null,
      failedAt: null,
      nextRefreshAt: 5,
    };
    const lines = (patch: Partial<BlocklistStatus>, enabled = true) => blocklistLines({ ...status, ...patch }, enabled, (ms) => `T${ms}`);
    expect(lines({})).toEqual({
      text: ["Blocking 2 address ranges, updated T1. 1 line couldn't be read and was left out.", "Next refresh: T5."],
      problem: null,
    });
    const failed = { error: "the server answered HTTP 503", failedAt: 3 };
    expect(lines(failed).problem).toBe("Refresh failed (T3): the server answered HTTP 503. Still using the last good list.");
    expect(lines(failed).text[1]).toBe("Trying again: T5.");
    expect(lines({ ...failed, fromEarlierSource: true }).problem).toEndWith("Still using the list from the earlier source.");
    const never = lines({ ...failed, updatedAt: null, ranges: 0, skipped: 0 });
    expect(never.problem).toBe("Refresh failed (T3): the server answered HTTP 503.");
    expect(never.text[0]).toBe("No list loaded yet, so nothing is blocked.");
    // Nothing loaded, but the command line's list is in force: never "nothing is blocked".
    expect(lines({ updatedAt: null, ranges: 0, skipped: 0, fixedRanges: 1, nextRefreshAt: null }).text).toEqual([
      "This list isn't loaded yet.",
      "Blocking 1 address range from the server's --blocklist option.",
    ]);
    // Off, with a list from the command line.
    expect(lines({ ranges: 0, fixedRanges: 1 }, false)).toEqual({ text: ["Blocking 1 address range from the server's --blocklist option."], problem: null });
    // A plugin's list is in force whether the setting is on or off.
    const plugins = [{ plugin: "my-lists", ranges: 1500, skipped: 0, updatedAt: 4 }];
    expect(lines({ ranges: 0, plugins }, false).text).toEqual([`Blocking ${(1500).toLocaleString()} address ranges from the my-lists plugin, updated T4.`]);
    expect(lines({ plugins }).text[2]).toStartWith("Also blocking");
    expect(lines({ ...failed, updatedAt: null, ranges: 0, skipped: 0, plugins }).text[0]).toBe("This list isn't loaded yet.");
    expect(lines({ ranges: 0, fixedRanges: 1, plugins }, false).text[1]).toStartWith("Also blocking");
  });

  test("saving trims group names, paths and hosts", () => {
    const s = forSaving({
      ...BASE,
      groups: [group(" TV ", ["tv"])],
    });
    expect(s.groups[0]?.name).toBe("TV");
    expect(forSaving({ ...BASE, moveCompleted: { ...BASE.moveCompleted, to: " /srv/public " } }).moveCompleted.to).toBe("/srv/public");
    expect(forSaving({ ...BASE, proxy: { ...SOCKS5, host: " proxy.example " } }).proxy.host).toBe("proxy.example");
    expect(forSaving({ ...BASE, networks: { interfaces: [newChoice(" wg0 ")], privateOnAll: false } }).networks.interfaces[0]?.interface).toBe("wg0");
  });

  test("a proxy password typed, kept or removed marks the network section", () => {
    const saved = { ...BASE, proxy: SOCKS5 };
    expect(dirtySections(saved, saved)).toEqual([]);
    expect(dirtySections(saved, { ...saved, proxy: { ...SOCKS5, password: "new" } })).toEqual(["network"]);
    expect(dirtySections(saved, { ...saved, proxy: { ...SOCKS5, password: "" } })).toEqual(["network"]);
  });

  test("who sees which sections", () => {
    const ids = (a: { serverAdmin: boolean; spaceAdmin: boolean }) => visibleSections(a).map((s) => s.id);
    expect(ids({ serverAdmin: false, spaceAdmin: false })).not.toContain("updates");
    expect(ids({ serverAdmin: false, spaceAdmin: false })).not.toContain("passkeys");
    expect(ids({ serverAdmin: false, spaceAdmin: true })).toContain("passkeys");
    expect(ids({ serverAdmin: true, spaceAdmin: true })).toContain("updates");
    expect(ids({ serverAdmin: false, spaceAdmin: true })).not.toContain("media");
    expect(ids({ serverAdmin: true, spaceAdmin: true })).toContain("media");
  });

  test("the nav filter matches titles, summaries and keywords, every word", () => {
    const ids = (q: string) => filterSections(SECTIONS, q).map((s) => s.id);
    expect(ids("")).toHaveLength(SECTIONS.length);
    // Word starts: "port" finds ports (and portable names, and Português), not "import".
    expect(ids("port")).toEqual(["network", "files", "appearance"]);
    expect(ids("ports dht")).toEqual(["network"]);
    expect(ids("RATIO")).toEqual(["seeding", "groups"]);
    expect(ids("dark")).toEqual(["appearance"]);
    expect(ids("deluge")).toEqual(["import"]);
    expect(ids("deluge import")).toEqual(["import"]);
    expect(ids("socks5")).toEqual(["network"]);
    expect(ids("dlna")).toEqual(["media"]);
    expect(ids("tv")).toEqual(["media"]);
    expect(ids("nothing like this")).toEqual([]);
  });

  test("rates read in the unit that fits, and store whole KiB/s", () => {
    expect(pickRateUnit(0)).toBe("KiB");
    expect(pickRateUnit(500 * 1024)).toBe("KiB");
    expect(pickRateUnit(5 * 1024 * 1024)).toBe("MiB");
    expect(pickRateUnit(1.5 * 1024 * 1024)).toBe("MiB");
    // 1000 KiB/s isn't a round number of MiB/s: stays in KiB/s.
    expect(pickRateUnit(1000 * 1024)).toBe("KiB");
    expect(rateIn(5 * 1024 * 1024, "MiB")).toBe(5);
    expect(rateIn(1536 * 1024, "KiB")).toBe(1536);
    expect(rateFrom(1.5, "MiB")).toBe(1536 * 1024);
    expect(rateFrom(100, "KiB")).toBe(100 * 1024);
    expect(rateFrom(0.4, "KiB")).toBe(1024);
    expect(rateFrom(0, "MiB")).toBe(0);
    expect(parseAmount("")).toBe(0);
    expect(parseAmount(" 2,5 ")).toBe(2.5);
    expect(parseAmount("abc")).toBe(0);
    expect(parseAmount("-3")).toBe(0);
  });

  test("labels typed with commas", () => {
    expect(parseLabels("")).toEqual([]);
    expect(parseLabels("tv,")).toEqual(["tv"]);
    expect(parseLabels(" tv , movies,, tv ")).toEqual(["tv", "movies"]);
  });
});

describe("settings sections render", () => {
  const props = { draft: BASE, saved: BASE, update: () => {}, serverAdmin: true, reload: () => {} };

  test("transfers: empty limits read as unlimited, the slow rows only when on", () => {
    const html = renderToStaticMarkup(<TransfersSection {...props} />);
    expect(html).toContain('placeholder="Unlimited"');
    expect(html).toContain('value="3"');
    expect(html).not.toContain("Slow while downloading below");
    const on = renderToStaticMarkup(<TransfersSection {...props} draft={{ ...BASE, queue: { ...BASE.queue, ignoreSlow: true } }} />);
    expect(on).toContain("Slow while downloading below");
  });

  test("network: encryption as radio cards, the current one picked", () => {
    const html = renderToStaticMarkup(<NetworkSection {...props} />);
    expect(html).toContain('role="radiogroup"');
    expect(html).toMatch(/class="s-choice picked"><input type="radio"[^>]*checked=""[^>]*value="enabled"/);
    expect(html).toContain('value="51413"');
    // No proxy: only the choice of type.
    expect(html).toContain("Proxy type");
    expect(html).not.toContain("s-proxy-host");
  });

  test("network: a proxy's fields, the password never shown, force implying peers and trackers", () => {
    const html = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, proxy: SOCKS5 }} />);
    expect(html).toContain('value="proxy.example"');
    expect(html).toContain('type="password"');
    expect(html).toContain("Leave empty to keep it");
    expect(html).toContain("(saved)");
    expect(html).toContain(">Remove</button>");
    expect(html).not.toContain("UDP trackers are skipped");
    const removing = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, proxy: { ...SOCKS5, password: "" } }} />);
    expect(removing).toContain("(will be removed)");
    expect(removing).toContain(">Keep</button>");
    const forced = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, proxy: { ...SOCKS5, proxyPeers: false, force: true } }} />);
    expect(forced.match(/Always, with force proxy\./g)).toHaveLength(2);
    expect(forced).toContain("no incoming connections");
    // SOCKS4 has no password, and neither it nor HTTP carries UDP trackers.
    const socks4 = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, proxy: { ...SOCKS5, type: "socks4" } }} />);
    expect(socks4).not.toContain('type="password"');
    expect(socks4).toContain("UDP trackers are skipped while trackers go through a SOCKS4 proxy.");
  });

  test("network: WebTorrent peers, with a STUN server only by choice, and never with a proxy", () => {
    const html = renderToStaticMarkup(<NetworkSection {...props} draft={BASE} />);
    expect(html).toContain("Connect to WebTorrent peers");
    expect(html).toMatch(/id="s-stun"[^>]* value=""/);
    expect(html).not.toContain("Not used while a proxy is set");
    const proxied = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, proxy: SOCKS5 }} />);
    expect(proxied).toContain("Not used while a proxy is set");
    const off = renderToStaticMarkup(<NetworkSection {...props} draft={{ ...BASE, webrtc: { enabled: false, stunServer: "" } }} />);
    expect(off).not.toContain("s-stun");
  });

  test("groups: an empty state, then collapsed cards with their labels", () => {
    expect(renderToStaticMarkup(<GroupsSection {...props} />)).toContain("No groups yet");
    const html = renderToStaticMarkup(<GroupsSection {...props} draft={{ ...BASE, groups: [{ ...group("TV", ["tv", "anime"]), uploadRate: 2 * 1024 * 1024 }] }} />);
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('<span class="chip">anime</span>');
    expect(html).toContain("↑ 2.00 MiB/s");
    const own = renderToStaticMarkup(
      <GroupsSection {...props} draft={{ ...BASE, groups: [{ ...group("TV", ["tv"]), fileOrder: { by: "name" }, moveCompleted: { ...BASE.moveCompleted, enabled: true, to: "/srv/tv" } }] }} />,
    );
    expect(own).toContain("Order: By name");
    expect(own).toContain("Move: To /srv/tv as each file finishes");
  });

  test("watch folders: what went wrong shows while folded, the options once open", () => {
    const folder: WatchFolder = {
      ...newWatchFolder(2),
      path: "/srv/watch",
      options: { label: "tv", tags: ["hd"], unwantedPolicy: "hold", limits: { downloadRate: 2048, uploadRate: 0, maxConnections: null, uploadSlots: null } },
    };
    const status: WatchFolderStatus = {
      path: "/srv/watch",
      checkedAt: 1,
      problem: null,
      files: [
        { name: "b.torrent", state: "failed", message: "not bencoded", at: 2 },
        { name: "a.torrent", state: "added", message: null, at: 1 },
      ],
    };
    const view = (patch: Partial<Parameters<typeof WatchFoldersView>[0]>) =>
      renderToStaticMarkup(
        <WatchFoldersView
          folders={[folder]}
          saved={[folder]}
          spaces={[
            { id: 1, name: "Home" },
            { id: 2, name: "Films" },
          ]}
          status={[status]}
          error={null}
          onChange={() => {}}
          {...patch}
        />,
      );
    const folded = view({});
    expect(folded).toContain('<span class="chip">tv</span>');
    expect(folded).toContain("→ <bdi>Films</bdi>");
    expect(folded).toContain("b.torrent");
    expect(folded).toContain("not bencoded");
    expect(folded).not.toContain("a.torrent");
    expect(folded).not.toContain("Remove watch folder");
    expect(view({ status: [{ ...status, problem: "there is no such folder" }] })).toContain("there is no such folder");
    // Nothing is said of a folder that isn't saved, or is off.
    expect(view({ saved: [] })).not.toContain("b.torrent");
    expect(view({ folders: [{ ...folder, enabled: false }] })).not.toContain("b.torrent");
    const open = view({ initialOpen: [0] });
    expect(open).toContain("a.torrent");
    expect(open).toContain('value="/srv/watch"');
    expect(open).toMatch(/class="s-choice picked"><input type="radio"[^>]*value="2"/);
    expect(open).toContain("1 set");
  });

  test("files: download order and moving, the move fields only while it is on", () => {
    const html = renderToStaticMarkup(<FilesSection {...props} />);
    expect(html).toContain("Download order");
    expect(html).toMatch(/<option value="off" selected="">No preference<\/option>/);
    expect(html).not.toContain("Move to");
    const on = renderToStaticMarkup(
      <FilesSection {...props} draft={{ ...BASE, moveCompleted: { enabled: true, to: "/srv/public", when: "wholeTorrent", rules: [{ pattern: "*.mkv", to: "" }] } }} />,
    );
    expect(on).toContain('value="/srv/public"');
    expect(on).toContain('aria-label="Rule 1 pattern"');
    expect(on).toMatch(/<option value="wholeTorrent" selected="">/);
  });
});
