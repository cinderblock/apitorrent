// One run of one cell: tracker, router, reference peers and the client under test are set
// up from scratch, measured from outside, checked, and torn down. Anything unexpected
// throws; the suite records the failure with the containers' logs and moves on.

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { client } from './clients';
import type { ClientApi, ClientConfig, ClientDef, ClientId, PeerStatus, StartSpec, TorrentStatus } from './clients/types';
import {
  type CgroupStat,
  cpuState,
  cpuUsageUsec,
  hostLoad,
  procIo,
  readCgroup,
  readCgroupFinal,
  residentBytes,
  type Sample,
  Sampler,
} from './collect';
import { benchDir, type Host, MGMT_NETWORK } from './config';
import {
  type Container,
  containerLogs,
  exec,
  logLines,
  removeAllLabelled,
  removeContainer,
  startContainer,
  stopContainer,
  stopGracefully,
  whileRunning,
} from './docker';
import { announceHashes, type Fixture, loadFixture, verifyDownload } from './fixtures';
import { type Cell, cutLink, type Flow, type Peer, rttMs } from './matrix';
import { bt0Counters, DataPlane, type FirewallSpec, type NodeLink, nsenter, TRACKER_IP, TRACKER_PORT } from './net';
import { GiB, isoNow, log, mono, run, sha256Hex, sleep, stableJson, waitFor } from './util';
import { type FlowSecond, flowSeconds } from './yielding';

/** A run is tainted (and retried) past these. */
export const TAINT = {
  /** Mean CPU on the client's cores from anything outside its cgroup, % of those cores. */
  outsidePct: 10,
  /** Mean CPU on the client's idle SMT siblings, %. */
  siblingsPct: 10,
  /** Mean cores kept busy by the rest of the host, on any of its CPUs. The build host idles at about 1. */
  hostCores: 4,
  /** Busiest reference-peer thread, % of a core (the plan's 75%). */
  refThreadPct: 75,
};

const CUT_MGMT = '10.78.0.10';
const CUT_IP = '10.77.1.10';
const refMgmt = (i: number) => `10.78.0.${20 + i}`;
const refIp = (i: number) => `10.77.2.${10 + i}`;
const FLOW_IP = '10.77.2.200';

/**
 * Reference peers: equalized limits. Their encryption follows the cell, so the whole swarm
 * shares one policy: with the client under test refusing encrypted peers and a reference
 * preferring encryption, the handshake fails (libtorrent closes uTP with `protocol_blocked`)
 * and the run measures handshake recovery instead. In seed cells their transport follows the
 * cell too (see `seedTransport` in matrix.ts); elsewhere they keep the default transport.
 */
const refCfg = (cell: Cell): ClientConfig => ({
  tier: 'reference',
  transport: cell.kind === 'seed' ? cell.cfg.transport : 'default',
  encryption: cell.cfg.encryption,
  ...(cell.seederSlots === undefined ? {} : { uploadSlots: cell.seederSlots }),
});

/** What apitorrent logs about moving a peer from uTP to TCP. */
const MOVE_LOG = /a window seems to hold this uTP download back|tried TCP|no TCP connection; the peer stays|the open TCP connection failed|a peer that moved to TCP closed/;

export interface Ctx {
  host: Host;
  /** image tag -> image ID, fixed for the suite. */
  images: Record<string, string>;
}

export interface RunRecord {
  cellId: string;
  cell: Cell;
  round: number;
  attempt: number;
  status: 'ok' | 'failed';
  error?: string;
  /** Why the run was tainted (empty: clean). */
  tainted: string[];
  startedAt: string;
  finishedAt?: string;
  image: string;
  versions?: Record<string, string>;
  refs?: Array<{ client: ClientId; image: string; versions: Record<string, string> }>;
  settings?: unknown;
  /** Seconds. t0 is the first add (downloads, seeding) or the recheck call. */
  timings: Record<string, number>;
  bytes: Record<string, number>;
  router?: Record<string, { packets: number; bytes: number }>;
  cgroup?: { start: CgroupStat; end: CgroupStat; final: Record<string, unknown> };
  procIo?: { start: Record<string, number>; end: Record<string, number> };
  peaks: Record<string, number>;
  /** Sampler time of t0, so samples (seconds since sampler start) line up with timings. */
  sampleT0?: number;
  samples?: Sample[];
  latencyMs?: number[];
  latencyBytes?: number;
  /** Seeding: how long each of the seeder's status calls took during the transfer (timeouts left out). */
  statusMs?: number[];
  /** `utpToTcp` cells: each peer about once a second, `t` in seconds from t0. */
  peerSamples?: { t: number; peers: PeerStatus[] }[];
  /** `flow` cells: the competing download's rate, second by second, `t` in seconds from t0. */
  flowSamples?: FlowSecond[];
  /** `utpToTcp` cells: what the client logged about moving peers. */
  moves?: string[];
  idle?: Record<string, unknown>;
  hostState: Record<string, unknown>;
  logs?: Record<string, string>;
}

// --- helpers -------------------------------------------------------------------------

/** An API call that got no answer in time (AbortSignal.timeout, or the Deluge RPC timeout), however wrapped. */
function isTimeout(e: unknown): boolean {
  for (let c = e; c instanceof Error || c instanceof DOMException; c = (c as Error).cause) {
    if (c.name === 'TimeoutError') return true;
  }
  return false;
}

async function dropCaches(): Promise<void> {
  await run(['sync']);
  writeFileSync('/proc/sys/vm/drop_caches', '3');
}

function emptyDir(path: string): void {
  rmSync(path, { recursive: true, force: true });
  mkdirSync(path, { recursive: true });
}

async function copyTree(from: string, to: string): Promise<void> {
  mkdirSync(to, { recursive: true });
  await run(['cp', '-a', `${from}/.`, to]);
}

/** One copy of a payload in RAM, shared by reference seeders. */
async function ramPayload(ctx: Ctx, f: Fixture): Promise<string> {
  const dir = join(ctx.host.ram, f.id);
  const marker = join(ctx.host.ram, `${f.id}.complete`);
  if (existsSync(marker)) return dir;
  log(`staging ${f.id} in RAM for reference seeders`);
  emptyDir(dir);
  await copyTree(f.payloadDir, dir);
  writeFileSync(marker, isoNow());
  return dir;
}

