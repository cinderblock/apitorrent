// rTorrent through XML-RPC over SCGI (the interface ruTorrent and Flood use), on the
// management network only. Settings are in rtorrent.rc, written before it starts.
// uTP and BitTorrent v2 aren't measured for rTorrent: the tested version doesn't offer
// them (reported as "not tested in this version").

import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { Base64, xcall, type XValue } from '../proto/xmlrpc';
import { waitFor } from '../util';
import type { ClientApi, ClientConfig, ClientDef, StartSpec, TorrentState, TorrentStatus } from './types';
import { EQUALIZED_LIMITS } from './types';

const PORT = 5000;

function rc(cfg: ClientConfig): string {
  const lines = [
    'directory.default.set = /data',
    'session.path.set = /state/session',
    // rTorrent 0.16 names (0.9's network.port_range.set and .port_random.set are gone).
    'network.listen.port.range.set = 6881-6881',
    'network.listen.port.random.set = no',
    `network.scgi.open_port = 0.0.0.0:${PORT}`,
    'network.xmlrpc.size_limit.set = 64M',
    'dht.mode.set = disable',
    'protocol.pex.set = no',
    'system.daemon.set = true',
  ];
  if (cfg.tier !== 'ootb') {
    lines.push(
      `throttle.max_peers.normal.set = ${EQUALIZED_LIMITS.connectionsPerTorrent}`,
      `throttle.max_peers.seed.set = ${EQUALIZED_LIMITS.connectionsPerTorrent}`,
      `throttle.max_uploads.set = ${EQUALIZED_LIMITS.uploadSlotsPerTorrent}`,
      `throttle.max_uploads.global.set = ${EQUALIZED_LIMITS.uploadSlotsGlobal}`,
      `network.max_open_sockets.set = ${EQUALIZED_LIMITS.connectionsGlobal}`,
      'system.file.allocate.set = 0',
    );
    // rTorrent's default is no encryption, which is the "off" cell.
    if (cfg.encryption === 'required') lines.push('protocol.encryption.set = allow_incoming,try_outgoing,require,require_RC4');
  }
  return `${lines.join('\n')}\n`;
}

const FIELDS = ['d.name=', 'd.completed_bytes=', 'd.size_bytes=', 'd.state=', 'd.hashing=', 'd.complete=', 'd.peers_connected=', 'd.message=', 'd.hash='];
const LIST_FIELDS = ['d.name=', 'd.hash=', 'd.state=', 'd.size_bytes=', 'd.completed_bytes=', 'd.down.rate=', 'd.up.rate=', 'd.peers_connected='];

class Api implements ClientApi {
  private hashes = new Map<string, string>();
  constructor(private host: string) {}

  private async x(method: string, params: Array<XValue | Base64> = []) {
    return (await xcall(this.host, PORT, method, params)).value;
  }

  async version() {
    return {
      rtorrent: String(await this.x('system.client_version')),
      libtorrent: String(await this.x('system.library_version')),
    };
  }

  async effectiveSettings() {
    const out: Record<string, unknown> = {};
    for (const m of [
      'throttle.max_peers.normal', 'throttle.max_peers.seed', 'throttle.max_uploads', 'throttle.max_uploads.global',
      'throttle.max_downloads.global', 'network.max_open_sockets', 'network.max_open_files', 'pieces.memory.max',
      'system.file.allocate', 'protocol.pex', 'dht.port', 'network.listen.port.range', 'throttle.global_down.max_rate',
      'throttle.global_up.max_rate', 'pieces.hash.on_completion', 'protocol.encryption',
    ]) {
      try {
        out[m] = await this.x(m, ['']);
      } catch (e) {
        out[m] = `error: ${String(e)}`;
      }
    }
    return out;
  }

  async add(torrent: Uint8Array, name: string, savePath: string) {
    await this.x('load.raw_start', ['', new Base64(torrent), `d.directory.set=${savePath}`]);
    await waitFor(`rTorrent to load ${name}`, 60, async () => ((await this.status()).some(t => t.name === name) ? true : undefined));
  }

  private async rows(fields: string[]) {
    return (await this.x('d.multicall2', ['', 'main', ...fields])) as XValue[][];
  }

  async status(): Promise<TorrentStatus[]> {
    return (await this.rows(FIELDS)).map(r => {
      const [name, done, size, state, hashing, complete, peers, message, hash] = r as [string, number, number, number, number, number, number, string, string];
      this.hashes.set(name, hash);
      let s: TorrentState;
      if (hashing) s = 'checking';
      else if (!state) s = 'paused';
      else s = complete ? 'seeding' : 'downloading';
      return { name, progress: size ? done / size : 0, state: s, peers, error: message || undefined };
    });
  }

  async listForLatency() {
    return (await xcall(this.host, PORT, 'd.multicall2', ['', 'main', ...LIST_FIELDS])).bytes;
  }

  async recheck(name: string) {
    if (!this.hashes.has(name)) await this.status();
    const hash = this.hashes.get(name);
    if (!hash) throw new Error(`rTorrent has no torrent ${name}`);
    await this.x('d.check_hash', [hash]);
  }

  close() {}
}

export const rtorrent: ClientDef = {
  id: 'rtorrent',
  name: 'rTorrent',
  image: 'apitorrent-bench/rtorrent',
  support: { utp: false, encryption: true, v2: false, hybrid: true, recheck: true },

  async prepare(stateDir: string, cfg: ClientConfig): Promise<StartSpec> {
    mkdirSync(join(stateDir, 'session'), { recursive: true });
    writeFileSync(join(stateDir, 'rtorrent.rc'), rc(cfg));
    return {};
  },

  async init(host: string, _stateDir: string, cfg: ClientConfig) {
    const api = new Api(host);
    await waitFor('rTorrent SCGI', 120, () => api.version(), 50);
    return { cfg };
  },

  async connect(host: string) {
    const api = new Api(host);
    await waitFor('rTorrent SCGI', 120, () => api.version(), 20);
    return api;
  },
};
