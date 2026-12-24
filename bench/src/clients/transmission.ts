// transmission-daemon through its RPC (/transmission/rpc), with basic auth and the
// X-Transmission-Session-Id handshake. Settings live in settings.json, written before
// the daemon starts (some, like upload-slots-per-torrent, exist only there).

import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, StartSpec, TorrentState, TorrentStatus } from './types';
import { b64, EQUALIZED_LIMITS, HttpError } from './types';

const PORT = 9091;
const USER = 'bench';
const PASSWORD = 'bench-password-not-secret-isolated-network';
const AUTH = `Basic ${Buffer.from(`${USER}:${PASSWORD}`).toString('base64')}`;

function settings(cfg: ClientConfig): Record<string, unknown> {
  const s: Record<string, unknown> = {
    'rpc-enabled': true,
    'rpc-bind-address': '0.0.0.0',
    'rpc-port': PORT,
    'rpc-authentication-required': true,
    'rpc-username': USER,
    'rpc-password': PASSWORD,
    'rpc-whitelist-enabled': false,
    'rpc-host-whitelist-enabled': false,
    'peer-port': 6881,
    'peer-port-random-on-start': false,
    'dht-enabled': false,
    'pex-enabled': false,
    'lpd-enabled': false,
    'port-forwarding-enabled': false,
    'blocklist-enabled': false,
    'download-dir': '/data',
    'incomplete-dir-enabled': false,
    'ratio-limit-enabled': false,
    'idle-seeding-limit-enabled': false,
    'speed-limit-down-enabled': false,
    'speed-limit-up-enabled': false,
    'alt-speed-enabled': false,
    'message-level': 2,
  };
  if (cfg.tier !== 'ootb') {
    Object.assign(s, {
      'peer-limit-global': EQUALIZED_LIMITS.connectionsGlobal,
      'peer-limit-per-torrent': EQUALIZED_LIMITS.connectionsPerTorrent,
      'upload-slots-per-torrent': cfg.uploadSlots ?? EQUALIZED_LIMITS.uploadSlotsPerTorrent,
      'download-queue-enabled': false,
      'seed-queue-enabled': false,
      'queue-stalled-enabled': false,
      preallocation: 0,
      'utp-enabled': cfg.transport !== 'tcp',
      'tcp-enabled': cfg.transport !== 'utp',
    });
    // 0: tolerate (prefer plaintext; Transmission's closest to off), 1: prefer, 2: require
    if (cfg.encryption !== 'default') s.encryption = { off: 0, required: 2 }[cfg.encryption];
  }
  return s;
}

const STATUS: Record<number, TorrentState> = {
  0: 'paused',
  1: 'checking',
  2: 'checking',
  3: 'queued',
  4: 'downloading',
  5: 'queued',
  6: 'seeding',
};

const LIST_FIELDS = ['id', 'name', 'hashString', 'status', 'totalSize', 'percentDone', 'rateDownload', 'rateUpload', 'peersConnected', 'error'];

class Api implements ClientApi {
  private session = '';
  private hashes = new Map<string, string>();
  constructor(private url: string) {}

  async rpcRaw(method: string, args: Record<string, unknown> = {}): Promise<{ text: string; json: Record<string, unknown> }> {
    for (let attempt = 0; attempt < 3; attempt++) {
      const res = await fetch(this.url, {
        method: 'POST',
        headers: { authorization: AUTH, 'x-transmission-session-id': this.session, 'content-type': 'application/json' },
        body: JSON.stringify({ method, arguments: args }),
        signal: AbortSignal.timeout(30_000),
      }).catch((e: unknown) => {
        throw new Error(`transmission ${method} at ${this.url}: ${e instanceof Error ? e.message : String(e)}`, { cause: e });
      });
      if (res.status === 409) {
        this.session = res.headers.get('x-transmission-session-id') ?? '';
        continue;
      }
      const text = await res.text();
      if (!res.ok) throw new HttpError(res.status, text, `transmission ${method}`);
      const json = JSON.parse(text) as { result: string; arguments: Record<string, unknown> };
      if (json.result !== 'success') throw new Error(`transmission ${method}: ${json.result}`);
      return { text, json: json.arguments };
    }
    throw new Error(`transmission ${method}: no session id`);
  }

  async rpc(method: string, args: Record<string, unknown> = {}) {
    return (await this.rpcRaw(method, args)).json;
  }

  async version() {
    const s = await this.rpc('session-get', { fields: ['version', 'rpc-version'] });
    return { transmission: String(s.version), rpc: String(s['rpc-version']) };
  }

  effectiveSettings() {
    return this.rpc('session-get');
  }

  async add(torrent: Uint8Array, name: string, savePath: string) {
    const r = await this.rpc('torrent-add', { metainfo: b64(torrent), 'download-dir': savePath, paused: false });
    const added = (r['torrent-added'] ?? r['torrent-duplicate']) as { hashString: string } | undefined;
    if (!added) throw new Error(`transmission refused ${name}: ${JSON.stringify(r)}`);
    this.hashes.set(name, added.hashString);
  }

  async status(): Promise<TorrentStatus[]> {
    const r = await this.rpc('torrent-get', { fields: ['name', 'hashString', 'percentDone', 'status', 'peersConnected', 'error', 'errorString'] });
    return (r.torrents as Array<Record<string, unknown>>).map(t => {
      this.hashes.set(String(t.name), String(t.hashString));
      return {
        name: String(t.name),
        progress: Number(t.percentDone),
        state: Number(t.error) ? 'error' : STATUS[Number(t.status)] ?? 'other',
        peers: Number(t.peersConnected),
        error: Number(t.error) ? String(t.errorString) : undefined,
      };
    });
  }

  async listForLatency() {
    return (await this.rpcRaw('torrent-get', { fields: LIST_FIELDS })).text.length;
  }

  async recheck(name: string) {
    if (!this.hashes.has(name)) await this.status();
    const hash = this.hashes.get(name);
    if (!hash) throw new Error(`transmission has no torrent ${name}`);
    await this.rpc('torrent-verify', { ids: [hash] });
  }

  close() {}
}

export const transmission: ClientDef = {
  id: 'transmission',
  name: 'Transmission',
  image: 'apitorrent-bench/transmission',
  support: { utp: true, encryption: true, v2: false, hybrid: true, recheck: true },

  async prepare(stateDir: string, cfg: ClientConfig): Promise<StartSpec> {
    mkdirSync(stateDir, { recursive: true });
    writeFileSync(join(stateDir, 'settings.json'), JSON.stringify(settings(cfg), null, 2));
    return {};
  },

  async init(host: string, _stateDir: string, cfg: ClientConfig) {
    const api = new Api(`http://${host}:${PORT}/transmission/rpc`);
    await waitFor('Transmission RPC', 120, () => api.version(), 50);
    return { cfg };
  },

  async connect(host: string) {
    const api = new Api(`http://${host}:${PORT}/transmission/rpc`);
    await waitFor('Transmission RPC', 120, () => api.version(), 20);
    return api;
  },
};
