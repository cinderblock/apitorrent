import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { I2pSettings } from "../api/generated/I2pSettings";
import type { I2pState } from "../api/generated/I2pState";
import type { I2pStatus } from "../api/generated/I2pStatus";
import { NetworkEditor } from "../components/NetworkEditor";
import { advancedFrom, advancedOptions, countCustomizedAdvanced, DEFAULT_ADVANCED } from "../components/addTorrentModel";
import { unusedTracker } from "../components/torrentNetwork";
import { I2pCard } from "./I2pCard";
import { i2pOverall, i2pProblem, i2pWait, isLocalHost } from "./i2p";

const ON: I2pSettings = { enabled: true, host: "127.0.0.1", port: 7656, way: { via: "asTorrents" }, tunnelLength: 3, tunnelCount: 3 };
const UP: I2pState = { state: "up", address: "a.b32.i2p" };
const PROBLEM: I2pState = { state: "problem", detail: "nothing answers at 127.0.0.1:7656" };
const UNUSED: I2pState = { state: "unused" };
const status = (alone: I2pState, mixed: I2pState = UNUSED): I2pStatus => ({ alone, mixed });
const noop = () => {};

describe("the I2P router", () => {
  test("its settings are checked like the server does", () => {
    expect(i2pProblem(ON)).toBeNull();
    expect(i2pProblem({ ...ON, enabled: false, host: "" })).toBeNull();
    expect(i2pProblem({ ...ON, host: " " })).toContain("host");
    for (const enabled of [true, false]) expect(i2pProblem({ ...ON, enabled, port: 0 })).toContain("port");
    expect(i2pProblem({ ...ON, tunnelLength: 8 })).toContain("from 1 to 7");
    expect(i2pProblem({ ...ON, tunnelCount: 0 })).toContain("from 1 to 16");
  });

  test("one on another machine comes with a warning", () => {
    expect(["localhost", "127.0.0.1", "127.3.2.1", "::1", "[::1]", ""].filter((h) => !isLocalHost(h))).toEqual([]);
    expect(["10.0.0.2", "router.lan", "127.0.0.1.example.com"].filter(isLocalHost)).toEqual([]);
    const card = (s: I2pSettings) => renderToStaticMarkup(<I2pCard value={s} saved={s} interfaces={[]} onChange={noop} />);
    expect(card(ON)).not.toContain("encrypted");
    expect(card(ON)).not.toContain("Same as torrents");
    expect(card({ ...ON, host: "10.0.0.2" })).toContain("encrypted");
    expect(card({ ...ON, host: "10.0.0.2" })).toContain("Same as torrents");
    // Off, there is only the switch.
    expect(card({ ...ON, enabled: false })).not.toContain("Tunnel length");
  });

  test("a torrent says why it waits, by the address it uses", () => {
    expect(i2pWait("internet", status(PROBLEM, PROBLEM))).toBeNull();
    expect(i2pWait("i2p", status(UP, PROBLEM))).toBeNull();
    expect(i2pWait("both", status(UP, PROBLEM))).toContain("nothing answers");
    expect(i2pWait("i2p", status({ state: "connecting" }))).toContain("few minutes");
    expect(i2pWait("i2p", status({ state: "off" }))).toContain("Settings");
  });

  test("the status bar shows whichever address does worst", () => {
    expect(i2pOverall(status({ state: "off" }, { state: "off" }))).toBeNull();
    expect(i2pOverall(status(UNUSED))).toBeNull();
    expect(i2pOverall(status(UP))).toBe(UP);
    expect(i2pOverall(status(UP, PROBLEM))).toBe(PROBLEM);
  });
});

describe("a torrent's networks", () => {
  test("are only sent when chosen, and read back", () => {
    expect(advancedOptions(DEFAULT_ADVANCED)).not.toHaveProperty("network");
    const chosen = { ...DEFAULT_ADVANCED, network: "i2p" as const };
    expect(advancedOptions(chosen).network).toBe("i2p");
    expect(advancedFrom(advancedOptions(chosen))).toEqual(chosen);
    expect(countCustomizedAdvanced(chosen)).toBe(1);
  });

  test("can be changed by those who may", () => {
    const editor = (readOnly: boolean) => renderToStaticMarkup(<NetworkEditor id="a" network="i2p" readOnly={readOnly} refetch={noop} />);
    expect(editor(false)).toContain("I2P only");
    expect(editor(false)).toContain("Change");
    expect(editor(true)).not.toContain("<button");
  });

  test("say why a tracker isn't used", () => {
    const i2p = "http://tracker2.postman.i2p/announce.php";
    const webSocket = "wss://tracker.example";
    expect(unusedTracker("i2p", webSocket, false)).toContain("only on I2P");
    expect(unusedTracker("internet", i2p, false)).toContain("the torrent isn't");
    expect(unusedTracker("internet", webSocket, false)).toContain("WebTorrent is off");
    expect(unusedTracker("both", webSocket, true)).toContain("SSL torrents");
  });
});
