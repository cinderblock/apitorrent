import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { MediaAddress } from "../api/generated/MediaAddress";
import type { MediaCacheSettings } from "../api/generated/MediaCacheSettings";
import type { MediaCacheStatus } from "../api/generated/MediaCacheStatus";
import type { MediaCoverSettings } from "../api/generated/MediaCoverSettings";
import type { MediaCoverStatus } from "../api/generated/MediaCoverStatus";
import type { MediaRemote } from "../api/generated/MediaRemote";
import type { MediaServer } from "../api/generated/MediaServer";
import type { MediaSettings } from "../api/generated/MediaSettings";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { TvNetworkStatus } from "../api/generated/TvNetworkStatus";
import type { TvStatus } from "../api/generated/TvStatus";
import { address } from "./addresses";
import { GIB, cacheLines, coverLines, folderLine, mediaProblem, remoteState, sharesOf, trimMedia, tvInterfaces, tvLines, udpLines, withFolder, withShares, withTvInterfaces } from "./media";
import { MediaCacheView, MediaServersView, MediaView } from "./MediaCards";
import { MediaCoversView } from "./MediaCovers";
import { MediaRemotesView } from "./MediaRemotes";

const NO_COPIES: MediaCacheSettings = { enabled: false, folder: "", maxSize: 50 * GIB };
const OFF: MediaSettings = { shared: [], folders: [], tvs: { enabled: false, interface: "", moreInterfaces: [], port: 8743, name: "", subtitles: true }, cache: NO_COPIES, covers: { enabled: false, tokenSet: false }, udp: { enabled: false, port: 8744 } };
const ON: MediaSettings = { shared: [{ space: 1, label: "films" }], folders: [], tvs: { enabled: true, interface: "eth0", moreInterfaces: [], port: 8743, name: "Attic", subtitles: true }, cache: NO_COPIES, covers: { enabled: false, tokenSet: false }, udp: { enabled: false, port: 8744 } };
const network = (patch: Partial<TvNetworkStatus> = {}): TvNetworkStatus => ({ interface: "eth0", state: "on", address: "192.0.2.7:8743", public: false, problem: null, ...patch });
const status = (networks: TvNetworkStatus[] = [network()], playing = 0): TvStatus => {
  const { state, address, public: isPublic, problem } = networks[0] ?? network({ state: "off", address: null });
  return { state, address, public: isPublic, problem, playing, networks };
};
const eth = (name: string, addresses: string[], up = true): NetworkInterface => ({ name, up, addresses });

describe("what is shared", () => {
  test("each space shares nothing, some labels, or everything", () => {
    const shared = [
      { space: 1, label: "films" },
      { space: 2, label: null },
      { space: 1, label: "music" },
    ];
    expect(sharesOf(shared, 1)).toEqual({ shares: "labels", labels: ["films", "music"] });
    expect(sharesOf(shared, 2)).toEqual({ shares: "everything", labels: [] });
    expect(sharesOf(shared, 3)).toEqual({ shares: "nothing", labels: [] });
  });

  test("a change leaves the other spaces alone, and undoing it leaves nothing to save", () => {
    const shared = [
      { space: 1, label: "films" },
      { space: 2, label: null },
    ];
    const all = withShares(shared, 1, "everything");
    expect(all).toEqual([
      { space: 1, label: null },
      { space: 2, label: null },
    ]);
    expect(withShares(all, 1, ["films"])).toEqual(shared);
    expect(withShares(shared, 1, [])).toEqual([{ space: 2, label: null }]);
    expect(withShares([], 3, ["a", "b"])).toEqual([
      { space: 3, label: "a" },
      { space: 3, label: "b" },
    ]);
  });
});

