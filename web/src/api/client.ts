// The REST half of the API. Every call is same-origin: in development Vite proxies /api to
// the daemon, and in production the daemon serves this UI itself. The session cookie is
// HttpOnly and SameSite=Strict, so the browser attaches it and scripts never see it.

import { i18n } from "@lingui/core";

import type { AltSpeedsStatus } from "./generated/AltSpeedsStatus";
import type { AnnounceReport } from "./generated/AnnounceReport";
import type { ClientKind } from "./generated/ClientKind";
import type { AddPasskeyFinishRequest } from "./generated/AddPasskeyFinishRequest";
import type { AddPeersReport } from "./generated/AddPeersReport";
import type { AddPeersRequest } from "./generated/AddPeersRequest";
import type { AddSource } from "./generated/AddSource";
import type { AddTorrentRequest } from "./generated/AddTorrentRequest";
import type { AddDownloadRequest } from "./generated/AddDownloadRequest";
import type { AddDownloadResponse } from "./generated/AddDownloadResponse";
import type { DownloadLink } from "./generated/DownloadLink";
import type { FollowedClient } from "./generated/FollowedClient";
import type { FollowRequest } from "./generated/FollowRequest";
import type { UpdateFollowRequest } from "./generated/UpdateFollowRequest";
import type { DownloadLoginRequest } from "./generated/DownloadLoginRequest";
import type { DownloadPasswordRequest } from "./generated/DownloadPasswordRequest";
import type { EditDownloadRequest } from "./generated/EditDownloadRequest";
import type { InspectLinkRequest } from "./generated/InspectLinkRequest";
import type { LinkPreview } from "./generated/LinkPreview";
import type { ResumeDownloadRequest } from "./generated/ResumeDownloadRequest";
import type { SavedLogin } from "./generated/SavedLogin";
import type { SaveLoginRequest } from "./generated/SaveLoginRequest";
import type { SaveNewsServer } from "./generated/SaveNewsServer";
import type { ArchiveContents } from "./generated/ArchiveContents";
import type { Backups } from "./generated/Backups";
import type { Ban } from "./generated/Ban";
import type { BlocklistStatus } from "./generated/BlocklistStatus";
import type { WatchFolderStatus } from "./generated/WatchFolderStatus";
import type { BulkEdit } from "./generated/BulkEdit";
import type { BulkReport } from "./generated/BulkReport";
import type { TorrentSettings } from "./generated/TorrentSettings";
import type { CrossSeedAdded } from "./generated/CrossSeedAdded";
import type { CrossSeedOverview } from "./generated/CrossSeedOverview";
import type { CrossSeedState } from "./generated/CrossSeedState";
import type { DedupeStatus } from "./generated/DedupeStatus";
import type { LibraryFolder } from "./generated/LibraryFolder";
import type { LibraryStatus } from "./generated/LibraryStatus";
import type { AddMediaServerRequest } from "./generated/AddMediaServerRequest";
import type { ChangeMediaServerRequest } from "./generated/ChangeMediaServerRequest";
import type { MediaRemote } from "./generated/MediaRemote";
import type { MediaServer } from "./generated/MediaServer";
import type { MediaStatus } from "./generated/MediaStatus";
import type { LocatorCheck } from "./generated/LocatorCheck";
import type { SearchSources } from "./generated/SearchSources";
import type { SearchState } from "./generated/SearchState";
import type { SeedLimits } from "./generated/SeedLimits";
import type { TlsStatus } from "./generated/TlsStatus";
import type { PeerCountriesStatus } from "./generated/PeerCountriesStatus";
import type { SessionStats } from "./generated/SessionStats";
import type { SetArchiveFilesRequest } from "./generated/SetArchiveFilesRequest";
import type { SetArchivePasswordRequest } from "./generated/SetArchivePasswordRequest";
import type { TransferHistory } from "./generated/TransferHistory";
import type { HistoryRange } from "./generated/HistoryRange";
import type { MemoryUsage } from "./generated/MemoryUsage";
import type { NetworkOverview } from "./generated/NetworkOverview";
import type { NewsServer } from "./generated/NewsServer";
import type { NewsServerTest } from "./generated/NewsServerTest";
import type { WebNetwork } from "./generated/WebNetwork";
import type { ProgramsStatus } from "./generated/ProgramsStatus";
import type { PortCheckResponse } from "./generated/PortCheckResponse";
import type { PortCheckService } from "./generated/PortCheckService";
import type { AddTorrentResponse } from "./generated/AddTorrentResponse";
import type { ApiError } from "./generated/ApiError";
import type { ApiTokenInfo } from "./generated/ApiTokenInfo";
import type { AuthStatus } from "./generated/AuthStatus";
import type { CeremonyStart } from "./generated/CeremonyStart";
import type { CreatedLink } from "./generated/CreatedLink";
import type { CreatedToken } from "./generated/CreatedToken";
import type { CreateLinkRequest } from "./generated/CreateLinkRequest";
import type { FileLink } from "./generated/FileLink";
import type { CreateTokenRequest } from "./generated/CreateTokenRequest";
import type { CreatePackRequest } from "./generated/CreatePackRequest";
import type { CreateTorrentRequest } from "./generated/CreateTorrentRequest";
import type { PackPreview } from "./generated/PackPreview";
import type { ApproveDeviceRequest } from "./generated/ApproveDeviceRequest";
import type { DeviceInfo } from "./generated/DeviceInfo";
import type { DeviceRequestInfo } from "./generated/DeviceRequestInfo";
import type { ExportTorrentsRequest } from "./generated/ExportTorrentsRequest";
import type { FileOrder } from "./generated/FileOrder";
import type { FilePriority } from "./generated/FilePriority";
import type { MoveCompleted } from "./generated/MoveCompleted";
import type { SequentialFile } from "./generated/SequentialFile";
import type { ClientInstall } from "./generated/ClientInstall";
import type { ImportPreview } from "./generated/ImportPreview";
import type { ImportPreviewRequest } from "./generated/ImportPreviewRequest";
import type { ImportRequest } from "./generated/ImportRequest";
import type { FolderListing } from "./generated/FolderListing";
import type { ImportReport } from "./generated/ImportReport";
import type { ImportSource } from "./generated/ImportSource";
import type { Job } from "./generated/Job";
import type { QueueMove } from "./generated/QueueMove";
import type { QueuePlaceRequest } from "./generated/QueuePlaceRequest";
import type { RenamePathRequest } from "./generated/RenamePathRequest";
import type { ReplacePasskeyReport } from "./generated/ReplacePasskeyReport";
import type { ReplacePasskeyRequest } from "./generated/ReplacePasskeyRequest";
import type { TrackerPasskey } from "./generated/TrackerPasskey";
import type { Leftovers } from "./generated/Leftovers";
import type { PreviewRestoreRequest } from "./generated/PreviewRestoreRequest";
import type { MakeBackupRequest } from "./generated/MakeBackupRequest";
import type { OpenedBackup } from "./generated/OpenedBackup";
import type { UnlockBackupRequest } from "./generated/UnlockBackupRequest";
import type { RestorePreview } from "./generated/RestorePreview";
import type { RestoreRequest } from "./generated/RestoreRequest";
import type { TrashReport } from "./generated/TrashReport";
import type { TrashStatus } from "./generated/TrashStatus";
import type { SetNameRequest } from "./generated/SetNameRequest";
import type { SetNetworkRequest } from "./generated/SetNetworkRequest";
import type { Settings } from "./generated/Settings";
import type { StorageVolume } from "./generated/StorageVolume";
import type { StorageRoot } from "./generated/StorageRoot";
import type { TorrentLimits } from "./generated/TorrentLimits";
import type { PasskeyInfo } from "./generated/PasskeyInfo";
import type { PieceMapUpdate } from "./generated/PieceMapUpdate";
import type { ServerInfo } from "./generated/ServerInfo";
import type { ServerLogPage } from "./generated/ServerLogPage";
import type { SessionInfo } from "./generated/SessionInfo";
import type { SetupPasswordRequest } from "./generated/SetupPasswordRequest";
import type { SetupStartRequest } from "./generated/SetupStartRequest";
import type { TakeOverLogin } from "./generated/TakeOverLogin";
import type { TakeOverReport } from "./generated/TakeOverReport";
import type { TakeOverRequest } from "./generated/TakeOverRequest";
import type { TestNewsServer } from "./generated/TestNewsServer";
import type { CertificateFiles } from "./generated/CertificateFiles";
import type { SslStatus } from "./generated/SslStatus";
import type { TagEdit } from "./generated/TagEdit";
import type { TorrentDetail } from "./generated/TorrentDetail";
import type { TorrentNetwork } from "./generated/TorrentNetwork";
import type { TorrentPreview } from "./generated/TorrentPreview";
import type { UnwantedPolicy } from "./generated/UnwantedPolicy";
import type { UpdateSettings } from "./generated/UpdateSettings";
import type { UpdateStatus } from "./generated/UpdateStatus";
import type { ReadOnlyFolderStatus } from "./generated/ReadOnlyFolderStatus";
import type { RemovedFiles } from "../components/trash";
import { currentPrefix, serverBase } from "../spaces/prefix";
import { desktop, isDesktop } from "../desktop/bridge";
import { transport } from "./transport";
import type { ConnectMachineAnswer } from "./generated/ConnectMachineAnswer";
import type { ConnectMachineRequest } from "./generated/ConnectMachineRequest";
import type { MachineKey } from "./generated/MachineKey";
import type { Move } from "./generated/Move";
import type { MoveRequest } from "./generated/MoveRequest";
import type { RemoteMachine } from "./generated/RemoteMachine";
import type { ResumeMoveRequest } from "./generated/ResumeMoveRequest";
import type { Unpack } from "./generated/Unpack";
import type { UnpackRequest } from "./generated/UnpackRequest";

