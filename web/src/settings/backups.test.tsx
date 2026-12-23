import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { Backups } from "../api/generated/Backups";
import type { RestorePreview } from "../api/generated/RestorePreview";
import type { RestoreStatus } from "../api/generated/RestoreStatus";
import { BackupList } from "./BackupsCard";
import { backupProblem } from "./backupSettings";
import { mappingsOf, settingsSections, unchecked } from "./backups";
import { pauseAgain, RestoreResult, RestoreView } from "./RestoreBackup";

const noop = () => {};

const folder = (from: string, to = from, exists = true) => ({ from, to, exists, torrents: 3 });

describe("folders at another place", () => {
  const folders = [folder("/old/tv"), folder("/old/films", "/new/films")];

  test("only those that differ from the backup are sent", () => {
    expect(mappingsOf(folders, {})).toEqual([{ from: "/old/films", to: "/new/films" }]);
    expect(mappingsOf(folders, { "/old/tv": " /new/tv ", "/old/films": "/old/films" })).toEqual([{ from: "/old/tv", to: "/new/tv" }]);
    expect(mappingsOf(folders, { "/old/films": "" })).toEqual([]);
  });

  test("a new place has to be looked at first", () => {
    expect(unchecked(folders, {})).toBe(false);
    expect(unchecked(folders, { "/old/films": "/new/films " })).toBe(false);
    expect(unchecked(folders, { "/old/tv": "/x" })).toBe(true);
    // An empty box goes back to the backup's own place.
    expect(unchecked(folders, { "/old/tv": "" })).toBe(false);
    expect(unchecked(folders, { "/old/films": "" })).toBe(true);
  });
});

test("changed settings are named by their section", () => {
  expect(settingsSections(["trash", "uploadRate", "downloadRate"])).toEqual(["Transfers", "Files"]);
  expect(settingsSections(["fromTheFuture", "library"])).toEqual(["Library", "fromTheFuture"]);
});

test("the settings' checks", () => {
  const b = { everyDays: 1, keep: 5, folder: "" };
  expect(backupProblem(b)).toBeNull();
  expect(backupProblem({ ...b, folder: "/mnt/backups" })).toBeNull();
  expect(backupProblem({ ...b, keep: 0 })).toContain("at least one");
  expect(backupProblem({ ...b, folder: "backups" })).toContain("full path");
});

describe("the backups on the server", () => {
  const file = { name: "apitorrent-backup-20261220T081530Z.zip", createdAt: 0, bytes: 2048, automatic: false };
  const now: Backups = { folder: "/data/backups", files: [file, { ...file, name: "apitorrent-auto-backup-20261220T081530Z.zip", automatic: true }], making: false, error: null, restore: null };
  const render = (n: Backups | null, busy = false, folderChanged = false) =>
    renderToStaticMarkup(
      <BackupList now={n} busy={busy} folderChanged={folderChanged} onMake={noop} onRestoreFile={noop} onRestorePicked={noop} onRestore={noop} onSave={noop} onDelete={noop} />,
    );

  test("each can be downloaded, restored, and deleted after asking", () => {
    const html = render(now);
    expect(html).toContain(`/api/v1/backups/${file.name}" download="${file.name}"`);
    expect(html.match(/Restore…/g)).toHaveLength(2);
    expect(html).toContain("2.00 KiB, automatic");
    expect(html).toContain("Delete…");
    expect(html).not.toContain("Delete this backup");
  });

  test("a new folder has to be saved before a backup goes there", () => {
    expect(render(now)).not.toContain("new folder");
    const html = render(now, false, true);
    expect(html).toContain("Save your changes first to back up to the new folder.");
    expect(html).toMatch(/disabled="">Back up now</);
  });

  test("says when there are none, when one is being made, and what went wrong", () => {
    expect(render({ ...now, files: [] })).toContain("There are no backups yet.");
    const making = render({ ...now, files: [], making: true }, true);
    expect(making).toContain("Making a backup…");
    expect(making).not.toContain("There are no backups yet.");
    expect(render({ ...now, files: [], error: "the disk is full" })).toContain("the disk is full");
  });
});

