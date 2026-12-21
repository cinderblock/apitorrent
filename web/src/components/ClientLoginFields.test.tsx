import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { ClientKind } from "../api/generated/ClientKind";
import type { ClientReach } from "../api/generated/ClientReach";
import { ClientLoginFields, NO_LOGIN, loginOf } from "./ClientLoginFields";

const render = (client: ClientKind, reach: ClientReach) =>
  renderToStaticMarkup(<ClientLoginFields client={client} reach={reach} draft={NO_LOGIN} setDraft={() => {}} />);

describe("another client's login", () => {
  test("is asked for only when it is in the way", () => {
    expect(render("qbittorrent", { state: "ready" })).toBe("");
    expect(render("qbittorrent", { state: "notRunning" })).toBe("");
    const html = render("qbittorrent", { state: "needsLogin" });
    expect(html).toContain("Web UI password");
    expect(html).toContain('type="password"');
    const transmission = render("transmission", { state: "needsLogin" });
    expect(transmission).toContain("through its remote access, which asks for a login.");
    expect(transmission).toContain("Remote access password");
  });

  test("comes with the reason when the client can't be asked", () => {
    const reach = { state: "unreachable", message: "its Web UI is off" } as const;
    expect(render("qbittorrent", reach)).toContain("its Web UI is off.");
    // Deluge has no login to give: apitorrent uses the one in its config directory.
    const deluge = render("deluge", reach);
    expect(deluge).toContain("its Web UI is off.");
    expect(deluge).not.toContain("<input");
  });

  test("is sent as typed, or not at all", () => {
    expect(loginOf(NO_LOGIN)).toBeNull();
    expect(loginOf({ url: " ", username: "me", password: " s " })).toEqual({ url: null, username: "me", password: " s " });
    expect(loginOf({ url: " http://nas:8080 ", username: "", password: "" })).toEqual({ url: "http://nas:8080", username: "", password: "" });
  });
});