describe("shared folders", () => {
  const folders = [
    { path: "/srv/films", space: 1 },
    { path: "/srv/music", space: 2 },
  ];

  test("each is shared once from a space", () => {
    expect(withFolder(folders, 1, "/srv/films")).toEqual(folders);
    expect(withFolder(folders, 2, "/srv/films")).toEqual([...folders, { path: "/srv/films", space: 2 }]);
  });

  test("say what is in them, or why not", () => {
    const status = [
      { path: "/srv/films", files: 2, problem: null },
      { path: "/srv/music", files: null, problem: "it isn't there" },
      { path: "/srv/new", files: null, problem: null },
    ];
    expect(folderLine("/srv/films", status)).toMatchObject({ problem: false });
    expect(folderLine("/srv/films", status)!.text).toStartWith("2 films, songs, and pictures found");
    expect(folderLine("/srv/music", status)).toMatchObject({ problem: true });
    expect(folderLine("/srv/music", status)!.text).toContain("it isn't there");
    expect(folderLine("/srv/new", status)).toMatchObject({ problem: false });
    // Not saved yet.
    expect(folderLine("/srv/other", status)).toBeNull();
  });

  test("are listed with their space", () => {
    const html = renderToStaticMarkup(
      <MediaView
        value={{ ...ON, shared: [], folders }}
        saved={ON}
        spaces={[
          { id: 1, name: "Home" },
          { id: 2, name: "Band" },
        ]}
        interfaces={[]}
        status={null}
        udp={null}
        found={[{ path: "/srv/films", files: 2, problem: null }]}
        others={false}
        error={null}
        onChange={() => {}}
      />,
    );
    const [home, band] = html.split("Folders shared from Band");
    expect(home).toContain("Remove /srv/films");
    expect(home).toContain("2 films, songs, and pictures");
    expect(home).not.toContain("/srv/music");
    expect(band).toContain("Remove /srv/music");
    expect(html).not.toContain("Nothing is shared yet");
  });
});

describe("covers", () => {
  const NONE: MediaCoverStatus = { titles: 0, found: 0, looking: false, problem: null };
  const text = (s: Partial<MediaCoverStatus>) => coverLines({ ...NONE, ...s }).map((l) => l.text);

  test("says how many there are, and what is wrong", () => {
    expect(text({})).toEqual(["No films or shows to look up yet."]);
    expect(text({ titles: 9, found: 7 })).toEqual(["Found covers for 7 of 9 films and shows."]);
    expect(text({ titles: 9, found: 2, looking: true })).toEqual(["Looking for covers… Found 2 of 9 so far."]);
    expect(coverLines({ ...NONE, problem: "no token" })).toEqual([{ text: "Can't look for covers: no token", problem: true }]);
  });

  test("asks for a token once they are on, and credits TMDB", () => {
    const render = (value: MediaCoverSettings) => renderToStaticMarkup(<MediaCoversView value={value} saved={value} status={NONE} onChange={() => {}} />);
    const off = render({ enabled: false, tokenSet: false });
    expect(off).not.toContain("API Read Access Token");
    expect(off).not.toContain("No films or shows");
    const on = render({ enabled: true, tokenSet: true });
    expect(on).toContain("not endorsed or certified by TMDB");
    expect(on).toContain("(saved)");
    expect(on).toContain("No films or shows");
  });

  test("a pasted token is sent without what is around it, and only when there is one", () => {
    const covers = (c: MediaCoverSettings) => trimMedia({ ...OFF, covers: c }).covers;
    expect(covers({ enabled: true, token: " eyJ.a.b\n", tokenSet: false }).token).toBe("eyJ.a.b");
    expect("token" in covers({ enabled: true, tokenSet: true })).toBe(false);
  });
});