/** The API, in the page's space (`/s/<slug>/api/v1` under a space's pages). */
function base(): string {
  return `${currentPrefix()}/api/v1`;
}

export class ApiRequestError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    /** Seconds to wait before trying again, when the server says so. */
    readonly retryAfter: number | null = null,
  ) {
    super(message);
    this.name = "ApiRequestError";
  }
}

// Errors that mean "you're not (fully) signed in any more": the UI re-checks its status.
const AUTH_LOST = new Set(["unauthenticated", "second_factor_required"]);
const authLostListeners = new Set<() => void>();

/** Called when a request shows the session has ended (expired, revoked, signed out). */
export function onAuthLost(listener: () => void): () => void {
  authLostListeners.add(listener);
  return () => authLostListeners.delete(listener);
}

export function notifyAuthLost(): void {
  for (const l of authLostListeners) l();
}

export function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  return requestAt<T>(base(), method, path, body);
}

/** The API of the space at `/s/<slug>` (`null`: the page's own space). */
function baseIn(slug: string | null): string {
  return slug === null ? base() : `${serverBase()}/s/${encodeURIComponent(slug)}/api/v1`;
}

/** A request to the API of the space at `/s/<slug>` (`null`: the page's own space). */
export function requestIn<T>(slug: string | null, method: string, path: string, body?: unknown): Promise<T> {
  return requestAt<T>(baseIn(slug), method, path, body);
}