const allDone = (st: TorrentStatus[], n: number) =>
  st.length === n && st.every(t => t.progress >= 1 && t.state !== 'checking' && t.state !== 'error');

function checkErrors(who: string, st: TorrentStatus[]): void {
  const bad = st.filter(t => t.state === 'error');
  if (bad.length) throw new Error(`${who}: torrent error: ${bad.map(t => `${t.name}: ${t.error ?? '?'}`).join('; ')}`);
}

/**
 * Waits for every torrent to be complete and seeding (data already in place). After an
 * add, a client that didn't check existing files gets one explicit recheck (`nudge`); a
 * restart is never nudged, so it's measured as the client does it.
 */
async function waitSeeding(who: string, api: ClientApi, names: string[], timeoutS: number, nudge = true): Promise<number> {
  const t0 = mono();
  let nudged = !nudge;
  for (;;) {
    const st = await api.status();
    checkErrors(who, st);
    if (allDone(st, names.length)) return mono() - t0;
    if (!nudged && mono() - t0 > 15) {
      nudged = true;
      for (const t of st) {
        if (t.progress < 1 && t.state !== 'checking' && t.state !== 'queued') await api.recheck(t.name);
      }
    }
    if (mono() - t0 > timeoutS) {
      throw new Error(`${who}: not seeding after ${timeoutS} s: ${JSON.stringify(st.slice(0, 5))}`);
    }
    await sleep(names.length > 1000 ? 2000 : 250);
  }
}

/**
 * Adds every torrent of a fixture, one call at a time, and returns once the client lists
 * them all. Per-torrent equalized settings (where a client has no global default for them)
 * go in afterwards, so they aren't part of the add.
 */
async function addAll(api: ClientApi, f: Fixture, savePath: string): Promise<void> {
  for (const t of f.torrents) {
    const multiFile = Object.keys(t.files).some(p => p.startsWith(`${t.name}/`));
    await api.add(readFileSync(t.torrentFile), t.name, savePath, multiFile);
  }
  const n = f.torrents.length;
  await waitFor(`the client to list all ${n} torrents`, Math.max(60, n / 10), async () => ((await api.status()).length >= n ? true : undefined));
  if (api.equalize) for (const t of f.torrents) await api.equalize(t.name);
}

function mean(xs: number[]): number {
  return xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0;
}

/** Downloads: the payload's own bytes over the link, for timeouts. */
function expectedS(cell: Cell, bytes: number): number {
  const mbit = cell.profile === 'P2' ? 200 : cell.profile === 'P3' ? 4000 : 1000;
  return (bytes * 8) / (mbit * 1e6);
}

// --- nodes -----------------------------------------------------------------------------

interface Template {
  stateDir: string;
  spec: StartSpec;
  meta: Record<string, unknown>;
}

/**
 * A client's state after its first start (credentials, settings in its own state), made
 * once per client, config, address, image and adapter source, and copied for each run.
 * The source is in the key because `prepare` and `init` write settings into the state: an
 * edited setting must not be served from an older template.
 */
/**
 * The adapter code that writes clients' settings, for template keys. All of it: adapters
 * share files (qBittorrent's serves both libtorrent builds) and helpers.
 */
function adapterSource(): string {
  const dir = join(benchDir(), 'src', 'clients');
  return sha256Hex(stableJson(readdirSync(dir).sort().map(f => [f, readFileSync(join(dir, f), 'utf8')])));
}

async function template(ctx: Ctx, id: ClientId, cfg: ClientConfig, mgmtIp: string): Promise<Template> {
  const def = client(id);
  const image = ctx.images[def.image];
  if (!image) throw new Error(`image ${def.image} isn't built`);
  const key = `${id}-${sha256Hex(stableJson({ cfg, mgmtIp, image, source: adapterSource() })).slice(0, 16)}`;
  const dir = join(ctx.host.work, 'templates', key);
  const stateDir = join(dir, 'state');
  const metaFile = join(dir, 'template.json');
  if (existsSync(metaFile)) {
    const t = JSON.parse(readFileSync(metaFile, 'utf8')) as Omit<Template, 'stateDir'>;
    return { stateDir, ...t };
  }
  log(`template ${key}: first start of ${def.name}`);
  emptyDir(stateDir);
  const spec = await def.prepare(stateDir, cfg, mgmtIp);
  const name = 'bench-template';
  await removeContainer(name);
  const c = await startContainer({
    name,
    image: def.image,
    cpus: ctx.host.cpus.aux,
    network: MGMT_NETWORK,
    ip: mgmtIp,
    binds: { [stateDir]: '/state' },
    tmpfs: { '/data': '1g' },
    env: spec.env,
    cmd: spec.cmd,
    stopSignal: spec.stopSignal,
  });
  try {
    DataPlane.markReady(c);
    const meta = await whileRunning(name, def.init(mgmtIp, stateDir, cfg));
    await stopContainer(name);
    writeFileSync(metaFile, JSON.stringify({ spec, meta }, null, 2));
    return { stateDir, spec, meta };
  } catch (e) {
    throw new Error(`template for ${def.name}: ${String(e)}\n--- logs ---\n${await containerLogs(name)}`);
  } finally {
    await removeContainer(name);
  }
}

type DataMount = { bind: string } | { tmpfs: string };

interface Node {
  name: string;
  def: ClientDef;
  cfg: ClientConfig;
  mgmtIp: string;
  ip: string;
  link: NodeLink;
  stateDir: string;
  tpl: Template;
  container: Container;
  api?: ClientApi;
  /** /data inside the container is this host path (ext4) or a tmpfs. */
  dataHost?: string;
}

interface NodeOpts {
  name: string;
  id: ClientId;
  cfg: ClientConfig;
  mgmtIp: string;
  ip: string;
  link: NodeLink;
  cpus: number[];
  data: DataMount;
  memory?: string;
  /** State to start from instead of the client's first-start template. */
  stateFrom?: string;
}