describe("the media server for TVs", () => {
  const render = (value: MediaSettings, s: TvStatus | null, interfaces: NetworkInterface[] = []) =>
    renderToStaticMarkup(
      <MediaView value={value} saved={value} spaces={[{ id: 1, name: "Home" }]} interfaces={interfaces} status={s} udp={{ port: 8744, problem: null }} found={[]} others={false} error={null} onChange={() => {}} />,
    );

  test("asks nothing more until it is on, and then says who can see it", () => {
    expect(render(OFF, status([]))).not.toContain("DLNA has no sign-in");
    const html = render(ON, status());
    expect(html).toContain("DLNA has no sign-in");
    expect(html).toContain("192.0.2.7:8743");
    expect(html).toContain('value="films"');
    expect(html).not.toContain("Nothing is shared yet");
    expect(render({ ...ON, shared: [] }, status())).toContain("Nothing is shared yet");
  });

  test("offers interfaces with an IPv4 address, and keeps the chosen one", () => {
    const html = render(ON, null, [eth("wlan0", ["192.0.2.9"]), eth("tun0", ["fd00::1"]), eth("eth1", ["192.0.2.10"], false)]);
    expect(html).toContain('value="wlan0"');
    expect(html).not.toContain('value="tun0"');
    expect(html).not.toContain('value="eth1"');
    expect(html).toContain('value="eth0"');
  });

  test("can be for several networks", () => {
    const both = { ...ON.tvs, moreInterfaces: ["tun0"] };
    expect(tvInterfaces(both)).toEqual(["eth0", "tun0"]);
    expect(withTvInterfaces(["eth0", "tun0"])).toEqual({ interface: "eth0", moreInterfaces: ["tun0"] });
    expect(withTvInterfaces([])).toEqual({ interface: "", moreInterfaces: [] });
    const html = render({ ...ON, tvs: both }, null, [eth("eth0", ["192.0.2.9"]), eth("wlan0", ["192.0.2.10"])]);
    const checked = [...html.matchAll(/<input[^>]*type="checkbox"[^>]*>/g)].map((m) => m[0]).filter((i) => i.includes("checked"));
    expect(checked.filter((i) => i.includes('value="eth0"') || i.includes('value="tun0"'))).toHaveLength(2);
    expect(checked.some((i) => i.includes('value="wlan0"'))).toBe(false);
    // The first can be missing when it comes from a script.
    expect(trimMedia({ ...ON, tvs: { ...ON.tvs, interface: " ", moreInterfaces: ["eth1", " eth1 "] } }).tvs).toMatchObject({ interface: "eth1", moreInterfaces: [] });
  });

  test("needs an interface only while it is on, and has a port either way", () => {
    expect(mediaProblem(OFF)).toBeNull();
    expect(mediaProblem(ON)).toBeNull();
    expect(mediaProblem({ ...ON, tvs: { ...ON.tvs, interface: " " } })).not.toBeNull();
    expect(mediaProblem({ ...ON, tvs: { ...ON.tvs, port: 0 } })).toBeNull();
    expect(trimMedia({ ...OFF, tvs: { ...OFF.tvs, port: 0, name: " Attic " } }).tvs).toEqual({ ...OFF.tvs, name: "Attic" });
  });

  test("says how it is doing", () => {
    expect(tvLines(status([]))).toEqual([]);
    expect(tvLines(status()).map((l) => l.problem)).toEqual([false]);
    expect(tvLines(status([network({ public: true })], 2)).map((l) => l.problem)).toEqual([false, true, false]);
    expect(tvLines(status([network({ state: "noNetwork" })]))[0]!.text).toContain("eth0");
    const lines = tvLines(status([network(), network({ interface: "wlan0", state: "failed", address: null, problem: "port 8743 is taken" })]));
    expect(lines.map((l) => l.problem)).toEqual([false, true]);
    expect(lines[0]!.text).toContain("eth0");
    expect(lines[1]!.text).toContain("wlan0");
    expect(lines[1]!.text).toContain("port 8743 is taken");
  });
});

