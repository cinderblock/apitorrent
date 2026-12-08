// qBittorrent-nox through its Web API v2, signed in with a username and password.
// Settings go through /app/setPreferences, which applies and saves them.

import { mkdirSync, writeFileSync } from 'node:fs';
import { pbkdf2Sync, randomBytes } from 'node:crypto';
import { join } from 'node:path';
import { waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, ClientId, StartSpec, TorrentState, TorrentStatus } from './types';
import { EQUALIZED_LIMITS, http } from './types';

const PORT = 8080;
const USER = 'bench';
const PASSWORD = 'bench-password-not-secret-isolated-network';

/** qBittorrent's stored password: PBKDF2-HMAC-SHA512, 100,000 rounds, 16-byte salt. */
function passwordHash(password: string): string {
  const salt = randomBytes(16);
  const key = pbkdf2Sync(password, salt, 100_000, 64, 'sha512');
  return `@ByteArray(${salt.toString('base64')}:${key.toString('base64')})`;
}

const STATES: Record<string, TorrentState> = {
  checkingDL: 'checking', checkingUP: 'checking', checkingResumeData: 'checking', allocating: 'checking', metaDL: 'checking',
  downloading: 'downloading', stalledDL: 'downloading', forcedDL: 'downloading', forcedMetaDL: 'checking',
  uploading: 'seeding', stalledUP: 'seeding', forcedUP: 'seeding',
  queuedDL: 'queued', queuedUP: 'queued',
  pausedDL: 'paused', pausedUP: 'paused', stoppedDL: 'paused', stoppedUP: 'paused',
  error: 'error', missingFiles: 'error', moving: 'other', unknown: 'other',
};

function preferences(cfg: ClientConfig): Record<string, unknown> {
  const p: Record<string, unknown> = {
    dht: false,
    pex: false,
    lsd: false,
    upnp: false,
    listen_port: 6881,
    random_port: false,
    save_path: '/data',
    max_ratio_enabled: false,
    max_seeding_time_enabled: false,
    max_inactive_seeding_time_enabled: false,
    dl_limit: 0,
    up_limit: 0,
  };
  if (cfg.tier !== 'ootb') {
    Object.assign(p, {
      max_connec: EQUALIZED_LIMITS.connectionsGlobal,
      max_connec_per_torrent: EQUALIZED_LIMITS.connectionsPerTorrent,
      max_uploads: EQUALIZED_LIMITS.uploadSlotsGlobal,
      max_uploads_per_torrent: EQUALIZED_LIMITS.uploadSlotsPerTorrent,
      queueing_enabled: false,
      preallocate_all: false,
    });
    // 0: TCP and uTP, 1: TCP, 2: uTP
    p.bittorrent_protocol = { default: 0, tcp: 1, utp: 2 }[cfg.transport];
    // 0: prefer encryption, 1: require, 2: disable
    if (cfg.encryption !== 'default') p.encryption = { off: 2, required: 1 }[cfg.encryption];
  }
  return p;
}

class Api implements ClientApi {
  private hashes = new Map<string, string>();
  constructor(
    private base: string,
    private cookie: string,
  ) {}

  private req(path: string, init: RequestInit = {}) {
    return http(`${this.base}/api/v2${path}`, { ...init, headers: { cookie: this.cookie, ...(init.headers ?? {}) } });
  }

  static async login(base: string): Promise<Api> {
    const res = await http(`${base}/api/v2/auth/login`, {
      method: 'POST',
      body: new URLSearchParams({ username: USER, password: PASSWORD }),
    });
    const sid = (res.headers.getSetCookie?.() ?? [res.headers.get('set-cookie') ?? ''])
      .map(c => c.split(';')[0])
      // qBittorrent 5 names the cookie QBT_SID_<port>; older versions call it SID.
      .find(c => c !== undefined && /^(QBT_SID_\d+|SID)=/.test(c));
    if (!sid) throw new Error(`qBittorrent login gave no session cookie: ${await res.text()}`);
    return new Api(base, sid);
  }

