// The published report's tables: merges the runs it uses into one set of cells, applies
// the tie rule, and fills the generated blocks of RESULTS.md. The prose around the blocks
// is written by hand; no number inside a block is.

import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CellSummary } from './analyze';
import { client, MAIN } from './clients';
import type { ClientId } from './clients/types';
import type { Cell, ProfileId } from './matrix';
import { compare, SPREAD_LIMIT, type Summary } from './stats';

const US: ClientId = 'apitorrent';

interface Source {
  dir: string;
  /** What this run contributes, for the report's list of runs. */
  what: string;
  /** Cells taken from it. */
  take: (c: Cell) => boolean;
}

const others = (c: Cell) => c.client !== US;
const ours = (c: Cell) => c.client === US;

/**
 * The runs behind the report. apitorrent's S5 cells come from 0.6.7, and its other cells
 * from 0.6.5; every other client's cell from the one night that ran it, or its rerun. A cell taken twice is an
 * error, so what replaces what is always written down here.
 */
export const SOURCES: Source[] = [
  { dir: '2026-12-09-night1', what: 'S1 and S8, other clients', take: others },
  {
    dir: '2026-12-10-night2',
    what: 'S2, S3, S9 and S10, other clients',
    // S4 was redesigned after this night; rqbit's S3 failed on a harness bug and was rerun.
    take: c => others(c) && c.scenario !== 'S4' && !(c.scenario === 'S3' && c.client === 'rqbit'),
  },
  { dir: '2026-12-12-night2-reruns', what: 'S3, rqbit (harness bug fixed)', take: others },
  {
    dir: '2026-12-12-night3',
    what: 'S5 (0 and 1,000 torrents), S6 and S7, other clients',
    // rTorrent's S5-0 failed on a harness bug and was rerun; rqbit's S5 was rerun with live status in its list.
    take: c => others(c) && !(c.scenario === 'S5-0' && c.client === 'rtorrent') && !(c.scenario.startsWith('S5') && c.client === 'rqbit'),
  },
  {
    dir: '2026-12-13-s4',
    what: 'S4, other clients',
    // Transmission's default-settings cell was rerun once the harness stopped waiting on its RPC.
    take: c => others(c) && !(c.cfg.tier === 'ootb' && c.client === 'transmission'),
  },
  { dir: '2026-12-13-s5-0-rtorrent', what: 'S5 with no torrents, rTorrent (harness bug fixed)', take: others },
  {
    dir: '2026-12-14-night4b',
    what: 'qBittorrent on libtorrent 1.2, except S6',
    // Its S5-10k and S6 ran while the server was busy, and were rerun on 2026-12-23.
    take: c => others(c) && c.scenario !== 'S5-10k' && c.scenario !== 'S6',
  },
  { dir: '2026-12-22-rqbit-s5', what: 'S5 (0 and 1,000 torrents), rqbit (live status in its list)', take: others },
  { dir: '2026-12-23-s4-transmission-ootb', what: 'S4 with default settings, Transmission (quiet server)', take: others },
  {
    dir: '2026-12-23-night4-others',
    what: 'S5 (10,000 torrents), other clients; S6, qBittorrent on libtorrent 1.2 (quiet server)',
    take: others,
  },
  { dir: '2026-12-29-apitorrent-night1', what: 'S1 and S8, apitorrent', take: ours },
  { dir: '2026-12-29-apitorrent-night2', what: 'S2, S3, S4, S9 and S10, apitorrent', take: ours },
  {
    dir: '2026-12-29-apitorrent-night3',
    what: 'S6 and S7, apitorrent',
    // S5 was rerun with 0.6.7, which restarts faster and does less when idle.
    take: c => ours(c) && !c.scenario.startsWith('S5'),
  },
  { dir: '2026-12-31-apitorrent-s5-night3', what: 'S5 (0 and 1,000 torrents), apitorrent 0.6.7', take: ours },
  { dir: '2026-12-31-apitorrent-s5-night4', what: 'S5 (10,000 torrents), apitorrent 0.6.7', take: ours },
];