async function createNode(ctx: Ctx, runDir: string, o: NodeOpts): Promise<Node> {
  const def = client(o.id);
  const tpl = await template(ctx, o.id, o.cfg, o.mgmtIp);
  const stateDir = join(runDir, o.name, 'state');
  emptyDir(stateDir);
  await copyTree(o.stateFrom ?? tpl.stateDir, stateDir);
  const binds: Record<string, string> = { [stateDir]: '/state', [ctx.host.fixtures]: '/fixtures:ro' };
  const tmpfs: Record<string, string> = {};
  if ('bind' in o.data) binds[o.data.bind] = '/data';
  else tmpfs['/data'] = o.data.tmpfs;
  const container = await startContainer({
    name: o.name,
    image: def.image,
    cpus: o.cpus,
    network: MGMT_NETWORK,
    ip: o.mgmtIp,
    binds,
    tmpfs,
    env: tpl.spec.env,
    cmd: tpl.spec.cmd,
    stopSignal: tpl.spec.stopSignal,
    memory: o.memory,
  });
  return {
    name: o.name,
    def,
    cfg: o.cfg,
    mgmtIp: o.mgmtIp,
    ip: o.ip,
    link: o.link,
    stateDir,
    tpl,
    container,
    dataHost: 'bind' in o.data ? o.data.bind : undefined,
  };
}

/** Lets the client start and waits for its API; returns seconds from start to API-ready. */
async function readyNode(n: Node): Promise<number> {
  const t0 = mono();
  DataPlane.markReady(n.container);
  n.api = await whileRunning(n.name, n.def.connect(n.mgmtIp, n.stateDir, n.tpl.meta));
  return mono() - t0;
}

const apiOf = (n: Node) => {
  if (!n.api) throw new Error(`${n.name} isn't connected`);
  return n.api;
};

// --- the run -------------------------------------------------------------------------

class Run {
  readonly runDir: string;
  readonly cutData: string;
  plane?: DataPlane;
  readonly nodes: Node[] = [];
  readonly rec: RunRecord;
  fixture?: Fixture;

  constructor(
    readonly ctx: Ctx,
    readonly cell: Cell,
    round: number,
    attempt: number,
  ) {
    this.runDir = join(ctx.host.work, 'run');
    this.cutData = join(this.runDir, 'cut-data');
    this.rec = {
      cellId: cell.id,
      cell,
      round,
      attempt,
      status: 'failed',
      tainted: [],
      startedAt: isoNow(),
      image: ctx.images[client(cell.client).image] ?? '',
      timings: {},
      bytes: {},
      peaks: {},
      hostState: {},
    };
  }

  get cutCpus(): number[] {
    return this.cell.cores === 1 ? this.ctx.host.cpus.cutOne : this.ctx.host.cpus.cut;
  }

  private peerLink(p: Peer): NodeLink {
    return { up: { rateMbit: p.upMbit, oneWayMs: p.oneWayMs }, down: { rateMbit: p.downMbit, oneWayMs: p.oneWayMs } };
  }

  private get offloads(): boolean {
    return cutLink(this.cell.profile).offloads;
  }

  private maxRtt(): number {
    const peers = this.cell.peers.length ? this.cell.peers : [{ client: 'qbittorrent' as const, oneWayMs: 0 }];
    return Math.max(...peers.map(p => rttMs(this.cell.profile, p)));
  }

  /** Router, firewall and tracker. */
  async network(fw: FirewallSpec): Promise<void> {
    const aux = this.ctx.host.cpus.aux;
    this.plane = await DataPlane.create('bench-router', 'apitorrent-bench/base', aux);
    await this.plane.firewall(fw);
    // Debian's opentracker is built with a whitelist and refuses any other info hash. It
    // chroots into its rootdir before reading it, so the path is relative to that.
    const dir = join(this.runDir, 'tracker');
    emptyDir(dir);
    const hashes = (this.fixture?.torrents ?? []).flatMap(announceHashes);
    writeFileSync(join(dir, 'whitelist.txt'), hashes.map(h => `${h}\n`).join(''));
    writeFileSync(join(dir, 'opentracker.conf'), 'tracker.rootdir /tracker\ntracker.user _opentracker\naccess.whitelist whitelist.txt\n');
    const tracker = await startContainer({
      name: 'bench-tracker',
      image: 'apitorrent-bench/tracker',
      cpus: aux,
      network: 'none',
      binds: { [dir]: '/tracker:ro' },
    });
    await this.plane.attach(tracker, TRACKER_IP, { up: { oneWayMs: 0 }, down: { oneWayMs: 0 } }, this.offloads, this.maxRtt());
    DataPlane.markReady(tracker);
  }

  /**
   * Waits until the tracker lists `seeders` complete peers for every torrent, so the
   * client under test gets the reference peers from its first announce.
   */
  async announced(seeders: number, timeoutS = 60): Promise<void> {
    const f = must(this.fixture);
    for (const t of f.torrents) {
      const h = announceHashes(t)[0]!;
      const q = h.replace(/../g, '%$&');
      await waitFor(`${seeders} seeder(s) of ${t.name} on the tracker`, timeoutS, async () => {
        const body = await exec('bench-tracker', ['curl', '-sf', `http://127.0.0.1:${TRACKER_PORT}/scrape?info_hash=${q}`]);
        const m = /8:completei(\d+)e/.exec(body);
        if (!m) throw new Error(`tracker scrape: ${body}`);
        return Number(m[1]) >= seeders ? true : undefined;
      });
    }
  }

  /** The far end of the competing download: an iperf3 server, as far away as the first seeder. */
  async flowServer(): Promise<void> {
    const c = await startContainer({
      name: 'bench-flow',
      image: 'apitorrent-bench/controller',
      cpus: this.ctx.host.cpus.aux,
      network: 'none',
      entrypoint: 'sleep',
      cmd: ['infinity'],
    });
    await must(this.plane).attach(c, FLOW_IP, this.peerLink(this.cell.peers[0]!), this.offloads, this.maxRtt());
    await run(['docker', 'exec', c.name, 'iperf3', '-s', '-D']);
  }

  async attach(n: Node): Promise<void> {
    await must(this.plane).attach(n.container, n.ip, n.link, this.offloads, this.maxRtt());
  }