describe("what restoring would do", () => {
  const preview: RestorePreview = {
    token: "t",
    createdAt: 0,
    version: "0.9.0",
    torrents: 12,
    toAdd: 9,
    here: 2,
    skipped: [{ name: "Broken", reason: "its magnet link in the backup is broken" }],
    skippedTotal: 1,
    withoutFiles: 3,
    spaces: [
      { slug: "tv", name: "TV", exists: false, differs: false, toAdd: 4 },
      { slug: "films", name: "Films", exists: true, differs: true, toAdd: 5 },
    ],
    folders: [folder("/srv/gone", "/srv/gone", false)],
    settings: ["uploadRate"],
    networks: [],
  };
  const render = (p: RestorePreview, unsaved = false) =>
    renderToStaticMarkup(<RestoreView preview={p} busy={false} unsaved={unsaved} onLook={noop} onRestore={noop} onCancel={noop} />);

  test("says it all before anything happens", () => {
    const html = render(preview);
    for (const said of [
      "Restoring never removes torrents or spaces, and never changes your downloaded files. Server settings and existing spaces&#x27; settings are replaced only if you choose that below.",
      "Add 9 torrents",
      "The backup has 12 torrents. 2 are already on this server and stay as they are.",
      "Creates the space TV.",
      "3 torrents will be added paused because",
      "This folder doesn&#x27;t exist.",
      "1 torrent can&#x27;t be added",
      "Broken: its magnet link in the backup is broken",
      "Settings in Transfers will be replaced.",
      "settings of the space Films will be replaced. Network interface settings won’t be replaced.",
    ]) {
      expect(html).toContain(said);
    }
    // Torrents are chosen, and settings only by hand.
    expect(html.match(/checked=""/g)).toHaveLength(1);
    expect(html).toMatch(/<button type="button" class="primary">Restore</);
  });

  test("torrents are added paused where they could use another network interface", () => {
    const html = render({ ...preview, networks: ["wg0", "wg1"] });
    expect(html).toContain("torrents were limited to wg0 and wg1. On this server, they can use any network interface.");
    expect(html.match(/checked=""/g)).toHaveLength(2);
    expect(render(preview)).not.toContain("any network interface");
  });

  test("a restore that would add nothing can't be started, and says why", () => {
    const html = render({ ...preview, toAdd: 0, spaces: [], settings: [] });
    expect(html).toMatch(/<details class="s-restore-skipped" open="">/);
    expect(html).toMatch(/<button type="button" class="primary" disabled="">Restore</);
  });

  test("a look that brings in torrents kept to a VPN ticks “paused” again", () => {
    expect(pauseAgain("", [])).toBe(false);
    expect(pauseAgain("", ["wg0"])).toBe(true);
    expect(pauseAgain("wg0", ["wg0"])).toBe(false);
    expect(pauseAgain("wg0", ["wg0", "wg1"])).toBe(true);
  });

  test("with no torrents to add yet, the folders can still be changed", () => {
    const html = render({ ...preview, toAdd: 0, spaces: [], withoutFiles: 0 });
    expect(html).toContain("No torrents to add from these folders");
    expect(html).toContain("/srv/gone");
    expect(html).not.toContain("Add all torrents paused");
  });

  test("a restore that only creates spaces says so", () => {
    const html = render({ ...preview, toAdd: 0, settings: [], spaces: preview.spaces.slice(0, 1) });
    expect(html).toContain("Add 1 space");
    expect(html).not.toContain("No torrents to add");
    expect(html).toMatch(/<button type="button" class="primary">Restore</);
  });

  test("there is nothing to restore when all of it is here", () => {
    const html = render({ ...preview, toAdd: 0, here: 12, withoutFiles: 0, skipped: [], skippedTotal: 0, spaces: [], folders: [], settings: [] });
    expect(html).toContain("No torrents to add");
    expect(html).toContain("They already match.");
    expect(html).toMatch(/<button type="button" class="primary" disabled="">Restore</);
  });

  test("how it went", () => {
    const st: RestoreStatus = {
      running: true,
      done: 3,
      total: 9,
      added: 3,
      withoutFiles: 0,
      skipped: [],
      skippedTotal: 0,
      settingsRestored: false,
      error: null,
    };
    const say = (s: RestoreStatus) => renderToStaticMarkup(<RestoreResult status={s} />);
    expect(say(st)).toContain("3 of 9 torrents done");
    const done = say({ ...st, running: false, added: 8, withoutFiles: 2, skippedTotal: 1, skipped: preview.skipped, settingsRestored: true });
    for (const said of ["The backup was restored", "Added 8 torrents.", "2 torrents are paused", "1 torrent wasn&#x27;t added", "The settings were replaced with the ones in the backup."]) {
      expect(done).toContain(said);
    }
    // Only settings: no "Added 0 torrents."
    const settingsOnly = say({ ...st, running: false, added: 0, settingsRestored: true });
    expect(settingsOnly).not.toContain("Added 0");
    expect(settingsOnly).toContain("The settings were replaced");
    const stopped = say({ ...st, running: false, error: "the disk is full" });
    expect(stopped).toContain("The restore didn&#x27;t finish");
    expect(stopped).toContain("the disk is full");
  });
});