/**
 * Commits that got a new id when planning notes were edited: the id in the
 * raw records, and the published one. The code that was measured is the same.
 */
export const REISSUED: Record<string, string> = {
  '09da82f866fba2ef3b3eebb9c9f3663ef89c5212': 'bffeabd8b2beede48bf91921f24d0f666d0e0a67',
  '1d07d280df80a0df8a7bbc4b1b0d5d922da306be': '45ac8109fe85350fd4dae2e06ae67196acd5c5b9',
  '23d40f16badbbffadbd9b1b4f3e76d280e55843b': '7441096765f7079e011da0cd86025ed99440f835',
  '26b0e17fcf7c66d54632cc210b6fc1da2598a724': '1d74620ee9c3d4b7f9071d44cc6f9a7b33fbebb7',
  '3b9bdfa5d2467cb8757202de641ff3bb07bd1e0d': '37122b353b9b16aa6d19e034979d64b716cd99a0',
  '52d87c4591c8989bf0287587588b5e0a9893103a': 'af27bd49adac108f15fff2334a32f59f3b004997',
  '59478eb84f5431134ee501a4ef4306b73b2e66be': '36e080afd0d612e5f9c29d62d20997baa9c10a26',
  '7b5fe1e6c57e1c8c35f99d589507a52d0201279c': 'ca850235758871e9a7db7e630ac334080f02f6ba',
  '864f0b2d94d01e76e13d38cacb52de45259cc87a': '42ef46d1f87c96e2f86f753db121675ac1e97e72',
  '90dc5bc8439cde4641f2c0099bab558ca35541b1': '7e695e4c9fbc057e609d88e1f3d35830da934a2f',
  a80c14520a40fb101a14998fbac60f4629691bd1: '6e0cbe12897f147e8e872b408fda53706bbd8e4e',
  a99d5ffbbbd13a18d56cc96c748808a0f24f4c8e: 'bcff762f886163665ef04706344296d3ef1ad5ae',
  ae51f9737916feeb9ac23d6363a699f52d77b1e3: '5a8b2b242cd4ce96e8bef418fadd8e559a4caced',
  b0a3e18093c8c58ae2906809c171591e2dc56d31: '65313f57025c955fcdb656aa391b07f6d9204c42',
  b98f5688bfc2e09e75c9602a95eedba72e1c961b: '01088162826ed76ce72a3e47751a092eefc40729',
  c4bd3b9f5c13a13a81454e0787383ebc03e324c0: 'daac06a3c9e1347c48a01824d97546878e1882d0',
  df6c1875a10a4a43ddd1a9b3cc9ac1789d90bb70: 'aafc9163cc9d897380cae8e48af2180563a38967',
  fb7fd39ea6d5ab93f83d640a9b0e8395a8cc5897: 'd226b852d4fc1ff87bc959f41145444c6421fae7',
};

export interface Build {
  client: ClientId;
  torrents: number;
  addApiS: number;
  addToSeedingS: number;
  cpuS: number;
}

export interface Loaded {
  cells: Map<string, CellSummary>;
  builds: Build[];
  commits: Map<string, string>;
  /** iperf3's rate for each cell's link in the direction it moves data, Mbit/s, from the cell's own run. */
  linkMbit: Map<string, number>;
}