  async ref(i: number, p: Peer, data: DataMount): Promise<Node> {
    const n = await createNode(this.ctx, this.runDir, {
      name: `bench-ref${i}`,
      id: p.client,
      cfg: refCfg(this.cell),
      mgmtIp: refMgmt(i),
      ip: refIp(i),
      link: this.peerLink(p),
      cpus: this.ctx.host.cpus.aux,
      data,
    });
    this.nodes.push(n);
    await this.attach(n);
    await readyNode(n);
    return n;
  }

  async cut(stateFrom?: string): Promise<Node> {
    const c = this.cell;
    const link = cutLink(c.profile);
    const data: DataMount =
      c.storage === 'ext4'
        ? { bind: this.cutData }
        : { tmpfs: `${Math.ceil(((this.fixture?.totalBytes ?? 0) + 2 * GiB) / GiB)}g` };
    const n = await createNode(this.ctx, this.runDir, {
      name: 'bench-cut',
      id: c.client,
      cfg: c.cfg,
      mgmtIp: CUT_MGMT,
      ip: CUT_IP,
      link: { up: link.up, down: link.down },
      cpus: this.cutCpus,
      data,
      memory: c.memory,
      stateFrom,
    });
    this.nodes.push(n);
    return n;
  }

  /** Puts the fixture's payload into the client's /data (seeding, recheck, loaded). */
  async placePayload(n: Node): Promise<void> {
    const f = must(this.fixture);
    if (n.dataHost) await copyTree(f.payloadDir, n.dataHost);
    else await exec(n.name, ['cp', '-a', `/fixtures/${f.id}/payload/.`, '/data/']);
  }

  async versions(n: Node): Promise<Record<string, string>> {
    return apiOf(n).version();
  }

  async teardown(failed: boolean): Promise<void> {
    if (failed) {
      const logs: Record<string, string> = {};
      for (const n of this.nodes) logs[n.name] = await containerLogs(n.name);
      logs['bench-tracker'] = await containerLogs('bench-tracker');
      this.rec.logs = logs;
    }
    for (const n of this.nodes) n.api?.close();
    // Graceful stops, so clients that write state on exit don't leave half files behind.
    await Promise.all(this.nodes.map(n => stopContainer(n.name, 30).catch(() => undefined)));
    await removeAllLabelled();
    rmSync(this.runDir, { recursive: true, force: true });
  }

  /** `hostToT`: how long the rest of the host has to stay quiet, when that is past the timed part (an idle window, a stop). */
  taint(samples: Sample[], fromT: number, toT: number, hostToT = toT): void {
    const s = samples.filter(x => x.cg && x.t >= fromT && x.t <= toT);
    const outside = mean(s.map(x => x.outsideCutPct ?? 0));
    const siblings = mean(s.map(x => x.siblingsPct ?? 0));
    const busiest = s.reduce<Sample | undefined>((b, x) => ((x.refMaxThreadPct ?? 0) > (b?.refMaxThreadPct ?? 0) ? x : b), undefined);
    const refMax = busiest?.refMaxThreadPct ?? 0;
    this.rec.peaks.refThreadPct = refMax;
    this.rec.peaks.outsideCutMeanPct = outside;
    this.rec.peaks.siblingsMeanPct = siblings;
    // Left out when the run is too short for a reading: 0 would claim a quiet host.
    const host = samples.flatMap(x => (x.hostCores !== undefined && x.t >= fromT && x.t <= hostToT ? [x.hostCores] : []));
    const hostCores = mean(host);
    if (host.length) this.rec.peaks.hostCoresMean = hostCores;
    if (outside > TAINT.outsidePct) this.rec.tainted.push(`outside load on the client's cores: ${outside.toFixed(1)}%`);
    if (siblings > TAINT.siblingsPct) this.rec.tainted.push(`load on the idle SMT siblings: ${siblings.toFixed(1)}%`);
    if (hostCores > TAINT.hostCores) this.rec.tainted.push(`the rest of the host kept ${hostCores.toFixed(1)} cores busy`);
    if (refMax > TAINT.refThreadPct) {
      this.rec.tainted.push(`a reference peer thread (${busiest?.refMaxThread ?? '?'}) reached ${refMax.toFixed(0)}% of a core`);
    }
  }

  /** Router counters must show the cell's transport carried the payload, and nothing else. */
  checkTransport(counters: Record<string, { packets: number; bytes: number }>, payload: number): void {
    const tcp = counters.peer_tcp?.bytes ?? 0;
    const udp = counters.peer_udp?.bytes ?? 0;
    const t = this.cell.cfg.transport;
    const carried = t === 'tcp' ? tcp : t === 'utp' ? udp : tcp + udp;
    if (carried < payload) {
      throw new Error(`router saw ${carried} peer bytes over ${t}, less than the ${payload}-byte payload`);
    }
  }
}

function must<T>(v: T | undefined): T {
  if (v === undefined) throw new Error('internal: used before set');
  return v;
}

function firewallFor(cell: Cell, leechers: string[] = []): FirewallSpec {
  const t = cell.cfg.transport;
  return {
    transport: t === 'tcp' ? 'tcp-only' : t === 'utp' ? 'utp-only' : 'any',
    isolated: leechers.length > 1 ? leechers : undefined,
  };
}

/** /proc/<pid>/net/snmp UDP receive-buffer errors inside the client's netns. */
function udpRcvbufErrors(pid: number): number {
  const lines = readFileSync(`/proc/${pid}/net/snmp`, 'utf8').split('\n').filter(l => l.startsWith('Udp:'));
  if (lines.length < 2) return 0;
  const keys = lines[0]!.split(/\s+/);
  const vals = lines[1]!.split(/\s+/);
  return Number(vals[keys.indexOf('RcvbufErrors')] ?? 0);
}

async function verifyInContainer(name: string, f: Fixture): Promise<void> {
  for (const t of f.torrents) {
    const paths = Object.keys(t.files);
    const out = await exec(name, ['sh', '-c', 'cd /data && xargs -0 sha256sum'], paths.join('\0'));
    const got = new Map(
      out
        .trim()
        .split('\n')
        .map(l => {
          const i = l.indexOf(' ');
          return [l.slice(i + 2), l.slice(0, i)] as const;
        }),
    );
    for (const [p, want] of Object.entries(t.files)) {
      if (got.get(p) !== want) throw new Error(`${p}: sha256 ${got.get(p) ?? 'missing'}, expected ${want}`);
    }
  }
}