/** Where the `.torrent` file that job `id` made is downloaded from. */
export function createdTorrentPath(slug: string | null, id: number): string {
  return `${baseIn(slug)}/jobs/${id}/torrent`;
}

/** Where a torrent's `.torrent` file is downloaded from. */
export function torrentFilePath(id: string): string {
  return `${base()}/torrents/${encodeURIComponent(id)}/torrent`;
}

/** Where the content of one of a torrent's files is, or of file `number` in the archive that starts with it. */
export function fileContentPath(id: string, index: number, number: number | null = null): string {
  return `${base()}/torrents/${encodeURIComponent(id)}/files/${index}${number === null ? "" : `/archive/${number}`}/content`;
}

/** Where a torrent's finished files are, as a zip: the `files` named (`0-9,12`), or all of them. */
export function archivePath(id: string, files: string | null): string {
  return `${base()}/torrents/${encodeURIComponent(id)}/archive${files === null ? "" : `?files=${files}`}`;
}

/**
 * Ask for the byte at `at` of a file, or for the start of an archive, and throw what the server
 * says when it can't send it.
 */
export async function checkContent(path: string, at = 0): Promise<void> {
  if (isDesktop()) {
    const refused = await desktop.checkContent(path, at);
    if (refused) throw new ApiRequestError(refused.status, refused.code, refused.message);
    return;
  }
  const resp = await send(path, "GET", undefined, { range: `bytes=${at}-${at}` });
  // An archive has no ranges, and would go on.
  await resp.body?.cancel();
}

/** Where the `.torrent` files of several are asked for, as a zip. */
export function torrentsZipPath(): string {
  return `${base()}/torrents/export`;
}

async function requestAt<T>(apiBase: string, method: string, path: string, body?: unknown): Promise<T> {
  const resp = await send(`${apiBase}${path}`, method, body);
  if (resp.status === 204) return undefined as T;
  return (await resp.json()) as T;
}

/** The answer to a request that went well. */
async function send(url: string, method: string, body?: unknown, headers: Record<string, string> = {}): Promise<Response> {
  // The server words what it says in this language.
  headers = { ...headers, "accept-language": i18n.locale };
  const init: RequestInit = { method, headers, credentials: "same-origin" };
  if (body instanceof Blob) {
    init.body = body;
    init.headers = { ...headers, "content-type": "application/octet-stream" };
  } else if (body !== undefined) {
    init.body = JSON.stringify(body);
    init.headers = { ...headers, "content-type": "application/json" };
  }
  const resp = await transport.fetch(url, init);
  if (!resp.ok) {
    let err: ApiError = { code: "http_error", message: `${resp.status} ${resp.statusText}` };
    try {
      err = (await resp.json()) as ApiError;
    } catch {
      // Not a JSON error body (a proxy error page, say); keep the status line.
    }
    if (AUTH_LOST.has(err.code)) notifyAuthLost();
    const retryAfter = Number.parseInt(resp.headers.get("retry-after") ?? "", 10);
    throw new ApiRequestError(resp.status, err.code, err.message, Number.isNaN(retryAfter) ? null : retryAfter);
  }
  return resp;
}

const enc = encodeURIComponent;

const REMOVE_QUERY: Record<RemovedFiles, string> = { keep: "", trash: "?trash=true", delete: "?deleteFiles=true&trash=false" };

