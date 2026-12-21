import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { ApiRequestError } from "../api/client";
import type { WebNetwork } from "../api/generated/WebNetwork";
import { KeepNetworkView, outcomeOf } from "./KeepNetworkPage";
import { WebNetworkView, sameChoice } from "./WebNetworkCard";

const web: WebNetwork = {
  https: true,
  port: 8742,
  thisMachineOnly: false,
  interfaces: null,
  started: ["127.0.0.1:8742"],
  listening: ["127.0.0.1:8742"],
  problems: [],
  trial: null,
};
const interfaces = [
  { name: "eth0", up: true, addresses: ["10.1.1.5"] },
  { name: "wg0", up: true, addresses: ["10.2.0.2"] },
];

function show(patch: Partial<WebNetwork>, lost = false): string {
  return renderToStaticMarkup(
    <WebNetworkView web={{ ...web, ...patch }} interfaces={interfaces} lost={lost} busy={false} error={null} onChoose={async () => true} onUndo={() => {}} />,
  );
}

describe("the web UI's network interfaces", () => {
  test("says where it was started and where it is open", () => {
    const html = show({});
    expect(html).toContain("As the server was started");
    expect(html).toContain("Reachable at 127.0.0.1:8742");
    expect(html).not.toContain("eth0");
  });

  test("lists the interfaces, with a chosen one that isn't there", () => {
    const html = show({ interfaces: ["wg0", "tun9"] });
    expect(html).toContain("10.1.1.5");
    expect(html).toContain("tun9");
    expect(html).toContain("Not found");
  });

  test("says why plain HTTP stays on the server", () => {
    expect(show({ interfaces: [], thisMachineOnly: true })).toContain("plain HTTP");
  });

  test("a change on trial gives its links and time", () => {
    const trial = { secondsLeft: 42, links: ["https://10.2.0.2:8742/keep-network#token=abc"] };
    const html = show({ interfaces: ["wg0"], trial });
    expect(html).toContain("42 seconds");
    expect(html).toContain('href="https://10.2.0.2:8742/keep-network#token=abc"');
    expect(html).toContain(">https://10.2.0.2:8742<");
    expect(html).toContain("Undo now");
    // Once it is confirmed elsewhere, this page's address is gone.
    const gone = show({ interfaces: ["wg0"], trial }, true);
    expect(gone).toContain("no longer opens");
    expect(gone).not.toContain("Undo now");
  });

  test("the order of the choice doesn't matter", () => {
    expect(sameChoice(["a", "b"], ["b", "a"])).toBe(true);
    expect(sameChoice(["a"], ["a", "b"])).toBe(false);
    expect(sameChoice([], null)).toBe(false);
    expect(sameChoice(null, null)).toBe(true);
  });
});

describe("the page that confirms it", () => {
  test("says what happened", () => {
    expect(renderToStaticMarkup(<KeepNetworkView outcome="kept" />)).toContain("The change is kept");
    const late = outcomeOf(new ApiRequestError(409, "trial_over", "x"));
    expect(renderToStaticMarkup(<KeepNetworkView outcome={late} />)).toContain("no longer valid");
    expect(outcomeOf(new Error("offline"))).toEqual({ problem: "offline" });
  });
});