describe("sending over UDP", () => {
  const render = (value: MediaSettings, saved = value) =>
    renderToStaticMarkup(
      <MediaView value={value} saved={saved} spaces={[]} interfaces={[]} status={null} udp={{ port: 8744, problem: null }} found={[]} others={false} error={null} onChange={() => {}} />,
    );

  test("asks for a port once it is on, and says how it is doing", () => {
    const on = { ...OFF, udp: { enabled: true, port: 9000 } };
    expect(render(OFF)).not.toContain("s-media-udp-port");
    expect(render(on)).toMatch(/id="s-media-udp-port"[^>]*value="9000"/);
    expect(render(on)).toContain("UDP port 8744");
    // Not saved yet.
    expect(render(on, OFF)).not.toContain("UDP port 8744");
    expect(udpLines({ port: null, problem: null })).toEqual([]);
    expect(udpLines({ port: null, problem: "the port is taken" })).toEqual([{ text: "Can't send over UDP: the port is taken. apitorrent keeps trying.", problem: true }]);
    expect(trimMedia({ ...on, udp: { enabled: true, port: 0 } }).udp).toEqual({ enabled: true, port: 8744 });
  });
});

describe("media from other servers", () => {
  const server: MediaServer = { id: "a1", name: "Seedbox", url: "https://seedbox.example.org/", otherUrls: [], addresses: [address("https://seedbox.example.org/")], fastestUrl: null, fastestProxy: null, overUdp: false, pairingCode: null, problem: null };
  const none = async () => {};

  test("lists them, with what is wrong", () => {
    const html = renderToStaticMarkup(<MediaServersView servers={[server, { ...server, id: "a2", name: "Other", problem: "it doesn't answer" }]} tvsOn proxies onAdd={none} onChange={none} onRemove={none} />);
    expect(html).toContain("https://seedbox.example.org/");
    expect(html).toContain("Remove Seedbox");
    expect(html).toContain("it doesn&#x27;t answer");
    expect(html).not.toContain("s-ms-token");
    expect(html).not.toContain("above is off");
    expect(renderToStaticMarkup(<MediaServersView servers={[server]} tvsOn={false} proxies onAdd={none} onChange={none} onRemove={none} />)).toContain("above is off");
  });

  test("its addresses, and which one is in use", () => {
    const at = (url: string, more: Partial<MediaAddress> = {}): MediaAddress => ({ ...address(url), ...more });
    const relay = "https://relay.example.org/";
    const show = (s: MediaServer, editing: string | null = null) =>
      renderToStaticMarkup(<MediaServersView servers={[s]} tvsOn proxies onAdd={none} onChange={none} onRemove={none} initialEditing={editing} />);
    const two = { ...server, addresses: [at(server.url), at(relay, { priority: 1 })], fastestUrl: relay };
    expect(show(two)).toContain(`${relay} · priority 1 · in use<`);
    expect(show(two)).toContain(`${server.url}<`);
    expect(show({ ...two, overUdp: true })).toContain(`${relay} · priority 1 · in use, over UDP<`);
    // One address for each: only the one that carries it now is in use.
    const each = { ...two, addresses: [at(relay, { priority: 1, transport: "udp" }), at(relay, { transport: "tcp" })], overUdp: true };
    expect(show(each)).toContain(`${relay} · priority 1 · UDP only · in use<`);
    expect(show(each)).toContain(`${relay} · TCP only<`);
    expect(show({ ...server, overUdp: true })).toContain(`${server.url} · using UDP<`);

    // The same address with a proxy and without.
    const proxy = "socks5h://me:*****@127.0.0.1:1080";
    const both = { ...two, addresses: [at(relay, { proxy }), at(relay), at(relay, { proxy: "system" })], fastestProxy: proxy };
    expect(show(both)).toContain(`${relay} · through ${proxy} · in use<`);
    expect(show(both)).toContain(`${relay}<`);
    expect(show(both)).toContain("proxy<");
    const editing = show(both, "a1");
    expect(editing).toContain(`value="${proxy}"`);
    // Only the one without a proxy has a choice of what large files come over.
    expect(editing.match(/>Fastest</g)).toHaveLength(1);
    expect(editing.match(/>Custom</g)).toHaveLength(3);

    expect(show(two)).toContain("Edit Seedbox");
    expect(show(two)).not.toContain("s-ms-address");
    const edit = show(two, "a1");
    expect(edit).toContain('id="s-ms-address"');
    for (const url of [server.url, relay]) expect(edit).toContain(`Remove ${url}`);
    // One that was rolled there.
    expect(edit).toMatch(/id="s-ms-new-token"[^>]*type="password"/);
  });

  test("a server from before 0.6.8 still shows, without what it can't do", () => {
    const { addresses: _, ...old } = { ...server, otherUrls: ["https://relay.example.org/"] };
    const html = renderToStaticMarkup(<MediaServersView servers={[old as MediaServer]} tvsOn proxies onAdd={none} onChange={none} onRemove={none} />);
    expect(html).toContain("https://relay.example.org/");
    expect(html).not.toContain("Edit Seedbox");
  });

  test("a server from before proxies isn't asked for one", () => {
    const show = (proxies: boolean, more: { initialAdding?: boolean; initialEditing?: string }) =>
      renderToStaticMarkup(<MediaServersView servers={[server]} tvsOn proxies={proxies} onAdd={none} onChange={none} onRemove={none} {...more} />);
    for (const more of [{ initialAdding: true }, { initialEditing: "a1" }]) {
      expect(show(true, more)).toContain("Proxy<");
      expect(show(false, more)).not.toContain("Proxy<");
    }
  });

  test("the token is typed out of sight", () => {
    const html = renderToStaticMarkup(<MediaServersView servers={[]} tvsOn proxies onAdd={none} onChange={none} onRemove={none} initialAdding />);
    expect(html).toMatch(/<input[^>]*id="s-ms-token"[^>]*type="password"/);
  });
});

