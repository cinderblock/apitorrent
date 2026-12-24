import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { Backups } from "../api/generated/Backups";
import type { RestorePreview } from "../api/generated/RestorePreview";
import type { RestoreStatus } from "../api/generated/RestoreStatus";
import { BackupList } from "./BackupsCard";
import { backupProblem } from "./backupSettings";
import { mappingsOf, settingsSections, unchecked } from "./backups";
import { MakeBackup } from "./MakeBackup";
import { pauseAgain, RestoreResult, RestoreView, UnlockView } from "./RestoreBackup";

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
  const b = { everyDays: 1, keep: 5, folder: "", encrypt: false, passphraseSet: false, includeTrash: false, includeSignInLog: false };
  expect(backupProblem(b)).toBeNull();
  expect(backupProblem({ ...b, folder: "/mnt/backups" })).toBeNull();
  expect(backupProblem({ ...b, keep: 0 })).toContain("at least one");
  expect(backupProblem({ ...b, folder: "backups" })).toContain("full path");
  // Encrypting needs a passphrase: one that is saved, or a new one.
  expect(backupProblem({ ...b, encrypt: true })).toContain("Enter a passphrase");
  expect(backupProblem({ ...b, encrypt: true, passphraseSet: true })).toBeNull();
  expect(backupProblem({ ...b, encrypt: true, passphraseSet: true, passphrase: "" })).toContain("Enter a passphrase");
  expect(backupProblem({ ...b, encrypt: true, passphrase: "1234567" })).toContain("at least 8 characters");
  expect(backupProblem({ ...b, encrypt: true, passphrase: "12345678" })).toBeNull();
});