// --- kinds ---------------------------------------------------------------------------

/**
 * One TCP download into the client's own network namespace, so it shares the client's link. It runs
 * from the controller, on the auxiliary cores and outside the client's cgroup.
 */
async function competingFlow(cut: Container, flow: Flow, t0: number): Promise<FlowSecond[]> {
  await sleep(Math.max(0, (t0 + flow.startS - mono()) * 1000));
  const at = mono() - t0;
  const out = await run(nsenter(cut.pid, ['iperf3', '-c', FLOW_IP, '-R', '-t', String(flow.forS), '-i', '1', '-J']));
  return flowSeconds(out.stdout, at);
}

async function download(r: Run): Promise<void> {
  const { cell, rec } = r;
  const f = must(r.fixture);
  const rivals = cell.rivals ?? [];
  // Rivals compete for the seeders' slots, and trade with nobody else.
  await r.network(firewallFor(cell, rivals.length ? [CUT_IP, ...rivals.map((_, i) => refIp(cell.peers.length + i))] : []));
  const seed = await ramPayload(r.ctx, f);
  const refs: Node[] = [];
  for (const [i, p] of cell.peers.entries()) {
    const n = await r.ref(i, p, { bind: seed });
    await addAll(apiOf(n), f, '/data');
    refs.push(n);
  }
  await Promise.all(refs.map(n => waitSeeding(n.name, apiOf(n), f.torrents.map(t => t.name), 600)));
  await r.announced(refs.length);
  for (const [i, p] of rivals.entries()) {
    const n = await r.ref(refs.length + i, p, { tmpfs: `${Math.ceil((f.totalBytes + GiB) / GiB)}g` });
    await addAll(apiOf(n), f, '/data');
    await waitFor(`${n.name} to download`, 60, async () => ((await apiOf(n).status()).some(t => t.progress > 0) ? true : undefined));
  }
  if (cell.flow) await r.flowServer();
  rec.refs = await Promise.all(refs.map(async n => ({ client: n.def.id, image: r.ctx.images[n.def.image] ?? '', versions: await r.versions(n) })));

  if (cell.storage === 'ext4') emptyDir(r.cutData);
  const cut = await r.cut();
  await r.attach(cut);
  rec.timings.apiReady = await readyNode(cut);
  const api = apiOf(cut);
  rec.versions = await r.versions(cut);
  rec.settings = await api.effectiveSettings();
  if (cell.storage === 'ext4') await dropCaches();

  const sampler = new Sampler({ cut: cut.container, refs: refs.map(n => n.container), cutCpus: r.cutCpus, idleCpus: r.ctx.host.cpus.idle });
  const cg0 = readCgroup(cut.container.cgroup);
  const io0 = procIo(cut.container);
  const net0 = bt0Counters(cut.container.pid);
  sampler.start();
  await sleep(300);
  const t0 = mono();
  rec.sampleT0 = t0 - sampler.t0;
  await addAll(api, f, '/data');
  rec.timings.add = mono() - t0;

  let flowError: unknown;
  const flowing = cell.flow && competingFlow(cut.container, cell.flow, t0).catch((e: unknown) => void (flowError = e));

  const follow = cell.cfg.utpToTcp !== undefined;
  // A window far away may hold a download to a fraction of the link.
  const timeout = 120 + 10 * expectedS(cell, f.totalBytes) * (cell.cores === 1 || follow ? 2 : 1);
  if (follow) rec.peerSamples = [];
  let peers = 0;
  for (;;) {
    if (flowError) throw flowError;
    const st = await api.status();
    checkErrors(cut.name, st);
    peers = Math.max(peers, ...st.map(t => t.peers ?? 0));
    if (allDone(st, f.torrents.length)) break;
    if (rec.peerSamples && api.peers && mono() - t0 >= (rec.peerSamples.at(-1)?.t ?? -1) + 1) {
      rec.peerSamples.push({ t: mono() - t0, peers: await api.peers(f.torrents[0]!.name) });
    }
    if (mono() - t0 > timeout) throw new Error(`not complete after ${timeout.toFixed(0)} s: ${JSON.stringify(st.slice(0, 3))}`);
    await sleep(250);
  }
  rec.timings.client = mono() - t0;
  if (cell.storage === 'ext4') {
    await run(['sync', '-f', r.cutData]);
    rec.timings.durable = mono() - t0;
  }
  await sleep(500);
  const samples = sampler.stop();
  if (flowing) {
    rec.flowSamples = (await flowing) ?? undefined;
    if (flowError) throw flowError;
  }
  if (follow) rec.moves = await logLines(cut.name, MOVE_LOG);
  const net1 = bt0Counters(cut.container.pid);
  rec.cgroup = { start: cg0, end: readCgroup(cut.container.cgroup), final: readCgroupFinal(cut.container.cgroup) };
  rec.procIo = { start: io0, end: procIo(cut.container) };
  rec.router = await must(r.plane).counters();
  rec.bytes = {
    payload: f.totalBytes,
    rx: net1.rxBytes - net0.rxBytes,
    tx: net1.txBytes - net0.txBytes,
    rxPackets: net1.rxPackets - net0.rxPackets,
    txPackets: net1.txPackets - net0.txPackets,
    udpRcvbufErrors: udpRcvbufErrors(cut.container.pid),
  };
  rec.peaks.peers = peers;
  rec.peaks.fds = Math.max(0, ...samples.map(s => s.fds ?? 0));
  rec.peaks.threads = Math.max(0, ...samples.map(s => s.threads ?? 0));
  rec.samples = samples;
  if (rec.bytes.rx! < f.totalBytes) throw new Error(`bt0 received ${rec.bytes.rx} bytes, less than the payload: traffic went around the data plane`);
  r.checkTransport(rec.router, f.totalBytes);
  r.taint(samples, rec.sampleT0, rec.sampleT0 + rec.timings.client);

  const tv = mono();
  if (cut.dataHost) for (const t of f.torrents) await verifyDownload(cut.dataHost, t);
  else await verifyInContainer(cut.name, f);
  rec.timings.verifyS = mono() - tv;
}