describe("who gets the shared media", () => {
  const box: MediaRemote = {
    token: "t1",
    name: "Den",
    user: "Sam",
    yours: true,
    space: 1,
    createdAt: 0,
    lastUsedAt: Date.UTC(2026, 11, 29, 2, 5),
    transfers: 0,
    speed: 0,
    addresses: ["198.51.100.7"],
    lastDay: 3 * GIB,
    lastMonth: 40 * GIB,
    total: 80 * GIB,
  };
  type Props = Parameters<typeof MediaRemotesView>[0];
  const none = () => Promise.resolve();
  const view = (props: Partial<Props>) =>
    renderToStaticMarkup(<MediaRemotesView remotes={[]} error={null} creates rolls space={null} nothing={false} onCreate={none} onRoll={none} onRevoke={none} {...props} />);
  const show = (r: Partial<MediaRemote> = {}, what: "roll" | "revoke" | null = null) => view({ remotes: [{ ...box, ...r }], creates: false, initialAsked: what && { token: "t1", what } });

  test("what goes to it now", () => {
    const busy = { transfers: 2, speed: 5 * 1024 ** 2 };
    expect(remoteState({ ...box, ...busy })).toMatch(/5\.00.MiB\/s.* 198\.51\.100\.7/);
    expect(remoteState({ ...box, ...busy, addresses: ["192.0.2.1", "192.0.2.2"] })).toContain("192.0.2.1, 192.0.2.2");
    expect(remoteState({ ...box, ...busy, addresses: [] })).toContain("MiB/s");
    // A paused film.
    expect(remoteState({ ...box, transfers: 1 })).toContain("not sending");
    expect(remoteState({ ...box, transfers: 1 })).not.toContain("/s");
  });

  test("when it was here last, and how much it got", () => {
    const html = show();
    expect(html).toContain("2026-12-29 02:05Z");
    expect(html).toContain("198.51.100.7");
    for (const amount of [/3\.00.GiB/, /40\.0.GiB/, /80\.0.GiB/]) expect(html).toMatch(amount);
    const never = show({ lastUsedAt: null, addresses: [] });
    expect(never).not.toContain("Z<");
    expect(never).not.toContain("198.51.100.7");
  });

  test("it is asked before access is taken away, and only its owner can", () => {
    expect(show()).toContain("Revoke access for Den");
    expect(show()).not.toContain("danger-outline");
    expect(show({}, "revoke")).toContain("danger-outline");
    const others = show({ yours: false });
    expect(others).toContain("Sam");
    expect(others).not.toContain("<button");
  });

  test("it is asked before a new secret ends the old one's use", () => {
    expect(show()).toContain("New secret for Den");
    expect(show({}, "roll")).toContain("The old secret stops working immediately");
    // An older server.
    expect(view({ remotes: [box], rolls: false })).not.toContain("New secret");
  });

  test("the first step is a token, and its name is all there is to say", () => {
    expect(view({})).toContain("Create token");
    expect(view({})).not.toContain("s-remote-name");
    const naming = view({ initialNaming: true, nothing: true, space: "Family" });
    expect(naming).toContain('id="s-remote-name"');
    expect(naming.match(/<input/g)).toHaveLength(1);
    expect(naming).toContain("Nothing is shared yet");
    expect(naming).toContain("Family");
  });

  test("nothing is there where nobody signs in", () => {
    expect(view({ creates: false })).toBe("");
  });
});

