import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { MediaServer } from "../api/generated/MediaServer";
import type { MediaSettings } from "../api/generated/MediaSettings";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { TvStatus } from "../api/generated/TvStatus";
import { mediaProblem, sharesOf, trimMedia, tvLines, withShares } from "./media";
import { MediaServersView, MediaView } from "./MediaCards";

const OFF: MediaSettings = { shared: [], tvs: { enabled: false, interface: "", port: 8743, name: "" } };
const ON: MediaSettings = { shared: [{ space: 1, label: "films" }], tvs: { enabled: true, interface: "eth0", port: 8743, name: "Attic" } };
const status = (patch: Partial<TvStatus> = {}): TvStatus => ({ state: "on", address: "192.0.2.7:8743", public: false, problem: null, playing: 0, ...patch });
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

describe("the media server for TVs", () => {
  const render = (value: MediaSettings, s: TvStatus | null, interfaces: NetworkInterface[] = []) =>
    renderToStaticMarkup(
      <MediaView value={value} saved={value} spaces={[{ id: 1, name: "Home" }]} interfaces={interfaces} status={s} others={false} error={null} onChange={() => {}} />,
    );

  test("asks nothing more until it is on, and then says who can see it", () => {
    expect(render(OFF, status({ state: "off", address: null }))).not.toContain("DLNA has no sign-in");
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

  test("needs an interface only while it is on, and has a port either way", () => {
    expect(mediaProblem(OFF)).toBeNull();
    expect(mediaProblem(ON)).toBeNull();
    expect(mediaProblem({ ...ON, tvs: { ...ON.tvs, interface: " " } })).not.toBeNull();
    expect(mediaProblem({ ...ON, tvs: { ...ON.tvs, port: 0 } })).toBeNull();
    expect(trimMedia({ ...OFF, tvs: { ...OFF.tvs, port: 0, name: " Attic " } }).tvs).toEqual({ ...OFF.tvs, name: "Attic" });
  });

  test("says how it is doing", () => {
    expect(tvLines(status({ state: "off" }), "eth0")).toEqual([]);
    expect(tvLines(status(), "eth0").map((l) => l.problem)).toEqual([false]);
    expect(tvLines(status({ playing: 2, public: true }), "eth0").map((l) => l.problem)).toEqual([false, false, true]);
    expect(tvLines(status({ state: "noNetwork" }), "eth0")[0]!.text).toContain("eth0");
    expect(tvLines(status({ state: "failed", problem: "port 8743 is taken" }), "eth0")[0]!.text).toContain("port 8743 is taken");
  });
});

describe("media from other servers", () => {
  const server: MediaServer = { id: "a1", name: "Seedbox", url: "https://seedbox.example.org/", pairingCode: null, problem: null };
  const none = async () => {};

  test("lists them, with what is wrong", () => {
    const html = renderToStaticMarkup(<MediaServersView servers={[server, { ...server, id: "a2", name: "Other", problem: "it doesn't answer" }]} tvsOn onAdd={none} onRemove={none} />);
    expect(html).toContain("https://seedbox.example.org/");
    expect(html).toContain("Remove Seedbox");
    expect(html).toContain("it doesn&#x27;t answer");
    expect(html).not.toContain("s-ms-token");
    expect(html).not.toContain("above is off");
    expect(renderToStaticMarkup(<MediaServersView servers={[server]} tvsOn={false} onAdd={none} onRemove={none} />)).toContain("above is off");
  });

  test("the token is typed out of sight", () => {
    const html = renderToStaticMarkup(<MediaServersView servers={[]} tvsOn onAdd={none} onRemove={none} initialAdding />);
    expect(html).toMatch(/<input[^>]*id="s-ms-token"[^>]*type="password"/);
  });
});
