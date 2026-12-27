// What the harness needs from each client, and nothing more: start it with a config,
// add torrents, read progress, list torrents (for API latency), recheck. Each adapter
// talks to the client's own native API, as its users' tools would.

export type ClientId = 'apitorrent' | 'qbittorrent' | 'qbittorrent-lt12' | 'transmission' | 'deluge' | 'rtorrent' | 'rqbit';

/**
 * ootb: the client's defaults, with only isolation changed (no DHT/LSD/PEX/UPnP/NAT-PMP,
 *   no update checks, no seeding limits, no rate limits).
 * equalized: also queueing off, sparse files, the transport and encryption the cell asks
 *   for, and limits raised to a ceiling nobody reaches (EQUALIZED_LIMITS).
 * reference: a reference peer (seeder or leecher): equalized, on tmpfs.
 */
export type Tier = 'ootb' | 'equalized' | 'reference';
export type Transport = 'default' | 'tcp' | 'utp';
export type Encryption = 'default' | 'off' | 'required';

export interface ClientConfig {
  tier: Tier;
  transport: Transport;
  encryption: Encryption;
  /** apitorrent: move downloads from uTP to TCP or not, and log what it decides (plans/adaptive-transport.md). */
  utpToTcp?: boolean;
  /** apitorrent: acknowledge every this many uTP packets (plans/adaptive-transport.md). */
  utpAckEvery?: 1 | 2 | 4;
  /** Transmission as a reference: upload slots per torrent, instead of the equalized ones. */
  uploadSlots?: number;
}

/** The neutral ceiling for the equalized tier: high enough that no scenario reaches it. */
export const EQUALIZED_LIMITS = {
  connectionsGlobal: 1000,
  connectionsPerTorrent: 100,
  uploadSlotsPerTorrent: 16,
  uploadSlotsGlobal: 1000,
} as const;

export type TorrentState = 'checking' | 'downloading' | 'seeding' | 'paused' | 'queued' | 'error' | 'other';

export interface TorrentStatus {
  name: string;
  progress: number;
  state: TorrentState;
  peers?: number;
  error?: string;
}

export interface PeerStatus {
  address: string;
  transport: 'tcp' | 'utp';
  /** We may download from it. */
  unchoked: boolean;
  /** Bytes a second. */
  down: number;
  /** Bytes in all. */
  downloaded: number;
}

export interface Support {
  /** Transports the client can be measured on (uTP left out where it's experimental or absent in the tested version). */
  utp: boolean;
  /** MSE/PE encryption settings. */
  encryption: boolean;
  v2: boolean;
  hybrid: boolean;
  recheck: boolean;
}

export interface StartSpec {
  cmd?: string[];
  env?: Record<string, string>;
  stopSignal?: string;
}

export interface ClientApi {
  /** Client and library versions as the client reports them. */
  version(): Promise<Record<string, string>>;
  /** The client's effective settings, verbatim, for the run record. */
  effectiveSettings(): Promise<unknown>;
  /**
   * Adds a .torrent; files go in (or are already in) `savePath` inside the container. A
   * multi-file torrent's files sit under `savePath/<name>/`, as every client lays them out
   * by default.
   */
  add(torrent: Uint8Array, name: string, savePath: string, multiFile: boolean): Promise<void>;
  /**
   * Per-torrent equalized settings, for a client that has no global default for them. Run
   * after the adds, so they aren't timed as part of adding.
   */
  equalize?(name: string): Promise<void>;
  /** Every torrent's progress. */
  status(): Promise<TorrentStatus[]>;
  /** The standard "list torrents" call for the API latency test; returns response bytes. */
  listForLatency(): Promise<number>;
  recheck(name: string): Promise<void>;
  /** The connected peers, for cells that follow each one's transport. */
  peers?(name: string): Promise<PeerStatus[]>;
  close(): void;
}

export interface ClientDef {
  id: ClientId;
  /** Display name in reports. */
  name: string;
  /** Image tag built by `bench build`. */
  image: string;
  support: Support;
  /** Writes config files for `cfg` into the state dir (host path) and says how to start. */
  prepare(stateDir: string, cfg: ClientConfig, host: string): Promise<StartSpec>;
  /**
   * Connects to a running client (waits for its API). `meta` is what `init` returned the
   * first time this state dir was set up (tokens and the like).
   */
  connect(host: string, stateDir: string, meta: Record<string, unknown>): Promise<ClientApi>;
  /**
   * First start of a fresh state dir: create credentials and apply settings that live in
   * the client's own state. Returns `meta` for later connects. The harness restarts the
   * client afterwards, so settings that apply only at startup take effect.
   */
  init(host: string, stateDir: string, cfg: ClientConfig): Promise<Record<string, unknown>>;
}

export class HttpError extends Error {
  constructor(
    readonly status: number,
    readonly body: string,
    what: string,
  ) {
    super(`${what}: HTTP ${status} ${body.slice(0, 500)}`);
  }
}

export async function http(
  url: string,
  init: RequestInit & { timeoutMs?: number } = {},
): Promise<Response> {
  const what = `${init.method ?? 'GET'} ${url}`;
  const res = await fetch(url, { ...init, signal: AbortSignal.timeout(init.timeoutMs ?? 30_000) }).catch((e: unknown) => {
    throw new Error(`${what}: ${e instanceof Error ? e.message : String(e)}`, { cause: e });
  });
  if (!res.ok) throw new HttpError(res.status, await res.text(), what);
  return res;
}

export const b64 = (b: Uint8Array) => Buffer.from(b).toString('base64');