async function seed(r: Run): Promise<void> {
  const { cell, rec } = r;
  const f = must(r.fixture);
  const leecherIps = cell.peers.map((_, i) => refIp(i));
  await r.network(firewallFor(cell, leecherIps));
  if (cell.storage === 'ext4') emptyDir(r.cutData);
  const cut = await r.cut();
  await r.placePayload(cut);
  await r.attach(cut);
  rec.timings.apiReady = await readyNode(cut);
  const api = apiOf(cut);
  rec.versions = await r.versions(cut);
  rec.settings = await api.effectiveSettings();
  await addAll(api, f, '/data');
  rec.timings.initialCheck = await waitSeeding(cut.name, api, f.torrents.map(t => t.name), 600);
  await r.announced(1);

  const sizeOf = Math.ceil((f.totalBytes + GiB) / GiB);
  const leechers: Node[] = [];
  for (const [i, p] of cell.peers.entries()) leechers.push(await r.ref(i, p, { tmpfs: `${sizeOf}g` }));
  rec.refs = await Promise.all(leechers.map(async n => ({ client: n.def.id, image: r.ctx.images[n.def.image] ?? '', versions: await r.versions(n) })));
  if (cell.storage === 'ext4') await dropCaches();

  const sampler = new Sampler({ cut: cut.container, refs: leechers.map(n => n.container), cutCpus: r.cutCpus, idleCpus: r.ctx.host.cpus.idle });
  const cg0 = readCgroup(cut.container.cgroup);
  const io0 = procIo(cut.container);
  const net0 = bt0Counters(cut.container.pid);
  sampler.start();
  await sleep(300);
  const t0 = mono();
  rec.sampleT0 = t0 - sampler.t0;
  await Promise.all(leechers.map(n => addAll(apiOf(n), f, '/data')));
  const want = f.totalBytes * leechers.length;
  const timeout = 180 + 10 * expectedS(cell, want);
  const doneAt = new Map<string, number>();
  let peers = 0;
  // The seeder's own status (errors, peer count) is polled on its own loop, so a slow answer
  // doesn't delay seeing the leechers finish. A busy seeder may not answer within the API
  // timeout: that is logged and counted, and the run goes on; any other error fails it.
  const statusMs: number[] = [];
  let statusTimeouts = 0;
  let seederError: unknown;
  let transferring = true;
  const seederLoop = (async () => {
    while (transferring) {
      const a = performance.now();
      try {
        const cs = await api.status();
        statusMs.push(performance.now() - a);
        checkErrors(cut.name, cs);
        peers = Math.max(peers, ...cs.map(t => t.peers ?? 0));
      } catch (e) {
        if (!isTimeout(e)) {
          seederError = e;
          return;
        }
        statusTimeouts++;
        log(`${cut.name}: status call unanswered after ${((performance.now() - a) / 1000).toFixed(0)} s while seeding: ${String(e)}`);
      }
      await sleep(500);
    }
  })();
  try {
    for (;;) {
      if (seederError) throw seederError;
      for (const n of leechers) {
        if (doneAt.has(n.name)) continue;
        const st = await apiOf(n).status();
        checkErrors(n.name, st);
        if (allDone(st, f.torrents.length)) doneAt.set(n.name, mono() - t0);
      }
      if (doneAt.size === leechers.length) break;
      if (mono() - t0 > timeout) {
        const stuck = await Promise.all(
          leechers.filter(n => !doneAt.has(n.name)).map(async n => `${n.name} (${n.def.id}): ${JSON.stringify((await apiOf(n).status()).slice(0, 2))}`),
        );
        throw new Error(`leechers not complete after ${timeout.toFixed(0)} s (${doneAt.size}/${leechers.length}): ${stuck.join('; ')}`);
      }
      await sleep(500);
    }
  } finally {
    transferring = false;
  }
  rec.timings.client = Math.max(...doneAt.values());
  rec.timings.firstLeecher = Math.min(...doneAt.values());
  await sleep(500);
  const samples = sampler.stop();
  const net1 = bt0Counters(cut.container.pid);
  rec.cgroup = { start: cg0, end: readCgroup(cut.container.cgroup), final: readCgroupFinal(cut.container.cgroup) };
  rec.procIo = { start: io0, end: procIo(cut.container) };
  rec.router = await must(r.plane).counters();
  rec.bytes = { payload: want, rx: net1.rxBytes - net0.rxBytes, tx: net1.txBytes - net0.txBytes };
  // After the end measurements: the seeder loop may still be waiting on a status call.
  await seederLoop;
  if (seederError) throw seederError;
  // One answered status call after the transfer, so a seeder error is never missed.
  checkErrors(cut.name, await api.status());
  rec.statusMs = statusMs;
  rec.peaks.statusTimeouts = statusTimeouts;
  rec.peaks.peers = peers;
  rec.peaks.fds = Math.max(0, ...samples.map(s => s.fds ?? 0));
  rec.peaks.threads = Math.max(0, ...samples.map(s => s.threads ?? 0));
  rec.samples = samples;
  if (rec.bytes.tx! < want) {
    throw new Error(`client sent ${rec.bytes.tx} bytes on bt0, less than ${want}: leechers got data elsewhere`);
  }
  r.checkTransport(rec.router, want);
  r.taint(samples, rec.sampleT0, rec.sampleT0 + rec.timings.client);
}

