// rqbit through its HTTP API. Its settings are command-line flags. uTP (experimental in
// the tested version), encryption and v2 aren't measured for rqbit ("not tested in this
// version"); it has no recheck call in its API.

import { waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, StartSpec, TorrentState, TorrentStatus } from './types';
import { EQUALIZED_LIMITS, http } from './types';

const PORT = 3030;
const USER = 'bench';
const PASSWORD = 'bench-password-not-secret-isolated-network';
const AUTH = `Basic ${Buffer.from(`${USER}:${PASSWORD}`).toString('base64')}`;

function cmd(cfg: ClientConfig): string[] {
  const c = [
    '/opt/client/bin/rqbit',
    '--http-api-listen-addr', `0.0.0.0:${PORT}`,
    '--disable-dht', '--disable-dht-persistence', '--disable-upnp-port-forward', '--disable-lsd',
    '--listen-port', '6881',
  ];
  if (cfg.tier !== 'ootb') c.push('--peer-limit', String(EQUALIZED_LIMITS.connectionsPerTorrent));
  // Persistence options belong to `server start`, not the global options.
  c.push('server', 'start', '--persistence-location', '/state/session', '--fastresume', '/data');
  return c;
}

class Api implements ClientApi {
  constructor(private base: string) {}

  private req(path: string, init: RequestInit = {}) {
    return http(`${this.base}${path}`, { ...init, headers: { authorization: AUTH, ...(init.headers ?? {}) } });
  }

  async version() {
    const root = (await (await this.req('/')).json()) as Record<string, unknown>;
    return { rqbit: String(root.version ?? JSON.stringify(root)) };
  }

  async effectiveSettings() {
    return { note: 'rqbit takes its settings as command-line flags; see the run record.' };
  }

  async add(torrent: Uint8Array, name: string, savePath: string, multiFile: boolean) {
    // An explicit output_folder is used as-is: rqbit adds the torrent-name subfolder only to
    // its default folder. Name it ourselves so the layout matches the other clients.
    const output_folder = multiFile ? `${savePath}/${name}` : savePath;
    const q = new URLSearchParams({ overwrite: 'true', output_folder });
    await this.req(`/torrents?${q}`, { method: 'POST', body: torrent, headers: { 'content-type': 'application/x-bittorrent' } });
  }

  async status(): Promise<TorrentStatus[]> {
    // One call for every torrent's stats, so polling costs the same at 10 or 10,000.
    const list = (await (await this.req('/torrents?with_stats=true')).json()) as {
      torrents: Array<{ id: number; name: string; stats?: Record<string, unknown> }>;
    };
    const out: TorrentStatus[] = [];
    for (const t of list.torrents) {
      const s = t.stats;
      if (!s) throw new Error(`rqbit listed ${t.name} without stats (with_stats=true)`);
      const total = Number(s.total_bytes);
      const done = Number(s.progress_bytes);
      const live = s.live as { snapshot?: { peer_stats?: { live?: number } } } | null;
      let state: TorrentState = 'other';
      if (s.error) state = 'error';
      else if (s.state === 'initializing') state = 'checking';
      else if (s.state === 'paused') state = 'paused';
      else if (s.state === 'live') state = s.finished ? 'seeding' : 'downloading';
      out.push({
        name: t.name,
        progress: total ? done / total : 0,
        state,
        peers: live?.snapshot?.peer_stats?.live,
        error: s.error ? String(s.error) : undefined,
      });
    }
    return out;
  }

  async listForLatency() {
    // With live status, which the other clients' lists include.
    return (await (await this.req('/torrents?with_stats=true')).arrayBuffer()).byteLength;
  }

  async recheck() {
    throw new Error('rqbit has no recheck call in its API');
  }

  close() {}
}

export const rqbit: ClientDef = {
  id: 'rqbit',
  name: 'rqbit',
  image: 'apitorrent-bench/rqbit',
  support: { utp: false, encryption: false, v2: false, hybrid: true, recheck: false },

  async prepare(_stateDir: string, cfg: ClientConfig): Promise<StartSpec> {
    return {
      cmd: cmd(cfg),
      env: { RQBIT_HTTP_BASIC_AUTH_USERPASS: `${USER}:${PASSWORD}` },
      stopSignal: 'SIGINT',
    };
  },

  async init(host: string, _stateDir: string, cfg: ClientConfig) {
    const api = new Api(`http://${host}:${PORT}`);
    await waitFor('rqbit API', 120, () => api.version(), 50);
    return { cfg };
  },

  async connect(host: string) {
    const api = new Api(`http://${host}:${PORT}`);
    await waitFor('rqbit API', 120, () => api.version(), 20);
    return api;
  },
};
