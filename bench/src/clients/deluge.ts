// deluged through its own RPC (TLS, rencode), the API Deluge's UIs and tools use.
// Settings are written to core.conf before the daemon starts; Deluge fills in its
// defaults for the rest. Deluge has no uTP switch, so its transport cells rely on the
// router (as every client's do).

import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DelugeRpc } from '../proto/deluge-rpc';
import { encode, type RValue } from '../proto/rencode';
import { log, sleep, waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, StartSpec, TorrentState, TorrentStatus } from './types';
import { b64, EQUALIZED_LIMITS } from './types';

const PORT = 58846;
const USER = 'bench';
const PASSWORD = 'bench-password-not-secret-isolated-network';

function coreConf(cfg: ClientConfig): Record<string, unknown> {
  const c: Record<string, unknown> = {
    allow_remote: true,
    daemon_port: PORT,
    download_location: '/data',
    listen_ports: [6881, 6881],
    random_port: false,
    dht: false,
    upnp: false,
    natpmp: false,
    lsd: false,
    utpex: false,
    new_release_check: false,
    stop_seed_at_ratio: false,
    remove_seed_at_ratio: false,
  };
  if (cfg.tier !== 'ootb') {
    Object.assign(c, {
      max_connections_global: EQUALIZED_LIMITS.connectionsGlobal,
      max_connections_per_torrent: EQUALIZED_LIMITS.connectionsPerTorrent,
      max_upload_slots_global: EQUALIZED_LIMITS.uploadSlotsGlobal,
      max_upload_slots_per_torrent: EQUALIZED_LIMITS.uploadSlotsPerTorrent,
      max_active_limit: -1,
      max_active_downloading: -1,
      max_active_seeding: -1,
      pre_allocate_storage: false,
    });
    // 0: forced, 1: enabled, 2: disabled
    if (cfg.encryption !== 'default') {
      const policy = { off: 2, required: 0 }[cfg.encryption];
      c.enc_in_policy = policy;
      c.enc_out_policy = policy;
    }
  }
  return c;
}

const STATES: Record<string, TorrentState> = {
  Checking: 'checking',
  Allocating: 'checking',
  Downloading: 'downloading',
  Seeding: 'seeding',
  Paused: 'paused',
  Queued: 'queued',
  Error: 'error',
  Moving: 'other',
};

const LIST_KEYS = ['name', 'hash', 'state', 'total_size', 'progress', 'download_payload_rate', 'upload_payload_rate', 'num_peers', 'num_seeds'];

/**
 * How long a core.get_torrents_status call may go unanswered before we ask again: the
 * harness's own status poll interval with more than 1,000 torrents (runner.ts waitSeeding).
 */
const STATUS_ASK_AGAIN_MS = 2000;

/** Exported for tests. */
export class Api implements ClientApi {
  private ids = new Map<string, string>();
  /** Unanswered core.get_torrents_status calls, with the key list each asked for. */
  private unanswered = new Map<Promise<RValue>, string>();
  constructor(
    private rpc: Pick<DelugeRpc, 'call' | 'close'>,
    private askAgainMs = STATUS_ASK_AGAIN_MS,
  ) {}

  /**
   * core.get_torrents_status for every torrent. Deluge answers it when libtorrent posts the
   * state-update alert the call asks for (torrentmanager.torrents_status_update), or at once
   * from its cache within 1.5 s of the last alert; each alert answers the oldest waiting call.
   * With thousands of torrents announcing at once, libtorrent's alert queue (Deluge sets
   * 10,000) can overflow and drop that alert. The call then waits for a later call's alert,
   * and from then on every alert answers the call before the one that asked for it. Deluge's
   * own UIs keep polling, so they get answers. We do the same: after 2 s without an answer
   * we ask again, and take the first answer to any of our waiting calls (each is built when
   * its alert arrives, so it is as fresh as an answer to the newest call). If that answer has
   * another call's keys, we ask again at once, and Deluge answers from its cache.
   */
  private async torrentsStatus(keys: string[]): Promise<RValue> {
    const k = keys.join();
    const ask = () => {
      const p = this.rpc.call('core.get_torrents_status', [{}, keys]);
      this.unanswered.set(p, k);
      p.then(
        () => this.unanswered.delete(p),
        () => this.unanswered.delete(p),
      );
    };
    ask();
    for (let waited = 0; ; ) {
      const answers = [...this.unanswered].map(([p, pk]) => p.then(v => ({ v, pk })));
      const r = await Promise.race([...answers, sleep(this.askAgainMs).then(() => undefined)]);
      if (r?.pk === k) return r.v;
      if (r === undefined) {
        waited += this.askAgainMs;
        log(`deluge: core.get_torrents_status unanswered after ${waited / 1000} s; asking again`);
      } else {
        log('deluge: core.get_torrents_status answered an earlier call with other keys; asking again');
      }
      ask();
    }
  }