describe("copies of what plays from other servers", () => {
  const COPIES: MediaCacheSettings = { ...NO_COPIES, enabled: true };
  const kept = (patch: Partial<MediaCacheStatus> = {}): MediaCacheStatus => ({ folder: "/data/media-cache-1", files: 0, downloading: 0, size: 0, problem: null, ...patch });
  const render = (value: MediaCacheSettings, saved: MediaCacheSettings, s: MediaCacheStatus | null) =>
    renderToStaticMarkup(<MediaCacheView value={value} saved={saved} status={s} onChange={() => {}} />);

  test("asks for a limit and a folder once it is on", () => {
    expect(render(NO_COPIES, NO_COPIES, null)).not.toContain("s-cache-size");
    const html = render(COPIES, NO_COPIES, kept({ folder: null }));
    expect(html).toMatch(/id="s-cache-size"[^>]*value="50"/);
    expect(html).toContain("s-cache-folder");
    // Not saved yet, so nothing to say about it.
    expect(html).not.toContain("No copies yet");
    expect(render({ ...COPIES, maxSize: 0 }, NO_COPIES, null)).toMatch(/id="s-cache-size"[^>]*placeholder="No limit"[^>]*value=""/);
    expect(trimMedia({ ...OFF, cache: { ...COPIES, folder: " /films " } }).cache.folder).toBe("/films");
  });

  test("warns before a change that deletes the copies", () => {
    const some = kept({ files: 1, size: 5 });
    expect(render(COPIES, COPIES, some)).not.toContain("Saving this change deletes");
    expect(render({ ...COPIES, maxSize: 9 * GIB }, COPIES, some)).not.toContain("Saving this change deletes");
    expect(render(NO_COPIES, COPIES, some)).toContain("Saving this change deletes");
    expect(render({ ...COPIES, folder: "/films" }, COPIES, some)).toContain("Saving this change deletes");
    expect(render(NO_COPIES, COPIES, kept())).not.toContain("Saving this change deletes");
  });

  test("says what is kept, and what can't be", () => {
    expect(cacheLines(kept()).map((l) => l.text)).toEqual(["No copies yet. apitorrent saves a copy when a film or song from another server plays."]);
    const lines = cacheLines(kept({ files: 2, downloading: 1, size: 3 * GIB, problem: "the disk is full" }));
    expect(lines.map((l) => l.problem)).toEqual([false, false, true]);
    expect(lines[0]!.text).toContain("2 files are ready");
    expect(lines[2]!.text).toContain("the disk is full");
    // It can't even begin.
    expect(cacheLines(kept({ folder: null, problem: "no such folder" }))).toHaveLength(1);
  });
});