export const api = {
  info: () => request<ServerInfo>("GET", "/info"),
  detail: (id: string) => request<TorrentDetail>("GET", `/torrents/${enc(id)}`),
  /** Add a torrent into the page's space, or into space `slug`. */
  add: (req: AddTorrentRequest, slug: string | null = null) =>
    requestIn<AddTorrentResponse>(slug, "POST", "/torrents", req),
  /** Inspect a `.torrent` file, magnet link, or URL before adding it. */
  inspect: (source: AddSource) => request<TorrentPreview>("POST", "/torrents/inspect", { source }),
  /** See what a URL leads to: a file, a torrent, or a Usenet post. Or what an NZB file lists. */
  inspectLink: (req: InspectLinkRequest) => request<LinkPreview>("POST", "/downloads/inspect", req),
  /** Download the file a URL leads to, into the page's space, or into space `slug`. */
  addDownload: (req: AddDownloadRequest, slug: string | null = null) => requestIn<AddDownloadResponse>(slug, "POST", "/downloads", req),
  pauseDownload: (id: string) => request<void>("POST", `/downloads/${enc(id)}/pause`),
  /** Let it run in its turn, or at once by force. One that stopped tries again. */
  resumeDownload: (id: string, force: boolean) => request<void>("POST", `/downloads/${enc(id)}/resume`, { force } satisfies ResumeDownloadRequest),
  editDownload: (id: string, edit: EditDownloadRequest) => request<void>("PATCH", `/downloads/${enc(id)}`, edit),
  signInDownload: (id: string, req: DownloadLoginRequest) => request<void>("PUT", `/downloads/${enc(id)}/login`, req),
  /** Give a Usenet post the password of its archives. One that stopped for it goes on. */
  setDownloadPassword: (id: string, password: string) =>
    request<void>("PUT", `/downloads/${enc(id)}/password`, { password } satisfies DownloadPasswordRequest),
  /** Its URL, which may hold a secret. */
  downloadLink: (id: string) => request<DownloadLink>("GET", `/downloads/${enc(id)}/link`),
  removeDownload: (id: string, files: RemovedFiles) => request<void>("DELETE", `/downloads/${enc(id)}${REMOVE_QUERY[files]}`),
  /** The servers this space has credentials for, without them. */
  serverLogins: () => request<SavedLogin[]>("GET", "/server-logins"),
  saveServerLogin: (req: SaveLoginRequest, slug: string | null = null) => requestIn<void>(slug, "PUT", "/server-logins", req),
  forgetServerLogin: (server: string) => request<void>("DELETE", `/server-logins?server=${enc(server)}`),
  /** The Usenet servers, without their passwords. Server admins only, like all about them. */
  newsServers: () => request<NewsServer[]>("GET", "/news-servers"),
  addNewsServer: (server: SaveNewsServer) => request<NewsServer>("POST", "/news-servers", server),
  saveNewsServer: (id: string, server: SaveNewsServer) => request<void>("PUT", `/news-servers/${enc(id)}`, server),
  removeNewsServer: (id: string) => request<void>("DELETE", `/news-servers/${enc(id)}`),
  /** Connect to a server and sign in, without saving it. */
  testNewsServer: (req: TestNewsServer) => request<NewsServerTest>("POST", "/news-servers/test", req),
  /** What a search in this space asks, from its plugins. */
  searchSources: () => request<SearchSources>("GET", "/search/sources"),
  /** Ask every source at once. Answers at once; `searchState` says what they found. */
  startSearch: (query: string) => request<SearchState>("POST", "/search", { query }),
  /** A search with its results so far, once there is news since version `since`. */
  searchState: (id: string, since: number) => request<SearchState>("GET", `/search/${enc(id)}?since=${since}`),
  /** Let the server forget a search. */
  endSearch: (id: string) => request<void>("DELETE", `/search/${enc(id)}`),
  /** Its `.torrent` file, with the trackers it has now. */
  torrentFile: async (id: string) => (await send(torrentFilePath(id), "GET")).blob(),
  /** The `.torrent` files of several, in a zip. */
  torrentsZip: async (ids: string[]) => (await send(torrentsZipPath(), "POST", { ids } satisfies ExportTorrentsRequest)).blob(),
  /** Its piece map, or what changed in it since a revision. null while that isn't known. */
  pieces: (id: string, since?: number) =>
    request<PieceMapUpdate | null>("GET", `/torrents/${enc(id)}/pieces${since === undefined ? "" : `?since=${since}`}`),
  /** Your links to files that still work, in every space. */
  links: () => request<FileLink[]>("GET", "/links"),
  /** Make a link to one file, for programs that can't sign in. */
  createLink: (req: CreateLinkRequest) => request<CreatedLink>("POST", "/links", req),
  revokeLink: (id: string) => request<void>("DELETE", `/links/${enc(id)}`),
  pause: (id: string) => request<void>("POST", `/torrents/${enc(id)}/pause`),
  resume: (id: string) => request<void>("POST", `/torrents/${enc(id)}/resume`),
  /** Verify its pieces on disk again; it shows as checking meanwhile. */
  recheck: (id: string) => request<void>("POST", `/torrents/${enc(id)}/recheck`),
  /** Announce these to their trackers now, or as soon as each tracker allows. */
  announce: (ids: string[]) => request<AnnounceReport>("POST", "/torrents/announce", { ids }),
  /** Remove a torrent. A server without a trash ignores `trash=true` and keeps the files. */
  remove: (id: string, files: RemovedFiles) =>
    request<void>("DELETE", `/torrents/${enc(id)}${REMOVE_QUERY[files]}`),
  setFilePriorities: (id: string, priorities: FilePriority[]) =>
    request<void>("PUT", `/torrents/${enc(id)}/files/priorities`, { priorities }),
  settings: () => request<Settings>("GET", "/settings"),
  stats: () => request<SessionStats>("GET", "/stats"),
  /** What this space, or the whole server (server admins), transferred, by the viewer's own days. */
  transfer: (range: HistoryRange, server: boolean) => {
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return request<TransferHistory>("GET", `/transfer?${new URLSearchParams({ range, server: String(server), ...(zone && { zone }) })}`);
  },
  /** Have the daemon ask `service` to connect back to the peer port. */
  checkPort: (service: PortCheckService) => request<PortCheckResponse>("POST", "/port-check", { service }),
  /** The server's network interfaces, and how those that torrents may use are doing (server admins). */
  network: () => request<NetworkOverview>("GET", "/network"),
  /** Listen on these interfaces, or (null) as started. A change that would close the address
      this request came in on is only on trial until `confirmWebNetwork` is called there. */
  setWebNetwork: (interfaces: string[] | null) => request<WebNetwork>("PUT", "/network/web", { interfaces }),
  confirmWebNetwork: (token: string) => request<void>("POST", "/network/web/confirm", { token }),
  undoWebNetwork: () => request<WebNetwork>("DELETE", "/network/web/trial"),
  /** The programs the daemon runs for torrents (server admins). Its options set them; nothing here can. */
  programs: () => request<ProgramsStatus>("GET", "/programs"),
  /** The instance's storage roots and where other computers reach them. */
  roots: () => request<StorageRoot[]>("GET", "/roots"),
  /** The disks holding this space's folders and torrents, with their free space. */
  storage: () => request<StorageVolume[]>("GET", "/storage"),
  /**
   * The folders inside `path` on the server, or where to start without one (server admins).
   * With `files`, its files too.
   */
  folders: (path?: string, files = false) =>
    request<FolderListing>("GET", path ? `/folders?path=${enc(path)}${files ? "&files=true" : ""}` : "/folders"),
  /** Start making a torrent from files on the server (server admins): a background job. */
  createTorrent: (slug: string | null, req: CreateTorrentRequest) => requestIn<Job>(slug, "POST", "/torrents/create/jobs", req),
  /** What a pack of these torrents would be. One episode stands for its season. */
  previewPack: (slug: string | null, torrents: string[]) => requestIn<PackPreview>(slug, "POST", "/torrents/packs/preview", { torrents }),
  /** Start making a pack of torrents the space has: a background job. */
  createPack: (slug: string | null, req: CreatePackRequest) => requestIn<Job>(slug, "POST", "/torrents/packs/jobs", req),
  /** Seed the torrent a job made, from the files where they are. Answers with the job. */
  seedCreated: (slug: string | null, id: number) => requestIn<Job>(slug, "POST", `/jobs/${id}/seed`),
  job: (slug: string | null, id: number) => requestIn<Job>(slug, "GET", `/jobs/${id}`),
  cancelJob: (slug: string | null, id: number) => requestIn<void>(slug, "POST", `/jobs/${id}/cancel`),
  /** Forget a finished job, with the `.torrent` it made. */
  forgetJob: (slug: string | null, id: number) => requestIn<void>(slug, "DELETE", `/jobs/${id}`),
  /** The whole process's memory, and what each space the caller may use holds of it. */
  memory: () => request<MemoryUsage>("GET", "/memory"),
  /** Replace a root's share locators (server admins); answers with the normalised root. */
  setRootLocators: (id: string, locators: string[]) => request<StorageRoot>("PUT", `/roots/${enc(id)}/locators`, { locators }),
  /** Have the daemon fetch a web locator's marker file (server admins). Advisory. */
  checkRootLocator: (id: string, locator: string) => request<LocatorCheck>("POST", `/roots/${enc(id)}/locators/check`, { locator }),
  bans: () => request<Ban[]>("GET", "/bans"),
  ban: (ip: string) => request<void>("POST", "/bans", { ip }),
  unban: (ip: string) => request<void>("DELETE", `/bans/${enc(ip)}`),
  /** Turn the alternative speed limits on or off (server admins); `stats` says which are in force. */
  setAltSpeeds: (on: boolean) => request<AltSpeedsStatus>("PUT", "/alt-speeds", { on }),
  /** How the watch folders that are on are doing (server admins). */
  watchFolders: () => request<WatchFolderStatus[]>("GET", "/watch-folders"),
  /** The blocklist in force, and how its last refresh went. */
  blocklist: () => request<BlocklistStatus>("GET", "/blocklist"),
  /** The database peers' countries are looked up in (server admins). */
  peerCountries: () => request<PeerCountriesStatus>("GET", "/peer-countries"),
  /** Load the blocklist again now (server admins). Answers at once; `blocklist` says how it went. */
  refreshBlocklist: () => request<BlocklistStatus>("POST", "/blocklist/refresh"),
  /** Import into the page's space, or the space `slug`, waiting until it's done. */
  importClient: (client: ClientKind, req: ImportRequest, slug: string | null = null) => requestIn<ImportReport>(slug, "POST", `/import/${client}`, req),
  /** Start importing in the background (see `jobs.ts`): answers at once with the job. */
  startImport: (client: ClientKind, req: ImportRequest, slug: string | null = null) => requestIn<Job>(slug, "POST", `/import/${client}/jobs`, req),
  /** The space's tracker passkeys, masked (the space's admins). */
  trackerPasskeys: () => request<TrackerPasskey[]>("GET", "/tracker-passkeys"),
  /** Change one passkey on every torrent in the space that uses it. */
  replaceTrackerPasskey: (req: ReplacePasskeyRequest) => request<ReplacePasskeyReport>("POST", "/tracker-passkeys/replace", req),
  /** The other clients' installations on the server (the space's admins). */
  findClients: () => request<ClientInstall[]>("GET", "/import/found"),
  /** Sign in to another machine over SSH, and look for clients there (the space's admins). */
  connectMachine: (req: ConnectMachineRequest, slug: string | null = null) => requestIn<ConnectMachineAnswer>(slug, "POST", "/import/machines", req),
  /** The key to sign in there with, instead of a password: made the first time. */
  machineKey: (machine: RemoteMachine, slug: string | null = null) => requestIn<MachineKey>(slug, "POST", "/import/machines/key", machine),
  /** Move torrents here from a client on another machine, one at a time, in the background. */
  startMove: (client: ClientKind, req: MoveRequest, slug: string | null = null) => requestIn<Move>(slug, "POST", `/import/${client}/move`, req),
  /** The space's moves from other machines, oldest first. */
  moves: (slug: string | null = null) => requestIn<Move[]>(slug, "GET", "/import/moves"),
  /** Go on with a move that has stopped. */
  resumeMove: (id: number, req: ResumeMoveRequest, slug: string | null = null) => requestIn<Move>(slug, "POST", `/import/moves/${id}/resume`, req),
  /** Clear a stopped move away. What it moved stays. */
  forgetMove: (id: number, slug: string | null = null) => requestIn<void>(slug, "DELETE", `/import/moves/${id}`),
  /** Pause the space's imported torrents still waiting in the client they came from, and run them here. */
  takeOver: (logins: TakeOverLogin[] = [], slug: string | null = null) =>
    requestIn<TakeOverReport>(slug, "POST", "/import/take-over", { ids: [], logins } satisfies TakeOverRequest),
  /** The space's imported torrents the client they came from may still run, by installation. */
  importsWaiting: (slug: string | null = null) => requestIn<ImportSource[]>(slug, "GET", "/import/waiting"),
  /** The same, in the background: answers at once with the job. */
  startTakeOver: (slug: string | null = null, logins: TakeOverLogin[] = []) =>
    requestIn<Job>(slug, "POST", "/import/take-over/jobs", { ids: [], logins } satisfies TakeOverRequest),
  /** The clients whose new torrents are imported into the space as they appear. */
  followedClients: (slug: string | null = null) => requestIn<FollowedClient[]>(slug, "GET", "/import/following"),
  /** Import a client's new torrents from now on. */
  followClient: (req: FollowRequest, slug: string | null = null) => requestIn<FollowedClient>(slug, "POST", "/import/following", req),
  updateFollowedClient: (id: number, req: UpdateFollowRequest, slug: string | null = null) => requestIn<void>(slug, "PUT", `/import/following/${id}`, req),
  /** Import no more of them. What came in stays. */
  unfollowClient: (id: number, slug: string | null = null) => requestIn<void>(slug, "DELETE", `/import/following/${id}`),
  /** What another client holds, as the space `slug` (or the page's) would import it. */
  previewImport: (client: ClientKind, req: ImportPreviewRequest, slug: string | null = null) =>
    requestIn<ImportPreview>(slug, "POST", `/import/${client}/preview`, req),
  saveSettings: (s: Settings) => request<void>("PUT", "/settings", s),
  /** How the read-only folder for other programs is doing (server admins only). */
  readOnlyFolder: () => request<ReadOnlyFolderStatus>("GET", "/read-only-folder"),
  setLimits: (id: string, limits: TorrentLimits) => request<void>("PUT", `/torrents/${enc(id)}/limits`, limits),
  setLabel: (id: string, label: string | null) => request<void>("PUT", `/torrents/${enc(id)}/label`, { label }),
  /** Show the torrent under another name; null goes back to its own. Its files keep theirs. */
  setName: (id: string, name: string | null) => request<void>("PUT", `/torrents/${enc(id)}/name`, { name } satisfies SetNameRequest),
  /** Rename one of the torrent's files or folders on disk: whole paths, as in `TorrentFile.path`. */
  renamePath: (id: string, from: string, to: string) =>
    request<void>("POST", `/torrents/${enc(id)}/rename`, { from, to } satisfies RenamePathRequest),
  /** This space's announce tiers for the torrent (each URL once). */
  setTrackers: (id: string, tiers: string[][]) => request<void>("PUT", `/torrents/${enc(id)}/trackers`, { tiers }),
  /** Try these peers now, `address:port` each. Answers after a few seconds what became of each one. */
  addPeers: (id: string, peers: string[]) => request<AddPeersReport>("POST", `/torrents/${enc(id)}/peers`, { peers } satisfies AddPeersRequest),
  /** Give an SSL torrent the certificate its peers see. Without a private key, the server keeps the one it has. */
  setCertificate: (id: string, files: CertificateFiles) => request<SslStatus>("PUT", `/torrents/${enc(id)}/certificate`, files),
  removeCertificate: (id: string) => request<SslStatus>("DELETE", `/torrents/${enc(id)}/certificate`),
  /** The server's HTTPS: certificate, pairing code, ACME progress. */
  tls: () => request<TlsStatus>("GET", "/tls"),
  /** A torrent's own seed limits; null follows its group's or the instance's. */
  setSeedLimits: (id: string, limits: SeedLimits | null) => request<void>("PUT", `/torrents/${enc(id)}/seed-limits`, { limits }),
  /** A torrent's own file order; null follows its group's or the instance's. */
  setFileOrder: (id: string, order: FileOrder | null) => request<void>("PUT", `/torrents/${enc(id)}/file-order`, { order }),
  /** Download these files front to back (others keep their setting); `from` is the byte a reader needs next. */
  setSequential: (id: string, files: SequentialFile[]) => request<void>("PUT", `/torrents/${enc(id)}/sequential`, { files }),
  /** Fetch each wanted file's first and last piece first, for previews. */
  setFirstLast: (id: string, on: boolean) => request<void>("PUT", `/torrents/${enc(id)}/first-last`, { on }),
  /** Move a torrent to the Internet, I2P, or both. */
  setNetwork: (id: string, network: TorrentNetwork) => request<void>("PUT", `/torrents/${enc(id)}/network`, { network } satisfies SetNetworkRequest),
  /** Super-seed the torrent (BEP 16). */
  setSuperSeed: (id: string, on: boolean) => request<void>("PUT", `/torrents/${enc(id)}/super-seed`, { on }),
  /** A torrent's own move-when-complete setting; null follows its group's or the instance's. */
  setMoveCompleted: (id: string, settings: MoveCompleted | null) => request<void>("PUT", `/torrents/${enc(id)}/move-completed`, { settings }),
  /** A torrent's own setting for unpacking its archives; null follows its group's or the instance's. */
  setUnpack: (id: string, settings: Unpack | null) => request<void>("PUT", `/torrents/${enc(id)}/unpack`, { settings }),
  /** Unpack every complete archive in it that isn't, whatever the settings say. */
  unpackTorrent: (id: string, req: UnpackRequest) => request<void>("POST", `/torrents/${enc(id)}/unpack`, req),
  /** What is in the archive that starts with file `first`: as much as is known, up to `limit` files. */
  archiveContents: (id: string, first: number, limit: number | null) =>
    request<ArchiveContents>("GET", `/torrents/${enc(id)}/files/${first}/archive${limit === null ? "" : `?limit=${limit}`}`),
  /** Download only these files of an archive, by their numbers; null downloads all of it. */
  setArchiveFiles: (id: string, first: number, files: number[] | null) =>
    request<void>("PUT", `/torrents/${enc(id)}/files/${first}/archive/wanted`, { files } satisfies SetArchiveFilesRequest),
  /** The password of a torrent's archives; null forgets it. */
  setArchivePassword: (id: string, password: string | null) =>
    request<void>("PUT", `/torrents/${enc(id)}/archivePassword`, { password } satisfies SetArchivePasswordRequest),
  /** Change settings on many torrents at once; answers per torrent. */
  bulkEdit: (edit: BulkEdit) => request<BulkReport>("PATCH", "/torrents", edit),
  /** Change torrents' tags; the ones the edit doesn't name stay. */
  editTags: (ids: string[], tags: TagEdit) => request<BulkReport>("PATCH", "/torrents", { ids, tags } satisfies BulkEdit),
  /** The settings a bulk edit changes, for each of `ids` in the space. */
  torrentSettings: (ids: string[]) => request<TorrentSettings[]>("POST", "/torrents/settings", { ids }),
  /** Run it whatever the queue says, or put it back in the queue's hands. */
  forceStart: (id: string, on: boolean) => request<void>("PUT", `/torrents/${enc(id)}/force-start`, { on }),
  queueMove: (id: string, to: QueueMove) => request<void>("POST", `/torrents/${enc(id)}/queue`, { to }),
  /** Place torrents, as one block in their queue order, right before or after another. */
  queuePlace: (req: QueuePlaceRequest) => request<void>("POST", "/torrents/queue", req),
  setUnwantedPolicy: (id: string, policy: UnwantedPolicy) =>
    request<void>("PUT", `/torrents/${enc(id)}/unwanted-policy`, { policy }),
  /** Delete held copies of deselected files; all of them when `files` is omitted. */
  releaseHeld: (id: string, files?: number[]) =>
    request<void>("POST", `/torrents/${enc(id)}/held/release`, { files: files ?? null }),
};