  async version() {
    const app = await (await this.req('/app/version')).text();
    const build = (await (await this.req('/app/buildInfo')).json()) as Record<string, string>;
    return { qbittorrent: app, ...Object.fromEntries(Object.entries(build).map(([k, v]) => [k, String(v)])) };
  }

  async effectiveSettings() {
    return (await this.req('/app/preferences')).json();
  }

  async setPreferences(p: Record<string, unknown>) {
    await this.req('/app/setPreferences', { method: 'POST', body: new URLSearchParams({ json: JSON.stringify(p) }) });
  }

  async add(torrent: Uint8Array, name: string, savePath: string) {
    const form = new FormData();
    form.append('torrents', new Blob([torrent], { type: 'application/x-bittorrent' }), `${name}.torrent`);
    form.append('savepath', savePath);
    form.append('autoTMM', 'false');
    form.append('stopped', 'false');
    form.append('paused', 'false');
    const body = await (await this.req('/torrents/add', { method: 'POST', body: form })).text();
    // qBittorrent 5.3 answers with counts as JSON; earlier versions with "Ok.".
    const ok = body.trim() === 'Ok.' || (body.trim().startsWith('{') && (JSON.parse(body) as { success_count?: number }).success_count === 1);
    if (!ok) throw new Error(`qBittorrent refused ${name}: ${body}`);
  }

  async status(): Promise<TorrentStatus[]> {
    const list = (await (await this.req('/torrents/info')).json()) as Array<Record<string, unknown>>;
    return list.map(t => {
      this.hashes.set(String(t.name), String(t.hash));
      return {
        name: String(t.name),
        progress: Number(t.progress),
        state: STATES[String(t.state)] ?? 'other',
        peers: Number(t.num_seeds ?? 0) + Number(t.num_leechs ?? 0),
      };
    });
  }

  async listForLatency() {
    return (await (await this.req('/torrents/info')).arrayBuffer()).byteLength;
  }

  async recheck(name: string) {
    if (!this.hashes.has(name)) await this.status();
    const hash = this.hashes.get(name);
    if (!hash) throw new Error(`qBittorrent has no torrent ${name}`);
    await this.req('/torrents/recheck', { method: 'POST', body: new URLSearchParams({ hashes: hash }) });
  }

  close() {}
}

function def(id: ClientId, name: string, image: string): ClientDef {
  return {
    id,
    name,
    image,
    support: { utp: true, encryption: true, v2: true, hybrid: true, recheck: true },

    async prepare(stateDir: string): Promise<StartSpec> {
      const dir = join(stateDir, 'qBittorrent', 'config');
      mkdirSync(dir, { recursive: true });
      writeFileSync(
        join(dir, 'qBittorrent.conf'),
        [
          '[LegalNotice]',
          'Accepted=true',
          '',
          '[Preferences]',
          `WebUI\\Port=${PORT}`,
          'WebUI\\Address=*',
          `WebUI\\Username=${USER}`,
          `WebUI\\Password_PBKDF2="${passwordHash(PASSWORD)}"`,
          'WebUI\\HostHeaderValidation=false',
          'General\\Locale=en',
          '',
        ].join('\n'),
      );
      return {};
    },

    async init(host: string, _stateDir: string, cfg: ClientConfig) {
      const base = `http://${host}:${PORT}`;
      const api = await waitFor('qBittorrent Web API', 120, () => Api.login(base), 50);
      await api.setPreferences(preferences(cfg));
      return { cfg };
    },

    async connect(host: string) {
      const base = `http://${host}:${PORT}`;
      return waitFor('qBittorrent Web API', 120, () => Api.login(base), 20);
    },
  };
}

export const qbittorrent = def('qbittorrent', 'qBittorrent', 'apitorrent-bench/qbittorrent');
export const qbittorrentLt12 = def('qbittorrent-lt12', 'qBittorrent (libtorrent 1.2)', 'apitorrent-bench/qbittorrent-lt12');