export function load(results: string): Loaded {
  const out: Loaded = { cells: new Map(), builds: [], commits: new Map(), linkMbit: new Map() };
  for (const s of SOURCES) {
    const sum = JSON.parse(readFileSync(join(results, s.dir, 'summary.json'), 'utf8')) as {
      manifest: { commit: string; ceilings: Partial<Record<ProfileId, { downBps: number; upBps: number }>> };
      cells: CellSummary[];
    };
    out.commits.set(s.dir, REISSUED[sum.manifest.commit] ?? sum.manifest.commit);
    const taken = sum.cells.filter(c => s.take(c.cell));
    if (!taken.length) throw new Error(`${s.dir}: nothing taken from it`);
    for (const c of taken) {
      if (out.cells.has(c.cell.id)) throw new Error(`${c.cell.id}: taken twice, again from ${s.dir}`);
      out.cells.set(c.cell.id, c);
      const link = sum.manifest.ceilings[c.cell.profile];
      if (link) out.linkMbit.set(c.cell.id, (c.cell.kind === 'seed' ? link.upBps : link.downBps) / 1e6);
    }
    const tb = join(results, s.dir, 'template-builds');
    if (!existsSync(tb)) continue;
    for (const f of readdirSync(tb).filter(f => f.endsWith('.json'))) {
      const b = JSON.parse(readFileSync(join(tb, f), 'utf8')) as Build;
      if (!taken.some(c => c.cell.kind === 'loaded' && c.cell.client === b.client)) continue;
      if (out.builds.some(x => x.client === b.client && x.torrents === b.torrents)) throw new Error(`${s.dir}/${f}: built twice`);
      out.builds.push(b);
    }
  }
  return out;
}

type Class = 'speed' | 'cpu' | 'memory';

interface Metric {
  key: string;
  title: string;
  /** What it is, in the lists. */
  name: string;
  unit: string;
  /** Unset: shown but not ranked. */
  class?: Class;
  /** A transfer time: the reference peer or the link can set it, so it isn't ranked when tainted. */
  transfer?: boolean;
}

const CPU_GIB: Metric = { key: 'cpuSPerGiB', title: 'CPU (s/GiB)', name: 'CPU', unit: 's/GiB', class: 'cpu' };
const PEAK: Metric = { key: 'memAnonPeakMiB', title: 'Peak memory (MiB)', name: 'peak memory', unit: 'MiB', class: 'memory' };

const M: Record<Cell['kind'], Metric[]> = {
  download: [
    { key: 'clientS', title: 'Time (s)', name: 'download time', unit: 's', class: 'speed', transfer: true },
    { key: 'startS', title: 'of which start-up (s)', name: 'start-up', unit: 's' },
    CPU_GIB,
    PEAK,
  ],
  seed: [{ key: 'clientS', title: 'Time (s)', name: 'seeding time', unit: 's', class: 'speed', transfer: true }, CPU_GIB, PEAK],
  recheck: [
    { key: 'coldS', title: 'First check (s)', name: 'first check', unit: 's', class: 'speed' },
    { key: 'warmS', title: 'Second check (s)', name: 'second check', unit: 's', class: 'speed' },
    { key: 'coldCpuS', title: 'CPU, first check (s)', name: 'CPU, first check', unit: 's', class: 'cpu' },
    { key: 'residentPct', title: 'Files left in page cache (%)', name: 'page cache', unit: '%' },
  ],
  loaded: [
    { key: 'allReadyS', title: 'Restart to all ready (s)', name: 'restart', unit: 's', class: 'speed' },
    { key: 'listP50Ms', title: 'List torrents (ms)', name: 'list torrents', unit: 'ms', class: 'speed' },
    { key: 'stopS', title: 'Stop (s)', name: 'stop', unit: 's', class: 'speed' },
    { key: 'idleCpuPct', title: 'Idle CPU (% of a core)', name: 'idle CPU', unit: '% of a core', class: 'cpu' },
    { key: 'idleWakeupsPerS', title: 'Idle wakeups/s', name: 'idle wakeups', unit: '/s', class: 'cpu' },
    { key: 'idleAnonMiB', title: 'Idle memory (MiB)', name: 'idle memory', unit: 'MiB', class: 'memory' },
  ],
};

export type Verdict = 'ahead' | 'behind' | 'tie' | 'not ranked';

const tainted = (c: CellSummary) => c.taintedRounds.length > 0;

/**
 * S1 and S7 run every client against both references, so a pairing with the client's own
 * stack is shown but not ranked: the same client is ranked against the other reference.
 */