async function recheck(r: Run): Promise<void> {
  const { cell, rec } = r;
  const f = must(r.fixture);
  const t = f.torrents[0]!;
  await r.network(firewallFor(cell));
  if (cell.storage === 'ext4') emptyDir(r.cutData);
  const cut = await r.cut();
  await r.placePayload(cut);
  await r.attach(cut);
  rec.timings.apiReady = await readyNode(cut);
  const api = apiOf(cut);
  rec.versions = await r.versions(cut);
  rec.settings = await api.effectiveSettings();
  await addAll(api, f, '/data');
  rec.timings.initialCheck = await waitSeeding(cut.name, api, [t.name], 600);
  rec.bytes.payload = t.size;

  const sampler = new Sampler({ cut: cut.container, refs: [], cutCpus: r.cutCpus, idleCpus: r.ctx.host.cpus.idle });
  const cgStart = readCgroup(cut.container.cgroup);
  sampler.start();
  // A client's API can trail its engine by a refresh interval (apitorrent and qBittorrent
  // both publish torrent state on a timer), so a recheck shorter than that may never show
  // as checking. The time is taken from the client's own CPU instead: the end of its last
  // burst of work after the request. The API still has to show the torrent done, the CPU
  // spent has to be enough to have hashed the payload, and the client has to go quiet.
  const one = async (label: 'cold' | 'warm') => {
    const cgPath = cut.container.cgroup;
    const cg0 = readCgroup(cgPath);
    const t0 = mono();
    rec.timings[`${label}At`] = t0 - sampler.t0;
    await api.recheck(t.name);
    const TICK_S = 0.01;
    const ACTIVE = 0.1; // of one core
    const QUIET_S = 0.5;
    // SHA-1 and SHA-256 run under ~2 GB/s per core, so hashing the payload takes at least
    // half of this; less means the recheck hasn't happened.
    const minCpuUsec = (t.size / 4e9) * 1e6;
    let prev = { t: t0, usec: cg0.cpuUsec };
    let lastActive = t0;
    let apiDoneAt: number | undefined;
    let sawChecking = false;
    let nextPoll = t0;
    for (;;) {
      await sleep(TICK_S * 1000);
      const now = mono();
      const usec = cpuUsageUsec(cgPath);
      if ((usec - prev.usec) / 1e6 / (now - prev.t) > ACTIVE) lastActive = now;
      prev = { t: now, usec };
      if (now >= nextPoll) {
        nextPoll = now + 0.05;
        const st = await api.status();
        checkErrors(cut.name, st);
        if (allDone(st, 1)) apiDoneAt ??= mono();
        else {
          sawChecking = true;
          apiDoneAt = undefined;
        }
      }
      const worked = sawChecking || usec - cg0.cpuUsec >= minCpuUsec;
      if (worked && apiDoneAt !== undefined && now - lastActive >= QUIET_S) {
        rec.timings[`${label}Api`] = apiDoneAt - t0;
        break;
      }
      if (now - t0 > 600) throw new Error(`${label} recheck not done after 600 s (api done: ${apiDoneAt !== undefined}, cpu ${(usec - cg0.cpuUsec) / 1e6} s)`);
    }
    rec.timings[label] = lastActive - t0;
    rec.bytes[`${label}SawChecking`] = sawChecking ? 1 : 0;
    const cg1 = readCgroup(cgPath);
    rec.bytes[`${label}CpuUsec`] = cg1.cpuUsec - cg0.cpuUsec;
    rec.bytes[`${label}ReadBytes`] = cg1.ioReadBytes - cg0.ioReadBytes;
    return cg1;
  };
  if (cell.storage === 'ext4') await dropCaches();
  const afterCold = await one('cold');
  // Warm: how much of the payload the cold check left in the page cache. A client whose
  // reads bypass or drop the page cache reads from disk again; that's its design, so it is
  // reported (residentPct, warm read bytes), not retried. Counted per payload file, not
  // from the cgroup's page cache, which also holds the client's binary and state.
  if (!cut.dataHost) throw new Error('recheck needs the payload on a host path (ext4 storage)');
  const dataHost = cut.dataHost;
  rec.bytes.residentPayloadBytes = await residentBytes(Object.keys(t.files).map(p => join(dataHost, p)));
  rec.bytes.cgroupPageCacheBytes = afterCold.file - afterCold.shmem;
  await one('warm');
  const samples = sampler.stop();
  rec.samples = samples;
  rec.cgroup = { start: cgStart, end: readCgroup(cut.container.cgroup), final: readCgroupFinal(cut.container.cgroup) };
  r.taint(samples, rec.timings.coldAt!, rec.timings.coldAt! + rec.timings.cold!);
}

/**
 * A client's state with every torrent of a fixture added and seeding, made once per
 * suite, client, config and image: adding thousands of torrents and waiting for each
 * client's own checking queue takes minutes to hours, so S5 rounds start from this state
 * instead. The build is timed once (`template-builds/` in the results) and stopped
 * gracefully, so the state holds whatever the client saves on exit.
 */
async function loadedTemplate(r: Run): Promise<string> {
  const { ctx, cell } = r;
  const f = must(r.fixture);
  const def = client(cell.client);
  const key = `${cell.client}-${f.id}-${sha256Hex(stableJson({ cfg: cell.cfg, image: ctx.images[def.image], results: ctx.host.results, source: adapterSource() })).slice(0, 16)}`;
  const dir = join(ctx.host.work, 'loaded-templates', key);
  const stateDir = join(dir, 'state');
  const done = join(dir, 'complete');
  if (existsSync(done)) return stateDir;
  const n = f.torrents.length;
  log(`loaded template ${key}: adding ${n} torrents to ${def.name}`);
  emptyDir(dir);
  const cut = await r.cut();
  await r.placePayload(cut);
  await r.attach(cut);
  await readyNode(cut);
  const api = apiOf(cut);
  const settings = await api.effectiveSettings();
  if (cell.storage === 'ext4') await dropCaches();
  const cg0 = readCgroup(cut.container.cgroup);
  const t0 = mono();
  await addAll(api, f, '/data');
  const addApiS = mono() - t0;
  await waitSeeding(cut.name, api, f.torrents.map(t => t.name), Math.max(1800, 2 * n));
  const addToSeedingS = mono() - t0;
  const cg1 = readCgroup(cut.container.cgroup);
  // Let it finish writing resume data before the stop: wait for a 2 s window averaging under
  // a tenth of a core, for 120 s at most. (A client seeding 10,000 torrents ticks in short
  // bursts, so no 2 s run of 100 ms samples is ever quiet; the average is what matters.)
  const cg = cut.container.cgroup;
  const quietStart = mono();
  let prev = { t: quietStart, usec: cpuUsageUsec(cg) };
  for (;;) {
    await sleep(2000);
    const now = mono();
    const usec = cpuUsageUsec(cg);
    const cores = (usec - prev.usec) / 1e6 / (now - prev.t);
    if (cores <= 0.1) break;
    if (now - quietStart >= 120) {
      log(`loaded template ${key}: ${def.name} still busy (${cores.toFixed(2)} cores) after 120 s; stopping it anyway`);
      break;
    }
    prev = { t: now, usec };
  }
  api.close();
  const ts = mono();
  const exitCode = await stopGracefully(cut.name, 900);
  const stopS = mono() - ts;
  await copyTree(cut.stateDir, stateDir);
  await removeContainer(cut.name);
  r.nodes.splice(r.nodes.indexOf(cut), 1);
  const builds = join(ctx.host.results, 'template-builds');
  mkdirSync(builds, { recursive: true });
  writeFileSync(
    join(builds, `${cell.id.replaceAll('/', '__')}.json`),
    JSON.stringify({ cellId: cell.id, client: cell.client, fixture: f.id, torrents: n, builtAt: isoNow(), addApiS, addToSeedingS, cpuS: (cg1.cpuUsec - cg0.cpuUsec) / 1e6, stopS, exitCode, settings }, null, 2),
  );
  writeFileSync(done, isoNow());
  log(`loaded template ${key}: adds ${addApiS.toFixed(1)} s, all seeding ${addToSeedingS.toFixed(1)} s`);
  return stateDir;
}