/** `/api/v1/media`: the media server for TVs, and the other servers whose media it shows
    (server admins only). */
export const mediaApi = {
  status: () => request<MediaStatus>("GET", "/media/status"),
  /** Who gets the shared media with an API token, and how much of it. */
  remotes: () => request<MediaRemote[]>("GET", "/media/remotes"),
  /** The server is asked first, so a wrong address or token is refused. */
  addServer: (req: AddMediaServerRequest) => request<MediaServer>("POST", "/media/servers", req),
  /** New addresses are asked first, too. */
  changeServer: (id: string, req: ChangeMediaServerRequest) => request<MediaServer>("PATCH", `/media/servers/${enc(id)}`, req),
  removeServer: (id: string) => request<void>("DELETE", `/media/servers/${enc(id)}`),
};

/** `/api/v1/library`: dedupe and library folders (server admins only). */
export const libraryApi = {
  status: () => request<LibraryStatus>("GET", "/library"),
  /** Start a pass that merges identical copies now, even in report-only mode. */
  dedupe: () => request<DedupeStatus>("POST", "/library/dedupe"),
  addFolder: (path: string) => request<LibraryFolder>("POST", "/library/folders", { path }),
  removeFolder: (id: number) => request<void>("DELETE", `/library/folders/${id}`),
  rescanFolder: (id: number) => request<void>("POST", `/library/folders/${id}/scan`),
};