const rankedElsewhere = (c: Cell) => c.sameStack && (c.scenario === 'S1' || c.scenario === 'S7');

/** S9's times jump by about a minute at random, so who is faster there is luck: shown, never ranked. */
const unfairTimes = (c: Cell) => c.scenario === 'S9';

/** apitorrent against one other client in the same cell, by the rule fixed before the runs. */
export function verdict(us: CellSummary, them: CellSummary, m: Metric, linkMbit: Loaded['linkMbit']): Verdict {
  if (!m.class || rankedElsewhere(them.cell)) return 'not ranked';
  if (m.transfer && (tainted(us) || tainted(them) || unfairTimes(us.cell))) return 'not ranked';
  // Transfer times compare as goodput, which the rule can hold against the link's rate.
  const key = m.transfer ? 'goodputMbit' : m.key;
  const a = us.metrics[key];
  const b = them.metrics[key];
  if (!a?.n || !b?.n) return 'not ranked';
  // The two ran on different nights: hold both to the faster of the two calibrations.
  const [x, y] = [linkMbit.get(us.cell.id), linkMbit.get(them.cell.id)];
  const link = m.transfer && x && y ? Math.max(x, y) : undefined;
  const v = compare(a, b, Boolean(m.transfer), link);
  return v.tie ? 'tie' : v.better === 'a' ? 'ahead' : 'behind';
}

export function fmt(v: number): string {
  const a = Math.abs(v);
  if (a >= 1000) return Math.round(v).toLocaleString('en-US');
  return v.toFixed(a >= 100 ? 0 : a >= 10 ? 1 : a >= 0.1 ? 2 : 3);
}

const show = (s: Summary | undefined) => (s?.n ? `${fmt(s.median)} (${fmt(s.q1)}–${fmt(s.q3)})${s.spread > SPREAD_LIMIT ? ' ~' : ''}` : '–');

const groupOf = (c: Cell) => c.id.split('/').slice(0, -1).join('/');
const refName = (c: Cell) => [...new Set(c.peers.map(p => client(p.client).name))].join(' and ');

/** Table titles, in report order. */
const TITLES: Array<[string, string]> = [
  ['S1/ootb', 'Default settings'],
  ['S1/tcp', 'TCP only'],
  ['S1/utp', 'uTP only'],
  ['S1-ceiling/tcp', 'Unshaped link, files in RAM'],
  ['S1-mem512/ootb', 'Default settings, 512 MiB memory limit'],
  ['S1-1core/tcp', 'TCP only, one core'],
  ['S2/ootb', 'Four seeders, default settings'],
  ['S2/default', 'Four seeders, equalized settings'],
  ['S3/default', '1,000 files'],
  ['S4/ootb', 'Seeding, default settings'],
  ['S4/tcp/ext4', 'Seeding over TCP, from disk'],
  ['S4/tcp/tmpfs', 'Seeding over TCP, from RAM'],
  ['S5-0/default', 'No torrents'],
  ['S5-1k/default', '1,000 torrents'],
  ['S5-10k/default', '10,000 torrents'],
  ['S6/default', 'Recheck, four cores'],
  ['S6-1core/default', 'Recheck, one core'],
  ['S7/tcp', 'Lossy link, TCP'],
  ['S7/utp', 'Lossy link, uTP'],
  ['S8/tcp', 'Encryption required'],
  ['S8-1core/tcp', 'Encryption required, one core'],
  ['S9/default', '100 torrents at once'],
  ['S10-v2/tcp', 'v2 torrent'],
  ['S10-hybrid/tcp', 'Hybrid torrent'],
];

function titleIndex(c: Cell): number {
  const key = `${c.scenario}/${c.cfg.tier === 'ootb' ? 'ootb' : c.cfg.transport}`;
  const i = TITLES.findIndex(([k]) => k === key || k === `${key}/${c.storage}`);
  if (i < 0) throw new Error(`no title for ${key}`);
  return i;
}