/**
 * S5: start with N torrents already added (from the loaded template), then time API-ready
 * and all-seeding, list latency, idle cost, and a graceful stop.
 */
async function loaded(r: Run): Promise<void> {
  const { cell, rec } = r;
  const f = r.fixture;
  const names = f?.torrents.map(t => t.name) ?? [];
  await r.network(firewallFor(cell));
  const from = f ? await loadedTemplate(r) : undefined;
  if (cell.storage === 'ext4') emptyDir(r.cutData);
  const cut = await r.cut(from);
  if (f) await r.placePayload(cut);
  await r.attach(cut);
  if (cell.storage === 'ext4') await dropCaches();

  const sampler = new Sampler({ cut: cut.container, refs: [], cutCpus: r.cutCpus, idleCpus: r.ctx.host.cpus.idle });
  sampler.start();
  const cgStart = readCgroup(cut.container.cgroup);
  // From the client's start (it waits for markReady) to API-ready, then to all seeding.
  const t0 = mono();
  rec.sampleT0 = t0 - sampler.t0;
  rec.timings.apiReady = await readyNode(cut);
  const api = apiOf(cut);
  if (f) await waitSeeding(cut.name, api, names, 1800, false);
  rec.timings.allReady = mono() - t0;
  rec.versions = await r.versions(cut);
  rec.settings = await api.effectiveSettings();

  for (let i = 0; i < 5; i++) await api.listForLatency();
  const ms: number[] = [];
  for (let i = 0; i < 50; i++) {
    const a = performance.now();
    rec.latencyBytes = await api.listForLatency();
    ms.push(performance.now() - a);
  }
  rec.latencyMs = ms;
  const measuredEnd = mono() - sampler.t0;

  if (cell.idleS && rec.round >= 1 && rec.round <= 5) {
    await sleep(10_000);
    const rel = cut.container.cgroup.replace(/^\/sys\/fs\/cgroup\//, '');
    const cg0 = readCgroup(cut.container.cgroup);
    const out = await run([
      'perf', 'stat', '-x', ',', '-a', '-e', 'context-switches,cpu-migrations,task-clock', '-G', `${rel},${rel},${rel}`,
      '--', 'sleep', String(cell.idleS),
    ]);
    const cg1 = readCgroup(cut.container.cgroup);
    rec.idle = {
      seconds: cell.idleS,
      cpuUsec: cg1.cpuUsec - cg0.cpuUsec,
      cpuPct: ((cg1.cpuUsec - cg0.cpuUsec) / 1e6 / cell.idleS) * 100,
      ioWriteBytes: cg1.ioWriteBytes - cg0.ioWriteBytes,
      memory: { anon: cg1.anon, pageCache: cg1.file - cg1.shmem, slab: cg1.slab, current: cg1.memCurrent },
      perf: out.stderr.trim(),
    };
  }

  const cgEnd = readCgroup(cut.container.cgroup);
  const final = readCgroupFinal(cut.container.cgroup);
  api.close();
  const ts = mono();
  rec.bytes.stopExitCode = await stopGracefully(cut.name, 900);
  rec.timings.stop = mono() - ts;
  const samples = sampler.stop();
  rec.samples = samples;
  rec.cgroup = { start: cgStart, end: cgEnd, final };
  // The client's cores and the peers: timed part only, since the idle window measures the
  // client's own cgroup. The rest of the host: the idle window and the stop too, since it shares
  // the memory bus and the disk.
  r.taint(samples, rec.sampleT0, measuredEnd, Infinity);
}

const KINDS = { download, seed, recheck, loaded } as const;

/** Runs one attempt of one cell; never throws (failures are recorded). */
export async function runOnce(ctx: Ctx, cell: Cell, round: number, attempt: number): Promise<RunRecord> {
  await removeAllLabelled();
  const r = new Run(ctx, cell, round, attempt);
  emptyDir(r.runDir);
  r.rec.hostState.before = { ...hostLoad(), ...cpuState([...r.cutCpus]) };
  if (cell.fixture !== 'none') r.fixture = loadFixture(ctx.host, cell.fixture);
  let failed = false;
  try {
    await KINDS[cell.kind](r);
    r.rec.status = 'ok';
  } catch (e) {
    failed = true;
    r.rec.status = 'failed';
    r.rec.error = e instanceof Error ? `${e.message}\n${e.stack ?? ''}` : String(e);
  } finally {
    r.rec.hostState.after = { ...hostLoad(), ...cpuState([...r.cutCpus]) };
    try {
      await r.teardown(failed);
    } catch (e) {
      r.rec.status = 'failed';
      r.rec.error = `${r.rec.error ?? ''}\nteardown: ${String(e)}`;
    }
    r.rec.finishedAt = isoNow();
  }
  return r.rec;
}
