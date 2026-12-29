// The desktop app's commands, typed. Everything here exists only inside the desktop app:
// check `isDesktop()` first. Types mirror `apps/desktop/src-tauri/src` (profiles.rs,
// mapping.rs, commands.rs).

import { Channel, convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import type { OpenedBackup } from "../api/generated/OpenedBackup";
import type { DeviceRegistration } from "../api/generated/DeviceRegistration";
import type { ThemePreference } from "../theme";

/** The capability check: true only in the desktop app's window. */
export function isDesktop(): boolean {
  return isTauri();
}

export type Trust =
  | { kind: "os" }
  | { kind: "privateCa"; caPem: string }
  | { kind: "pinned"; spkiSha256: string };

export interface PathMapping {
  /** A directory on the server, as the server writes it. */
  remote: string;
  /** Where it's reached from this machine. */
  local: string;
}

export interface LanSettings {
  listen: string;
  trustedProxies: string[];
  publicUrls: string[];
  allowInsecureLan: boolean;
  https: boolean;
}

/** The device a profile is paired as; set by the app, never by the page. */
export interface PairedDevice {
  id: string;
  name: string;
}

export interface RemoteProfile {
  mode: "remote";
  baseUrl: string;
  trust: Trust;
  mappings: PathMapping[];
  device?: PairedDevice | null;
}

export interface LocalProfile {
  mode: "local";
  dataDir: string | null;
  downloadDir: string | null;
  peerPort: number;
  lan: LanSettings | null;
}

export type Profile = { id: string; name: string } & (RemoteProfile | LocalProfile);

export type ProfileView = Profile & { hasToken: boolean };

export interface LanStatus {
  listen: string;
  error: string | null;
  setupLink: string | null;
  pairingCode: string | null;
}

export interface ConnectionView {
  profileId: string;
  local: boolean;
  lan: LanStatus | null;
}

export interface DesktopState {
  version: string;
  platform: string;
  profiles: ProfileView[];
  activeId: string | null;
  connection: ConnectionView | null;
  connectError: string | null;
  notice: string | null;
}

export interface ProbeView {
  presented: string | null;
  presentedCode: string | null;
  accepted: boolean;
  error: string | null;
}

export type MarkerCheck =
  | { result: "ok" }
  | { result: "missing" }
  | { result: "wrongRoot"; found: string }
  | { result: "unreadable"; error: string };

export interface RootCheck {
  rootId: string;
  rootPath: string;
  marker: string;
  check: MarkerCheck;
}

export interface MappingStatus {
  verified: boolean;
  checks: RootCheck[];
  problem: string | null;
}

/** A mapping to offer for one of the server's storage roots (mapping.rs `Suggestion`). */
export interface Suggestion {
  /** The root's path on the server. */
  remote: string;
  /** The best local path found: verified if one was, else the first candidate. */
  local: string | null;
  /** The root's marker reads correctly through `local`. */
  verified: boolean;
  /** The share locator `local` came from; null when the root's own path works here. */
  via: string | null;
  /** The root's share locators, as the server's admin set them. */
  locators: string[];
}

export type IncomingLink =
  | { kind: "magnet"; uri: string }
  | { kind: "torrentFile"; name: string; data: string }
  | { kind: "problem"; message: string };

export type PathAction = "openFolder" | "reveal" | "open";

export interface ApiResponse {
  status: number;
  contentType: string | null;
  body: string;
}

export type SyncEvent =
  | { event: "open" }
  | { event: "message"; data: string }
  | { event: "close"; code: number; reason: string };

/** The app's own updates (apps/desktop/src-tauri/src/app_update.rs). */
export interface AppUpdateView {
  currentVersion: string;
  latestVersion: string | null;
  available: boolean;
  notes: string | null;
  installsEnabled: boolean;
  installsDisabledReason: string | null;
  error: string | null;
}

/** A device pairing in progress (pairing.rs). The credential never reaches the page. */
export interface PairingStarted {
  pairingId: string;
  /** The code to compare in the browser (ABCD-EFGH). */
  userCode: string;
  expiresAt: number;
  intervalSecs: number;
  /** Bound to the server's pinned key. */
  bound: boolean;
  /** Approved already, by a token from the server's console: no browser step. */
  registered: boolean;
  approveUrl: string;
}

export type PairingStatus =
  | { status: "pending" }
  | { status: "approved"; deviceName: string }
  | { status: "denied" }
  | { status: "expired" };

/** A file being saved to this computer (save_queue.rs). */
export interface Save {
  id: number;
  name: string;
  /** `away`: until the app runs the server it comes from again. `retrying`: after an interruption. `stopped`: by the user. */
  state: "queued" | "away" | "saving" | "retrying" | "stopped" | "failed" | "done";
  done: number;
  /** null while the server hasn't said. */
  total: number | null;
  /** Bytes a second. */
  rate: number;
  problem: { status: number; code: string; message: string } | null;
}

/** All of them, in the order they were asked for. */
export interface SavesView {
  /** Counts up. */
  rev: number;
  /** How many are saved at once; null for all. */
  atOnce: number | null;
  /** New ones have another name until they are complete. */
  temporaryNames: boolean;
  saves: Save[];
}

/** Command errors arrive as plain strings; make them Errors. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw e instanceof Error ? e : new Error(String(e));
  }
}

export const desktop = {
  state: () => call<DesktopState>("desktop_state"),
  /**
   * `token`: undefined keeps the saved one, "" removes it. `pairing`: an approved device
   * pairing whose credential the app saves in place of a token.
   */
  saveProfile: (profile: Profile, token?: string, pairing?: string) =>
    call<ProfileView>("profile_save", { profile, token: token ?? null, pairing: pairing ?? null }),
  /**
   * Ask the server to pair this app as a device; `name` defaults to the computer's. With a
   * `registration` (a token from the server's console) it is approved at once.
   */
  pairStart: (baseUrl: string, trust: Trust, name?: string, registration?: DeviceRegistration) =>
    call<PairingStarted>("device_pair_start", { baseUrl, trust, name: name ?? null, registration: registration ?? null }),
  pairPoll: (pairingId: string) => call<PairingStatus>("device_pair_poll", { pairingId }),
  /** Open the server's approval page in the default browser. */
  pairOpen: (pairingId: string) => call<void>("device_pair_open", { pairingId }),
  pairCancel: (pairingId: string) => call<void>("device_pair_cancel", { pairingId }),
  /**
   * Open the web UI in the default browser, signed in: the server makes a fresh one-use
   * link (this device needs the `account` permission), and the browser creates a passkey.
   */
  browserSignIn: () => call<void>("browser_sign_in"),
  deleteProfile: (id: string) => call<void>("profile_delete", { id }),
  activate: (id: string) => call<void>("profile_activate", { id }),
  disconnect: () => call<void>("profile_disconnect"),
  probe: (baseUrl: string, trust?: Trust) => call<ProbeView>("trust_probe", { baseUrl, trust: trust ?? null }),
  pair: (baseUrl: string, code: string) => call<Trust>("trust_pair", { baseUrl, code }),
  request: (method: string, path: string, body: string | null, contentType: string | null) =>
    call<ApiResponse>("api_request", { method, path, body, contentType }),
  /** Open the sync socket of `space` (null: the user's default space). A large snapshot
   * comes in parts, and the files from links come too. */
  syncOpen: (channel: Channel<SyncEvent>, space: string | null) =>
    call<number>("sync_open", { channel, space, chunks: true, downloads: true }),
  syncClose: (id: number) => call<void>("sync_close", { id }),
  takeLinks: () => call<IncomingLink[]>("take_pending_links"),
  checkMappings: (mappings?: PathMapping[]) => call<MappingStatus[]>("mappings_check", { mappings: mappings ?? null }),
  suggestions: () => call<Suggestion[]>("mapping_suggestions"),
  pathAction: (action: PathAction, savePath: string, file?: string) =>
    call<void>("path_action", { action, savePath, file: file ?? null }),
  /** null when the path can be opened here, else why not. */
  pathAvailable: (savePath: string) => call<string | null>("path_available", { savePath }),
  /** The OS's folder picker; null when cancelled. Opens at `start` when it exists. */
  pickFolder: (title: string, start?: string) => call<string | null>("pick_folder", { title, start: start ?? null }),
  /**
   * Save the `.torrent` file at an API path (`…/torrents/<id>/torrent`) where the user says,
   * with the OS's own dialog. false when cancelled.
   */
  saveTorrent: (path: string, name: string) => call<boolean>("save_torrent", { path, name, ids: null }),
  /** The same for several, as a zip. */
  saveTorrents: (path: string, name: string, ids: string[]) => call<boolean>("save_torrent", { path, name, ids }),
  /** Save the backup at an API path (`…/backups/<name>`) where the user says. false when cancelled. */
  saveBackup: (path: string) => call<boolean>("save_backup", { path }),
  /**
   * Ask where to save a torrent's file, or a zip of several, at an API path
   * (`…/files/<n>/content`, `…/archive`), and put it in the app's list. false when cancelled.
   * `id` is the page's own number for it.
   */
  saveContent: (path: string, name: string, id: number) => call<boolean>("save_content", { path, name, id }),
  /** The files being saved, now and whenever something changes. */
  saves: () => call<SavesView>("saves_list"),
  onSaves: (handler: (v: SavesView) => void) => listen<SavesView>("apitorrent://saves", (e) => handler(e.payload)),
  /** Take one off the list; what there is of it is removed, unless it is whole. */
  removeSave: (id: number) => call<void>("saves_remove", { id }),
  /** Stop one, and keep what there is of it. */
  stopSave: (id: number) => call<void>("saves_stop", { id }),
  /** Go on with one that was stopped or failed. */
  retrySave: (id: number) => call<void>("saves_retry", { id }),
  /** Take the saved ones off the list. */
  clearSaves: () => call<void>("saves_clear"),
  /** Save so many at once; null for all. */
  savesAtOnce: (atOnce: number | null) => call<void>("saves_at_once", { atOnce }),
  /** Whether new ones have another name until they are complete. */
  savesTemporaryNames: (on: boolean) => call<void>("saves_temporary_names", { on }),
  /** The window's player of the file at an API path closed. */
  closeMedia: (path: string) => call<void>("media_close", { path }),
  /** Ask for the byte at `at` of what is there: null when it can be sent, else why not. */
  checkContent: (path: string, at: number) =>
    call<{ status: number; code: string; message: string } | null>("check_content", { path, at }),
  /** Save a playlist the page made. false when cancelled. */
  savePlaylist: (name: string, text: string) => call<boolean>("save_playlist", { name, text }),
  /** Save the config file of `apitorrent-dlnad` that the page made. false when cancelled. */
  saveTvConfig: (text: string) => call<boolean>("save_tv_config", { text }),
  /** Save the server's log, at an API path (`…/log/file`), where the user says. false when cancelled. */
  saveLog: (path: string) => call<boolean>("save_log", { path }),
  /**
   * Ask for a backup file with the OS's own dialog, and send it to an API path
   * (`…/backups/upload`) to be read: what restoring it would do, or that
   * it needs its passphrase first. null when cancelled.
   */
  openBackup: (path: string) => call<OpenedBackup | null>("open_backup", { path }),
  /**
   * Open an app page (a space-prefixed path such as `/torrent/<id>`) in a window of its
   * own, or bring that page's window forward if it's open already.
   */
  openWindow: (path: string) => call<void>("window_open", { path }),
  /** Update the current window's OS title bar. */
  setTitle: (title: string) => call<void>("window_title", { title }),
  /** The language of the app's own messages, dialogs, and tray menu, and of the server's answers. */
  setLanguage: (language: string) => call<void>("language_set", { language }),
  /** The window's own theme (title bar, background), kept in step with the page's. */
  setTheme: (theme: ThemePreference) => call<void>("theme_set", { theme }),
  /** The last update check (at most a day old), or a fresh one with `force`. */
  appUpdateCheck: (force = false) => call<AppUpdateView>("app_update_check", { force }),
  /** Download, verify and install the new version; the app restarts into it. */
  appUpdateInstall: () => call<void>("app_update_install"),
  /** Called when the daily check finds a new version. */
  onAppUpdate: (handler: (v: AppUpdateView) => void) =>
    listen<AppUpdateView>("apitorrent://app-update", (e) => handler(e.payload)),
  /** Called when the OS hands the app magnet links or .torrent files. */
  onLinks: (handler: () => void) => listen("apitorrent://links", handler),
};

/** Where the window's player finds a file at an API path: the app answers for the server. */
export function mediaUrl(path: string): string {
  return convertFileSrc(path, "apitorrent-media");
}

export { Channel };