  async version() {
    return {
      deluge: String(await this.rpc.call('daemon.info')),
      libtorrent: String(await this.rpc.call('core.get_libtorrent_version')),
    };
  }

  effectiveSettings() {
    return this.rpc.call('core.get_config');
  }

  async add(torrent: Uint8Array, name: string, savePath: string) {
    const id = await this.rpc.call('core.add_torrent_file', [`${name}.torrent`, b64(torrent), { download_location: savePath }]);
    if (typeof id !== 'string') throw new Error(`deluge refused ${name}: ${String(id)}`);
    this.ids.set(name, id);
  }

  async status(): Promise<TorrentStatus[]> {
    const r = (await this.torrentsStatus(['name', 'progress', 'state', 'num_peers', 'num_seeds', 'message'])) as Record<
      string,
      Record<string, RValue>
    >;
    return Object.entries(r).map(([id, t]) => {
      this.ids.set(String(t.name), id);
      return {
        name: String(t.name),
        progress: Number(t.progress) / 100,
        state: STATES[String(t.state)] ?? 'other',
        peers: Number(t.num_peers ?? 0) + Number(t.num_seeds ?? 0),
        error: String(t.state) === 'Error' ? String(t.message) : undefined,
      };
    });
  }

  async listForLatency() {
    const r = await this.torrentsStatus(LIST_KEYS);
    return encode(r).length;
  }

  async recheck(name: string) {
    if (!this.ids.has(name)) await this.status();
    const id = this.ids.get(name);
    if (!id) throw new Error(`deluge has no torrent ${name}`);
    await this.rpc.call('core.force_recheck', [[id]]);
  }

  close() {
    this.rpc.close();
  }
}

async function open(host: string, stateDir: string): Promise<Api> {
  const certFile = join(stateDir, 'ssl', 'daemon.cert');
  const cert = await waitFor('deluged certificate', 120, async () => (existsSync(certFile) ? readFileSync(certFile, 'utf8') : undefined));
  return waitFor(
    'deluged RPC',
    120,
    async () => {
      const rpc = await DelugeRpc.connect(host, PORT, cert);
      try {
        await rpc.call('daemon.login', [USER, PASSWORD], { client_version: '2.2.0' });
      } catch (e) {
        rpc.close();
        throw e;
      }
      return new Api(rpc);
    },
    20,
  );
}

export const deluge: ClientDef = {
  id: 'deluge',
  name: 'Deluge',
  image: 'apitorrent-bench/deluge',
  support: { utp: true, encryption: true, v2: true, hybrid: true, recheck: true },

  async prepare(stateDir: string, cfg: ClientConfig): Promise<StartSpec> {
    mkdirSync(stateDir, { recursive: true });
    writeFileSync(join(stateDir, 'auth'), `${USER}:${PASSWORD}:10\n`, { mode: 0o600 });
    writeFileSync(join(stateDir, 'core.conf'), `{\n    "file": 1,\n    "format": 1\n}${JSON.stringify(coreConf(cfg), null, 4)}`);
    return {};
  },

  async init(host: string, stateDir: string, cfg: ClientConfig) {
    const api = await open(host, stateDir);
    api.close();
    return { cfg };
  },

  connect(host: string, stateDir: string) {
    return open(host, stateDir);
  },
};