/** A cell's title, with the seeder where the same test runs against each reference. */
function label(c: Cell): string {
  const title = TITLES[titleIndex(c)]![1];
  return /^S(1|7|8)(-|$)/.test(c.scenario) ? `${title}, ${refName(c)} seeding` : title;
}

const ORDER: ClientId[] = [...MAIN, 'qbittorrent-lt12'];

function groups(l: Loaded): CellSummary[][] {
  const g = new Map<string, CellSummary[]>();
  for (const c of l.cells.values()) g.set(groupOf(c.cell), [...(g.get(groupOf(c.cell)) ?? []), c]);
  return [...g.values()]
    .map(cs => cs.sort((a, b) => ORDER.indexOf(a.cell.client) - ORDER.indexOf(b.cell.client)))
    .sort((a, b) => titleIndex(a[0]!.cell) - titleIndex(b[0]!.cell) || refName(a[0]!.cell).localeCompare(refName(b[0]!.cell)));
}

function table(cs: CellSummary[]): string[] {
  const ms = M[cs[0]!.cell.kind].filter(m => cs.some(c => c.metrics[m.key]?.n));
  const out = [`| Client | ${ms.map(m => m.title).join(' | ')} |`, `|---|${ms.map(() => '---:').join('|')}|`];
  for (const c of cs) {
    const marks = `${c.cell.sameStack ? '‡' : ''}${tainted(c) ? '†' : ''}`;
    const short = c.rounds.length < c.cell.rounds ? ` (${c.rounds.length} of ${c.cell.rounds} rounds)` : '';
    out.push(`| ${client(c.cell.client).name}${marks ? ` ${marks}` : ''}${short} | ${ms.map(m => show(c.metrics[m.key])).join(' | ')} |`);
  }
  return out;
}

/** Every table of the given scenarios, each under its own heading. */
function scenarioTables(l: Loaded, scenarios: string[]): string[] {
  const gs = groups(l).filter(cs => scenarios.includes(cs[0]!.cell.scenario));
  if (!gs.length) throw new Error(`no cells for ${scenarios.join(', ')}`);
  return gs.flatMap((cs, i) => [...(i ? [''] : []), `**${label(cs[0]!.cell)}**`, '', ...table(cs)]);
}

interface Row {
  cell: Cell;
  metric: Metric;
  us: Summary;
  by: Record<Verdict, CellSummary[]>;
}

/** Every measurement of apitorrent's, with how each other client compares. */
export function rows(l: Loaded): Row[] {
  const out: Row[] = [];
  for (const cs of groups(l)) {
    const us = cs.find(c => c.cell.client === US);
    if (!us) continue;
    for (const metric of M[us.cell.kind].filter(m => m.class)) {
      const s = us.metrics[metric.key];
      if (!s?.n) continue;
      const by: Row['by'] = { ahead: [], behind: [], tie: [], 'not ranked': [] };
      for (const c of cs) if (c !== us && MAIN.includes(c.cell.client)) by[verdict(us, c, metric, l.linkMbit)].push(c);
      out.push({ cell: us.cell, metric, us: s, by });
    }
  }
  return out;
}

/** Every measurement where at least one client did better than apitorrent, best first. */
function behind(l: Loaded, cls: Class): string[] {
  const out = ['| Test | Measure | apitorrent | Did better |', '|---|---|---:|---|'];
  for (const r of rows(l).filter(r => r.metric.class === cls && r.by.behind.length)) {
    const value = (c: CellSummary) => c.metrics[r.metric.key]!.median;
    const who = [...r.by.behind].sort((a, b) => value(a) - value(b));
    out.push(`| ${label(r.cell)} | ${r.metric.name} (${r.metric.unit}) | ${fmt(r.us.median)} | ${who.map(c => `${client(c.cell.client).name} ${fmt(value(c))}`).join(', ')} |`);
  }
  return out;
}