describe("the backups on the server", () => {
  const file = { name: "apitorrent-backup-20261220T081530Z.zip", createdAt: 0, bytes: 2048, automatic: false, encrypted: false, withoutSecrets: false };
  const now: Backups = { folder: "/data/backups", files: [file, { ...file, name: "apitorrent-auto-backup-20261220T081530Z.zip", automatic: true }], making: false, error: null, restore: null };
  const render = (n: Backups | null, busy = false, folderChanged = false, encryptionChanged = false) =>
    renderToStaticMarkup(
      <BackupList now={n} busy={busy} folderChanged={folderChanged} encryptionChanged={encryptionChanged} encrypt={false} passphraseSet={false} includeTrash={false} includeSignInLog={false} onMake={noop} onRestoreFile={noop} onRestorePicked={noop} onRestore={noop} onSave={noop} onDelete={noop} />,
    );

  test("each can be downloaded, restored, and deleted after asking", () => {
    const html = render(now);
    expect(html).toContain(`/api/v1/backups/${file.name}" download="${file.name}"`);
    expect(html.match(/Restore…/g)).toHaveLength(2);
    expect(html).toContain("2.00 KiB · automatic<");
    expect(html).toContain("Delete…");
    expect(html).not.toContain("Delete this backup");
  });

  test("says which are encrypted, and which lack passwords", () => {
    const html = render({ ...now, files: [{ ...file, name: `${file.name}.age`, encrypted: true, withoutSecrets: true }] });
    expect(html).toContain("2.00 KiB · encrypted · without passwords and tracker passkeys<");
  });

  test("a backup made by hand starts out like the automatic ones, and needs a passphrase to be encrypted", () => {
    const make = (encrypt: boolean, passphraseSet: boolean, more = false) =>
      renderToStaticMarkup(<MakeBackup encrypt={encrypt} passphraseSet={passphraseSet} includeTrash={more} includeSignInLog={more} busy={false} onMake={noop} onCancel={noop} />);
    expect(make(false, false)).toMatch(/class="primary">Back up</);
    expect(make(false, false)).not.toContain("s-make-passphrase");
    expect(make(true, false)).toMatch(/class="primary" disabled="">Back up</);
    const saved = make(true, true);
    expect(saved).toMatch(/class="primary">Back up</);
    expect(saved).toContain("Leave blank to use the saved passphrase");
    expect(make(false, false)).not.toContain('checked=""');
    expect(make(false, false, true).match(/checked=""/g)).toHaveLength(2);
  });

  test("a new folder has to be saved before a backup goes there", () => {
    expect(render(now)).not.toContain("new folder");
    const html = render(now, false, true);
    expect(html).toContain("Save your changes first to back up to the new folder.");
    expect(html).toMatch(/disabled="" aria-expanded="false">Back up now…</);
    const encryption = render(now, false, false, true);
    expect(encryption).toContain("so that the backup uses the new encryption settings");
    expect(encryption).toMatch(/disabled="" aria-expanded="false">Back up now…</);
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
    withoutSecrets: false,
    withoutPasskeys: 0,
    rules: [],
    users: [],
    plugins: [],
    more: [],
  };
  const render = (p: RestorePreview, unsaved = false) =>
    renderToStaticMarkup(<RestoreView preview={p} busy={false} unsaved={unsaved} onLook={noop} onRestore={noop} onCancel={noop} />);

  test("says it all before anything happens", () => {
    const html = render(preview);
    for (const said of [
      "Restoring never removes anything, and never changes your downloaded files. Server settings, space settings, and plugin settings are replaced only if you tick them below.",
      "Add 9 torrents",
      "The backup has 12 torrents. 2 are already on this server and stay as they are.",
      "Creates the space TV.",
      "3 torrents will be added paused because",
      "This folder doesn&#x27;t exist.",
      "1 torrent can&#x27;t be added",
      "<bdi>Broken</bdi>: its magnet link in the backup is broken",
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

  test("rules, users, and plugin settings are choices of their own", () => {
    const user = { displayName: "", serverAdmin: false, disabled: false, here: false, problem: null };
    const plugin = { version: "1.2.0", installed: true, settings: true, code: true, data: false };
    const full = {
      ...preview,
      rules: [
        { name: "Films", space: "films", here: false, problem: null },
        { name: "Old", space: "tv", here: true, problem: null },
        { name: "Odd", space: "tv", here: false, problem: "its folder is outside the space" },
      ],
      users: [
        { ...user, name: "ana", serverAdmin: true },
        { ...user, name: "bo", disabled: true },
        { ...user, name: "cy", here: true },
      ],
      plugins: [
        { ...plugin, id: "rss", name: "RSS" },
        { ...plugin, id: "x", name: "Extra", installed: false },
      ],
    };
    const html = render(full);
    for (const said of [
      "Add 1 automation rule, turned off",
      "1 automation rule can&#x27;t be added",
      "<bdi>Odd</bdi>: its folder is outside the space",
      "Add 2 users",
      "ana (server admin) and bo (disabled). They can sign in right away with their existing passwords.",
      "1 is already on this server and stays as it is.",
      "Replace the settings of 1 plugin",
      "Install 1 plugin",
      "Extra 1.2.0. New plugins come with their settings and data, and don&#x27;t run until you approve them.",
    ]) {
      expect(html).toContain(said);
    }
    // Torrents, rules, and new plugins, which start nothing. Users and settings only by hand.
    expect(html.match(/checked=""/g)).toHaveLength(3);
    // Rules alone are enough, and bring the spaces they are in.
    const alone = render({ ...full, toAdd: 0, folders: [], settings: [], spaces: preview.spaces.slice(0, 1) });
    expect(alone).toContain("Creates the space TV.");
    expect(alone).toMatch(/<button type="button" class="primary">Restore</);
    expect(render(preview)).not.toContain("automation rule");
  });

  test("everything else is there too, and what lets people in only by hand", () => {
    const html = render({
      ...preview,
      more: [
        { part: "downloads", kind: "downloads", total: 5, toAdd: 3 },
        { part: "services", kind: "usenetServers", total: 1, toAdd: 1 },
        { part: "services", kind: "channels", total: 2, toAdd: 2 },
        { part: "extras", kind: "savedFilters", total: 4, toAdd: 0 },
        { part: "access", kind: "apiTokens", total: 2, toAdd: 2 },
        { part: "signInLog", kind: "signInLog", total: 9, toAdd: 9 },
      ],
    });
    for (const said of [
      "Add 3 downloads",
      "2 items are already here, have expired, or can&#x27;t be used on this server.",
      "Adds 1 Usenet server and 2 channels.",
      "No saved filters, library folders, or history to add",
      "Adds 2 API tokens.",
      "Add 9 entries to the sign-in log",
    ]) {
      expect(html).toContain(said);
    }
    // Torrents, downloads, and services.
    expect(html.match(/checked=""/g)).toHaveLength(3);
    expect(html).not.toContain("trash list");
  });

  test("a backup without passkeys says which torrents wait for theirs", () => {
    const html = render({ ...preview, withoutSecrets: true, withoutPasskeys: 2 });
    expect(html).toContain("This backup was made without passwords and tracker passkeys");
    expect(html).toContain("2 torrents will be added paused because their tracker passkeys aren&#x27;t in the backup.");
  });

  test("an encrypted one asks for its passphrase", () => {
    const html = renderToStaticMarkup(<UnlockView busy={false} onUnlock={noop} onCancel={noop} error="that isn't it" />);
    expect(html).toContain("This backup is encrypted");
    expect(html).toContain('type="password"');
    expect(html).toMatch(/class="primary" disabled="">Open backup</);
    expect(html).toContain("that isn&#x27;t it");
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
      withoutPasskeys: 0,
      rulesAdded: 0,
      usersAdded: 0,
      pluginsRestored: 0,
      pluginsInstalled: 0,
      more: [],
      problems: [],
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
    const others = say({ ...st, running: false, added: 0, rulesAdded: 2, usersAdded: 1, pluginsRestored: 1, pluginsInstalled: 2, more: [{ kind: "downloads", added: 3 }, { kind: "channels", added: 0 }], withoutPasskeys: 1, problems: [{ name: "Odd", reason: "no such space" }] });
    for (const said of ["Added 2 automation rules, turned off.", "Added 1 user.", "Installed 2 plugins.", "Restored the settings or data of 1 plugin.", "Also restored: 3 downloads.", "1 torrent is paused because its tracker passkey", "1 item needs your attention", "<bdi>Odd</bdi>: no such space"]) {
      expect(others).toContain(said);
    }
    expect(others).not.toContain("Added 0");
    const stopped = say({ ...st, running: false, error: "the disk is full" });
    expect(stopped).toContain("The restore didn&#x27;t finish");
    expect(stopped).toContain("the disk is full");
  });
});
