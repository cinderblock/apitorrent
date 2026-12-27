// apitorrentd through its HTTP API (/api/v1), signed in with an API token.
//
// Isolation flags: --no-dht --no-lsd --no-update-check on the command line; UPnP and
// NAT-PMP off in its settings. PEX has no switch; the benchmark torrents are private,
// which turns it off. Plugins run as shipped (first-party plugins are offered, not
// approved, so none runs). The equalized limits are set through the settings API and
// each torrent's limits.

import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, PeerStatus, StartSpec, TorrentState, TorrentStatus } from './types';
import { b64, EQUALIZED_LIMITS, http } from './types';

const PORT = 8742;
const USER = 'bench';
const PASSWORD = 'bench-password-not-secret-isolated-network';

function flags(cfg: ClientConfig, host: string): string[] {
  const f = [
    '/opt/client/bin/apitorrentd',
    '--data-dir', '/state',
    '--download-dir', '/data',
    '--api', `0.0.0.0:${PORT}`,
    '--allow-insecure-lan',
    '--public-host', host,
    '--peer-listen', '0.0.0.0:6881',
    '--no-dht', '--no-lsd', '--no-update-check',
    '--passwords', 'fallback',
    '--write-setup-token',
  ];
  if (cfg.tier !== 'ootb') {
    if (cfg.transport === 'tcp') f.push('--no-utp');
    if (cfg.encryption === 'off') f.push('--encryption', 'disabled');
    if (cfg.encryption === 'required') f.push('--encryption', 'required');
  }
  if (cfg.utpToTcp) f.push('--utp-to-tcp');
  if (cfg.utpAckEvery !== undefined) f.push('--utp-ack-every', `${cfg.utpAckEvery}`);
  return f;
}

const STATES: Record<string, TorrentState> = {
  metadata: 'checking',
  checking: 'checking',
  downloading: 'downloading',
  seeding: 'seeding',
  paused: 'paused',
  queued: 'queued',
  error: 'error',
};

interface Summary {
  id: string;
  name: string;
  state: string;
  progress: number;
  peers: number;
  error?: string | null;
}

class Api implements ClientApi {
  private ids = new Map<string, string>();
  constructor(
    private base: string,
    private token: string,
    private cfg: ClientConfig,
  ) {}

  private req(path: string, init: RequestInit = {}) {
    return http(`${this.base}${path}`, {
      ...init,
      headers: { authorization: `Bearer ${this.token}`, 'content-type': 'application/json', ...(init.headers ?? {}) },
    });
  }

  async version() {
    const info = (await (await this.req('/info')).json()) as Record<string, unknown>;
    return { apitorrent: String(info.version ?? JSON.stringify(info)) };
  }

  async effectiveSettings() {
    return (await this.req('/settings')).json();
  }

  async add(torrent: Uint8Array, name: string, savePath: string) {
    const res = await this.req('/torrents', {
      method: 'POST',
      body: JSON.stringify({ source: { kind: 'torrentFile', data: b64(torrent) }, savePath }),
    });
    const { id } = (await res.json()) as { id: string };
    this.ids.set(name, id);
  }

  async equalize(name: string) {
    const id = this.ids.get(name);
    if (!id) throw new Error(`no id for ${name}`);
    if (this.cfg.tier !== 'ootb') {
      await this.req(`/torrents/${id}/limits`, {
        method: 'PUT',
        body: JSON.stringify({
          downloadRate: 0,
          uploadRate: 0,
          maxConnections: EQUALIZED_LIMITS.connectionsPerTorrent,
          uploadSlots: EQUALIZED_LIMITS.uploadSlotsPerTorrent,
        }),
      });
    }
  }

  private async list(): Promise<Summary[]> {
    const body = (await (await this.req('/torrents')).json()) as Summary[] | { torrents: Summary[] };
    return Array.isArray(body) ? body : body.torrents;
  }

  async status(): Promise<TorrentStatus[]> {
    return (await this.list()).map(t => {
      this.ids.set(t.name, t.id);
      return {
        name: t.name,
        progress: t.progress,
        state: STATES[t.state] ?? 'other',
        peers: t.peers,
        error: t.error ?? undefined,
      };
    });
  }

  async listForLatency() {
    return (await (await this.req('/torrents')).arrayBuffer()).byteLength;
  }

  async recheck(name: string) {
    if (!this.ids.has(name)) await this.status();
    const id = this.ids.get(name);
    if (!id) throw new Error(`apitorrent has no torrent ${name}`);
    await this.req(`/torrents/${id}/recheck`, { method: 'POST' });
  }

  async peers(name: string): Promise<PeerStatus[]> {
    const id = this.ids.get(name);
    if (!id) throw new Error(`apitorrent has no torrent ${name}`);
    const { peers } = (await (await this.req(`/torrents/${id}`)).json()) as {
      peers: { address: string; flags: string; downloadRate: number; downloaded: number }[];
    };
    return peers.map(p => ({
      address: p.address,
      transport: p.flags.includes('U') ? 'utp' : 'tcp',
      unchoked: !p.flags.includes('c'),
      down: p.downloadRate,
      downloaded: p.downloaded,
    }));
  }

  close() {}
}

export const apitorrent: ClientDef = {
  id: 'apitorrent',
  name: 'apitorrent',
  image: 'apitorrent-bench/apitorrent',
  support: { utp: true, encryption: true, v2: true, hybrid: true, recheck: true },

  async prepare(_stateDir: string, cfg: ClientConfig, host: string): Promise<StartSpec> {
    // Both ways round, so that what logging costs is the same.
    const env = cfg.utpToTcp === undefined ? undefined : { RUST_LOG: 'info,apitorrent_engine=debug' };
    return { cmd: flags(cfg, host), env };
  },

  async init(host: string, stateDir: string, cfg: ClientConfig) {
    const base = `http://${host}:${PORT}/api/v1`;
    const tokenFile = join(stateDir, 'setup-token');
    const setupToken = await waitFor('apitorrent setup token', 60, async () =>
      existsSync(tokenFile) ? readFileSync(tokenFile, 'utf8').trim() : undefined,
    );
    // The token is written before the API listens; /info answers without signing in.
    await waitFor('apitorrent API', 60, async () => (await http(`${base}/info`)) && true, 50);
    const setup = await http(`${base}/auth/setup/password`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ token: setupToken, username: USER, password: PASSWORD }),
    });
    const cookie = (setup.headers.getSetCookie?.() ?? [setup.headers.get('set-cookie') ?? ''])
      .map(c => c.split(';')[0])
      .join('; ');
    const created = (await (
      await http(`${base}/auth/tokens`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', cookie },
        body: JSON.stringify({ name: 'bench', scope: 'full' }),
      })
    ).json()) as { token: string };
    const api = new Api(base, created.token, cfg);
    const settings = (await api.effectiveSettings()) as Record<string, unknown>;
    settings.discovery = { dht: false, lsd: false, upnp: false, natpmp: false };
    if (cfg.tier !== 'ootb') settings.maxConnections = EQUALIZED_LIMITS.connectionsGlobal;
    await http(`${base}/settings`, {
      method: 'PUT',
      headers: { authorization: `Bearer ${created.token}`, 'content-type': 'application/json' },
      body: JSON.stringify(settings),
    });
    return { token: created.token, cfg };
  },

  async connect(host: string, _stateDir: string, meta: Record<string, unknown>) {
    const base = `http://${host}:${PORT}/api/v1`;
    const api = new Api(base, String(meta.token), meta.cfg as ClientConfig);
    await waitFor('apitorrent API', 120, async () => (await api.version()) && true, 20);
    return api;
  },
};