/** Looking for torrents on the space's other indexers, to seed what matches (who may add torrents). */
export const crossSeedApi = {
  overview: () => request<CrossSeedOverview>("GET", "/cross-seed"),
  state: (id: string) => request<CrossSeedState>("GET", `/torrents/${enc(id)}/cross-seed`),
  /** Search when its turn comes. Within an hour of the last time, it answers with what that found. */
  start: (id: string) => request<CrossSeedState>("POST", `/torrents/${enc(id)}/cross-seed`),
  /** Add a match that wasn't added, and download what is missing. */
  add: (id: string, match: string) => request<CrossSeedAdded>("POST", `/torrents/${enc(id)}/cross-seed/${enc(match)}`),
  /** Take a match off the list. */
  dismiss: (id: string, match: string) => request<void>("DELETE", `/torrents/${enc(id)}/cross-seed/${enc(match)}`),
};

/** `/api/v1/trash`: what is in the server's trash (server admins only). */
export const trashApi = {
  status: () => request<TrashStatus>("GET", "/trash"),
  /** Delete these items for good. */
  empty: (ids: number[]) => request<TrashReport>("POST", "/trash/empty", { ids }),
  /** Move an item's files back to where they were. */
  putBack: (id: number) => request<TrashReport>("POST", `/trash/${id}/put-back`),
  /** The files no torrent uses, as last looked for. */
  leftovers: () => request<Leftovers>("GET", "/leftovers"),
  /** Start looking for them; `leftovers` says how far it is. */
  findLeftovers: () => request<Leftovers>("POST", "/leftovers"),
  /** Move some of them to the trash. */
  trashLeftovers: (paths: string[]) => request<TrashReport>("POST", "/leftovers/trash", { paths }),
};

