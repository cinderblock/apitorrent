import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { FollowedClient } from "../api/generated/FollowedClient";
import { FollowedClientsView, arrivalWords } from "./FollowedClients";

const deluge: FollowedClient = {
  id: 1,
  client: "deluge",
  configDir: "/home/me/.config/deluge",
  takeOver: false,
  since: 0,
  imported: 2,
  lastImport: 1000,
  lastChecked: null,
  problem: null,
  waiting: [],
  warnings: [],
};

const view = (followed: readonly FollowedClient[]) =>
  renderToStaticMarkup(<FollowedClientsView followed={followed} error={null} onTakeOver={() => {}} onStop={() => {}} />);

test("nothing is shown when no client is followed", () => {
  expect(view([])).toBe("");
});

test("a followed client says what came in and what waits", () => {
  const html = view([{ ...deluge, waiting: [{ name: "a", reason: "no such folder" }], problem: "can't read it" }]);
  expect(html).toContain("2 torrents imported.");
  expect(html).toContain("Not checked yet.");
  expect(html).toContain("no such folder");
  expect(html).toContain("can&#x27;t read it");
  expect(html).toMatch(/aria-checked="true"[^>]*>Wait here, paused/);
});

test("taking over says when the client has to be closed", () => {
  expect(arrivalWords("µTorrent", true, true)).toContain("until µTorrent is closed");
  expect(arrivalWords("Deluge", true, false)).toContain("stopped in Deluge");
  expect(arrivalWords("Deluge", false, false)).toContain("Nothing changes in Deluge");
});
