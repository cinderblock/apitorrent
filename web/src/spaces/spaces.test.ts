import { describe, expect, test } from "bun:test";

import { emptyForm, formOf, settingsOf, slugFrom } from "./form";
import { prefixOf, slugOf, spaceHome, stripPrefix, withPrefix } from "./prefix";

describe("space prefixes", () => {
  test("are read from the path", () => {
    expect(slugOf("/s/tv/rules")).toBe("tv");
    expect(slugOf("/s/tv")).toBe("tv");
    expect(slugOf("/s/a-b2/")).toBe("a-b2");
    expect(slugOf("/rules")).toBeNull();
    expect(slugOf("/s/TV/x")).toBeNull();
    expect(slugOf("/s/-x/")).toBeNull();
    expect(slugOf("/spaces")).toBeNull();
  });

  test("are kept when moving inside a space", () => {
    expect(prefixOf("/s/tv/rules")).toBe("/s/tv");
    expect(stripPrefix("/s/tv/rules")).toBe("/rules");
    expect(stripPrefix("/s/tv")).toBe("/");
    expect(stripPrefix("/plugins")).toBe("/plugins");
    expect(withPrefix("/s/tv/", "/rules")).toBe("/s/tv/rules");
    expect(withPrefix("/s/tv/rules", "/")).toBe("/s/tv/");
    expect(withPrefix("/rules", "/")).toBe("/");
    expect(withPrefix("/s/tv/", "/s/movies/")).toBe("/s/movies/");
  });

  test("follow the path the server is under", () => {
    const base = "/torrents";
    expect(slugOf("/torrents/s/tv/rules", base)).toBe("tv");
    expect(slugOf("/torrents/rules", base)).toBeNull();
    expect(prefixOf("/torrents/s/tv", base)).toBe("/torrents/s/tv");
    expect(prefixOf("/torrents/", base)).toBe("/torrents");
    expect(stripPrefix("/torrents/s/tv/rules", base)).toBe("/rules");
    expect(stripPrefix("/torrents/rules", base)).toBe("/rules");
    expect(stripPrefix("/torrents", base)).toBe("/");
    expect(withPrefix("/torrents", "/rules", base)).toBe("/torrents/rules");
    expect(withPrefix("/torrents/s/tv/rules", "/", base)).toBe("/torrents/s/tv/");
    expect(withPrefix("/torrents/s/tv/", "/s/movies/", base)).toBe("/torrents/s/movies/");
    expect(spaceHome("tv", base)).toBe("/torrents/s/tv/");
  });
});

describe("the space form", () => {
  test("round-trips settings", () => {
    const s = {
      storageRoots: ["/srv/tv", "/mnt/b"],
      downloadDir: "/srv/tv/new",
      folderRules: [{ label: "shows", folder: "shows" }],
      matchRules: {
        trackers: ["tv.example.org"],
        keywords: ["S01", "1080p"],
        fileTypes: ["mkv", "mp4"],
        defaultLabel: "tv",
      },
      icon: "TV",
      color: "blue",
      downloadRate: 2048,
      uploadRate: 0,
      maxConnections: 100,
      maxActive: 0,
      maxActiveDownloads: 3,
      maxActiveSeeds: 0,
      networks: { own: { interfaces: [{ interface: "wg0", backup: false, dns: ["10.2.0.1"], peerPort: 51000 }], privateOnAll: false } },
      moveCompleted: { enabled: true, to: "/srv/tv/done", when: "wholeTorrent" as const, rules: [] },
    };
    expect(settingsOf(formOf("tv", "TV", "", s))).toEqual(s);
    // Any interface isn't the same as the server's.
    const any = { ...s, networks: { own: { interfaces: [], privateOnAll: false } } };
    expect(settingsOf(formOf("tv", "TV", "", any))).toEqual(any);
    const servers = { ...s, networks: { own: null } };
    expect(settingsOf(formOf("tv", "TV", "", servers))).toEqual(servers);
    const follows = { ...s, moveCompleted: null };
    expect(settingsOf(formOf("tv", "TV", "", follows))).toEqual(follows);
  });

  test("refuses to move completed files nowhere, or to a folder that isn't a full path", () => {
    const move = (to: string, enabled = true) => settingsOf({ ...emptyForm(), moveCompleted: { enabled, to, when: "wholeTorrent", rules: [] } });
    expect(move(" ")).toBeTypeOf("string");
    expect(move("done")).toBeTypeOf("string");
    expect(move(" /srv/done ")).toMatchObject({ moveCompleted: { enabled: true, to: "/srv/done" } });
    expect(move("", false)).toMatchObject({ moveCompleted: { enabled: false } });
  });

  test("refuses folder rules without a label", () => {
    expect(settingsOf({ ...emptyForm(), folderRules: "= /x" })).toBeTypeOf("string");
    expect(settingsOf({ ...emptyForm(), downloadKib: "-3" })).toMatchObject({ downloadRate: 0 });
  });

  test("refuses an interface without a name", () => {
    const networks = { interfaces: [{ interface: "", backup: false, dns: [], peerPort: 0 }], privateOnAll: false };
    expect(settingsOf({ ...emptyForm(), networks })).toContain("Choose a network interface");
  });

  test("slugs come from names", () => {
    expect(slugFrom("My TV shows!")).toBe("my-tv-shows");
    expect(slugFrom("  ")).toBe("");
  });
});