/** By client and class: how often apitorrent did better, tied, or did worse. */
function tally(l: Loaded): string[] {
  const rs = rows(l);
  const out = ['| Against | Speed and response | CPU and wakeups | Memory |', '|---|---:|---:|---:|'];
  for (const id of MAIN.filter(c => c !== US)) {
    const cell = (cls: Class) =>
      (['ahead', 'tie', 'behind'] as const)
        .map(v => rs.filter(r => r.metric.class === cls && r.by[v].some(c => c.cell.client === id)).length)
        .join(' / ');
    out.push(`| ${client(id).name} | ${cell('speed')} | ${cell('cpu')} | ${cell('memory')} |`);
  }
  return out;
}

function adding(l: Loaded): string[] {
  const out = ['| Client | Torrents | Adds answered (s) | All seeding (s) | CPU (s) |', '|---|---:|---:|---:|---:|'];
  for (const b of [...l.builds].sort((a, b) => a.torrents - b.torrents || ORDER.indexOf(a.client) - ORDER.indexOf(b.client))) {
    out.push(`| ${client(b.client).name} | ${b.torrents.toLocaleString('en-US')} | ${fmt(b.addApiS)} | ${fmt(b.addToSeedingS)} | ${fmt(b.cpuS)} |`);
  }
  return out;
}

function runsUsed(l: Loaded): string[] {
  return [
    '| Run | Used for | Repo commit |',
    '|---|---|---|',
    ...SOURCES.map(s => `| [\`${s.dir}\`](results/${s.dir}/summary.md) | ${s.what} | \`${l.commits.get(s.dir)!.slice(0, 8)}\` |`),
  ];
}

const BLOCKS: Record<string, (l: Loaded) => string[]> = {
  tally,
  'behind-speed': l => behind(l, 'speed'),
  'behind-cpu': l => behind(l, 'cpu'),
  'behind-memory': l => behind(l, 'memory'),
  s1: l => scenarioTables(l, ['S1']),
  's1-limits': l => scenarioTables(l, ['S1-ceiling', 'S1-mem512', 'S1-1core']),
  s2: l => scenarioTables(l, ['S2']),
  s3: l => scenarioTables(l, ['S3']),
  s4: l => scenarioTables(l, ['S4']),
  s5: l => scenarioTables(l, ['S5-0', 'S5-1k', 'S5-10k']),
  adding,
  s6: l => scenarioTables(l, ['S6', 'S6-1core']),
  s7: l => scenarioTables(l, ['S7']),
  s8: l => scenarioTables(l, ['S8', 'S8-1core']),
  s9: l => scenarioTables(l, ['S9']),
  s10: l => scenarioTables(l, ['S10-v2', 'S10-hybrid']),
  runs: runsUsed,
};

const BLOCK = /<!-- generated:([\w-]+) -->\n[\s\S]*?<!-- \/generated -->/g;

/** The document with every generated block refilled. Each block must appear exactly once. */
export function fill(doc: string, l: Loaded): string {
  const used: string[] = [];
  const out = doc.replace(/\r\n/g, '\n').replace(BLOCK, (_, name: string) => {
    const f = BLOCKS[name];
    if (!f) throw new Error(`unknown generated block "${name}"`);
    used.push(name);
    return `<!-- generated:${name} -->\n\n${f(l).join('\n')}\n\n<!-- /generated -->`;
  });
  const wrong = Object.keys(BLOCKS).filter(b => used.filter(u => u === b).length !== 1);
  if (wrong.length) throw new Error(`blocks missing or repeated: ${wrong.join(', ')}`);
  return out;
}

/** Refills RESULTS.md in place, keeping its line endings. */
export function report(benchDir: string): string {
  const path = join(benchDir, 'RESULTS.md');
  const was = readFileSync(path, 'utf8');
  const now = fill(was, load(join(benchDir, 'results')));
  writeFileSync(path, was.includes('\r\n') ? now.replace(/\n/g, '\r\n') : now);
  return path;
}