/** Where the server's log is downloaded from, as a text file. */
export function logFilePath(): string {
  return `${base()}/log/file`;
}

/** `/api/v1/log`: the server's own log (server admins only). */
export const logApi = {
  /** The newest lines, or those after number `after`. */
  lines: (after?: number) => request<ServerLogPage>("GET", after === undefined ? "/log" : `/log?after=${after}`),
  file: async () => (await send(logFilePath(), "GET")).blob(),
};

/** Where a backup on the server is downloaded from. */
export function backupPath(name: string): string {
  return `${base()}/backups/${enc(name)}`;
}

/** Where a backup from this device is sent to be read. */
export function backupUploadPath(): string {
  return `${base()}/backups/upload`;
}

/** `/api/v1/backups`: backups of the server's torrents, spaces, and settings (server admins only). */
export const backupApi = {
  status: () => request<Backups>("GET", "/backups"),
  /** Start making one; `status` says when it is done. */
  make: async (req: MakeBackupRequest) => void (await send(`${base()}/backups`, "POST", req)),
  remove: (name: string) => request<void>("DELETE", `/backups/${enc(name)}`),
  /** Read one that is on the server, and say what restoring it would do, or that it needs its
      passphrase. Nothing changes yet. */
  open: (name: string) => request<OpenedBackup>("POST", `/backups/${enc(name)}/open`),
  /** The same for a file from this device. */
  upload: (file: Blob) => request<OpenedBackup>("POST", "/backups/upload", file),
  /** Decrypt the one opened last. */
  unlock: (req: UnlockBackupRequest) => request<OpenedBackup>("POST", "/backups/unlock", req),
  /** The same again for the one read last, with folders at other places. */
  preview: (req: PreviewRestoreRequest) => request<RestorePreview>("POST", "/backups/preview", req),
  /** Start restoring it; `status` says how far it is. */
  restore: async (req: RestoreRequest) => void (await send(`${base()}/backups/restore`, "POST", req)),
};

/** `/api/v1/system/update`: the daemon's own updates (admins only). */
export const updateApi = {
  status: () => request<UpdateStatus>("GET", "/system/update"),
  check: () => request<UpdateStatus>("POST", "/system/update/check"),
  /** Answers once the new binary is in place; the daemon then restarts. */
  install: () => request<UpdateStatus>("POST", "/system/update/install"),
  /** Restart into the installed update now, without waiting until nobody is watching. */
  restart: () => request<UpdateStatus>("POST", "/system/update/restart"),
  setSettings: (s: UpdateSettings) => request<UpdateStatus>("PUT", "/system/update/settings", s),
};

/** `/api/v1/auth`. Sign-in calls answer with the new status and set the session cookie. */
export const authApi = {
  status: () => request<AuthStatus>("GET", "/auth/status"),

  setupStart: (req: SetupStartRequest) => request<CeremonyStart>("POST", "/auth/setup/start", req),
  setupFinish: (ceremonyId: string, credential: unknown, passkeyName: string | null) =>
    request<AuthStatus>("POST", "/auth/setup/finish", { ceremonyId, credential, passkeyName }),
  setupPassword: (req: SetupPasswordRequest) => request<AuthStatus>("POST", "/auth/setup/password", req),

  loginStart: () => request<CeremonyStart>("POST", "/auth/login/passkey/start"),
  loginFinish: (ceremonyId: string, credential: unknown) =>
    request<AuthStatus>("POST", "/auth/login/passkey/finish", { ceremonyId, credential }),
  /** A password sign-in, or the password step after a passkey (second-factor mode). */
  loginPassword: (username: string | null, password: string) =>
    request<AuthStatus>("POST", "/auth/login/password", { username, password }),
  logout: () => request<void>("POST", "/auth/logout"),

  reauthStart: () => request<CeremonyStart>("POST", "/auth/reauth/passkey/start"),
  reauthFinish: (ceremonyId: string, credential: unknown) =>
    request<AuthStatus>("POST", "/auth/reauth/passkey/finish", { ceremonyId, credential }),
  reauthPassword: (password: string) => request<AuthStatus>("POST", "/auth/reauth/password", { password }),

  passkeys: () => request<PasskeyInfo[]>("GET", "/auth/passkeys"),
  passkeyStart: () => request<CeremonyStart>("POST", "/auth/passkeys/start"),
  passkeyFinish: (req: AddPasskeyFinishRequest) => request<PasskeyInfo>("POST", "/auth/passkeys/finish", req),
  renamePasskey: (id: string, name: string) => request<void>("PATCH", `/auth/passkeys/${enc(id)}`, { name }),
  removePasskey: (id: string) => request<void>("DELETE", `/auth/passkeys/${enc(id)}`),

  setPassword: (password: string) => request<void>("PUT", "/auth/password", { password }),
  removePassword: () => request<void>("DELETE", "/auth/password"),

  tokens: () => request<ApiTokenInfo[]>("GET", "/auth/tokens"),
  createToken: (req: CreateTokenRequest) => request<CreatedToken>("POST", "/auth/tokens", req),
  /** Its secret is a new one then, and the old one stops working. */
  rollToken: (id: string) => request<CreatedToken>("POST", `/auth/tokens/${enc(id)}/roll`),
  revokeToken: (id: string) => request<void>("DELETE", `/auth/tokens/${enc(id)}`),

  /** Paired devices (the desktop app); a device sees only itself. */
  devices: () => request<DeviceInfo[]>("GET", "/auth/devices"),
  removeDevice: (id: string) => request<void>("DELETE", `/auth/devices/${enc(id)}`),
  /** A pairing request by the code its app shows. */
  deviceLookup: (userCode: string) => request<DeviceRequestInfo>("POST", "/auth/devices/lookup", { userCode }),
  /** Needs a recent sign-in, like creating a token. */
  deviceApprove: (req: ApproveDeviceRequest) => request<void>("POST", "/auth/devices/approve", req),
  deviceDeny: (userCode: string) => request<void>("POST", "/auth/devices/deny", { userCode }),

  sessions: () => request<SessionInfo[]>("GET", "/auth/sessions"),
  revokeSession: (id: string) => request<void>("DELETE", `/auth/sessions/${enc(id)}`),
};

/** Read a File as base64, as the API takes `.torrent` and `.nzb` files. */
export async function fileToBase64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}
