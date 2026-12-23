// Turns a suite's raw run records into per-run metrics and per-cell summaries:
// summary.json (everything), points.csv (every measured point), summary.md (tables).
// The warmup round (0) is never counted. For each round the last clean attempt counts;
// if none was clean, the last successful one counts and the cell is marked tainted.

import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { client } from './clients';
import type { ClientId } from './clients/types';
import type { Cell } from './matrix';
import type { RunRecord } from './runner';
import { type Summary, SPREAD_LIMIT, summarize } from './stats';
import type { Manifest } from './suite';
import { GiB, MiB } from './util';

export type Metrics = Record<string, number>;

const delta = (r: RunRecord, k: keyof NonNullable<RunRecord['cgroup']>['start']) =>
  r.cgroup ? r.cgroup.end[k] - r.cgroup.start[k] : NaN;

/** Seconds from t0 until bt0 had received all but 0.1% of what it had at client completion. */
function wireTime(r: RunRecord): number {
  const s = r.samples ?? [];
  const t0 = r.sampleT0 ?? 0;
  const done = t0 + (r.timings.client ?? 0);
  const before = s.filter(x => x.t <= t0);
  const base = before.length ? before[before.length - 1]!.rx : s[0]?.rx;
  const atDone = s.filter(x => x.t <= done + 0.1);
  if (base === undefined || !atDone.length) return NaN;
  const total = atDone[atDone.length - 1]!.rx - base;
  const hit = s.find(x => x.t >= t0 && x.rx - base >= 0.999 * total);
  return hit ? hit.t - t0 : NaN;
}

/**
 * Start-up: seconds from the add until 1% of the run's bytes (`dir`) had moved. Peer
 * discovery, connection, interest and unchoke all land here, separate from throughput.
 */
function firstPercent(r: RunRecord, dir: 'rx' | 'tx'): number {
  const s = r.samples ?? [];
  const t0 = r.sampleT0 ?? 0;
  const done = t0 + (r.timings.client ?? 0);
  const before = s.filter(x => x.t <= t0);
  const base = before.length ? before[before.length - 1]![dir] : s[0]?.[dir];
  const atDone = s.filter(x => x.t <= done + 0.1);
  if (base === undefined || !atDone.length) return NaN;
  const total = atDone[atDone.length - 1]![dir] - base;
  const hit = s.find(x => x.t >= t0 && x[dir] - base >= 0.01 * total);
  return hit ? hit.t - t0 : NaN;
}

/** 2 Hz throughput curve (bit/s) from the 10 Hz counters; `dir` rx or tx. */
export function curve(r: RunRecord, dir: 'rx' | 'tx'): Array<[number, number]> {
  const s = r.samples ?? [];
  const t0 = r.sampleT0 ?? 0;
  const out: Array<[number, number]> = [];
  let prev = s.find(x => x.t >= t0);
  for (const x of s) {
    if (!prev || x.t < prev.t + 0.5) continue;
    out.push([x.t - t0, ((x[dir] - prev[dir]) * 8) / (x.t - prev.t)]);
    prev = x;
  }
  return out;
}

/**
 * Rate over the middle 80% of the bytes (from the sample where 10% had moved to the one
 * where 90% had), bit/s. Bytes over elapsed time, not a median of 100 ms rates: clients
 * that move data in timed bursts have mostly empty 100 ms intervals.
 */
export function steadyRate(r: Pick<RunRecord, 'samples' | 'sampleT0' | 'timings'>, dir: 'rx' | 'tx'): number {
  const s = r.samples ?? [];
  const t0 = r.sampleT0 ?? 0;
  const run = s.filter(x => x.t >= t0 && x.t <= t0 + (r.timings.client ?? Infinity));
  if (run.length < 3) return NaN;
  const a = run[0]![dir];
  const z = run[run.length - 1]![dir];
  const from = run.find(x => x[dir] >= a + 0.1 * (z - a));
  const to = run.find(x => x[dir] >= a + 0.9 * (z - a));
  if (!from || !to || to.t <= from.t) return NaN;
  return ((to[dir] - from[dir]) * 8) / (to.t - from.t);
}

/** Highest anonymous memory (the client's own, not page cache) over the 1 Hz samples, bytes. */
export function peakAnon(r: Pick<RunRecord, 'samples'>): number {
  const v = (r.samples ?? []).flatMap(x => (x.cg ? [x.cg.anon] : []));
  return v.length ? Math.max(...v) : NaN;
}

export function metrics(r: RunRecord): Metrics {
  const m: Metrics = {};
  const T = r.timings;
  const cpuS = delta(r, 'cpuUsec') / 1e6;
  const memory = (into: Metrics) => {
    if (r.cell.storage !== 'ext4' || !r.cgroup) return;
    // memory.peak counts the payload's page cache too, so it tracks payload size, not the client.
    into.memPeakInclCacheMiB = Number(r.cgroup.final.memoryPeak) / MiB;
    into.memAnonPeakMiB = peakAnon(r) / MiB;
    into.memAnonMiB = r.cgroup.end.anon / MiB;
    into.memPageCacheMiB = (r.cgroup.end.file - r.cgroup.end.shmem) / MiB;
    into.memSlabMiB = r.cgroup.end.slab / MiB;
    const ev = r.cgroup.final.memoryEvents as Record<string, number> | undefined;
    if (r.cell.memory && ev) into.oomKills = ev.oom_kill ?? 0;
  };
  m.apiReadyS = T.apiReady ?? NaN;
  switch (r.cell.kind) {
    case 'download': {
      const payload = r.bytes.payload!;
      m.clientS = T.client!;
      m.wireS = wireTime(r);
      m.startS = firstPercent(r, 'rx');
      if (T.durable !== undefined) m.durableS = T.durable;
      m.goodputMbit = (payload * 8) / T.client! / 1e6;
      m.steadyMbit = steadyRate(r, 'rx') / 1e6;
      m.cpuSPerGiB = cpuS / (payload / GiB);
      m.overheadPct = ((r.bytes.rx! - payload) / payload) * 100;
      if (r.procIo) m.appWriteAmp = ((r.procIo.end.wchar ?? NaN) - (r.procIo.start.wchar ?? NaN)) / payload;
      if (r.cell.storage === 'ext4') m.blockWriteAmp = delta(r, 'ioWriteBytes') / payload;
      m.peakFds = r.peaks.fds ?? NaN;
      m.peakPeers = r.peaks.peers ?? NaN;
      m.udpRcvbufErrors = r.bytes.udpRcvbufErrors ?? NaN;
      memory(m);
      break;
    }
    case 'seed': {
      const payload = r.bytes.payload!;
      m.clientS = T.client!;
      m.firstLeecherS = T.firstLeecher!;
      m.startS = firstPercent(r, 'tx');
      m.goodputMbit = (payload * 8) / T.client! / 1e6;
      m.steadyMbit = steadyRate(r, 'tx') / 1e6;
      m.cpuSPerGiB = cpuS / (payload / GiB);
      const unique = payload / r.cell.peers.length;
      if (r.cell.storage === 'ext4') m.blockReadAmp = delta(r, 'ioReadBytes') / unique;
      m.peakFds = r.peaks.fds ?? NaN;
      m.peakPeers = r.peaks.peers ?? NaN;
      // The seeder's own API while it seeds (records before 2026-12-13 have none).
      if (r.statusMs) {
        m.seederStatusP50Ms = summarize(r.statusMs).median;
        m.seederStatusMaxMs = r.statusMs.length ? Math.max(...r.statusMs) : NaN;
        m.seederStatusTimeouts = r.peaks.statusTimeouts ?? NaN;
      }
      memory(m);
      break;
    }
    case 'recheck': {
      const size = r.bytes.payload!;
      m.coldS = T.cold!;
      m.warmS = T.warm!;
      m.coldGiBps = size / GiB / T.cold!;
      m.warmGiBps = size / GiB / T.warm!;
      m.coldCpuS = r.bytes.coldCpuUsec! / 1e6;
      m.warmCpuS = r.bytes.warmCpuUsec! / 1e6;
      // When the API showed it done: includes the client's status refresh interval.
      m.coldApiS = T.coldApi!;
      m.warmApiS = T.warmApi!;
      // Payload in the client's page cache before the warm check, and how much of it the
      // warm check read from disk anyway.
      // Records before 2026-12-08 hold only the cgroup's page cache (binary and state
      // included), which isn't the payload; they get no residentPct.
      if (r.bytes.residentPayloadBytes !== undefined) m.residentPct = (r.bytes.residentPayloadBytes / size) * 100;
      m.warmDiskReadPct = (r.bytes.warmReadBytes! / size) * 100;
      break;
    }
    case 'loaded': {
      // Start with N torrents already added: to API-ready, to all seeding; graceful stop.
      m.apiReadyS = T.apiReady!;
      m.allReadyS = T.allReady!;
      m.stopS = T.stop!;
      const lat = summarize(r.latencyMs ?? []);
      m.listP50Ms = lat.median;
      m.listP90Ms = [...(r.latencyMs ?? [])].sort((a, b) => a - b)[Math.floor(0.9 * ((r.latencyMs?.length ?? 1) - 1))] ?? NaN;
      m.listBytes = r.latencyBytes ?? NaN;
      if (r.idle) {
        m.idleCpuPct = Number(r.idle.cpuPct);
        const mem = r.idle.memory as Record<string, number>;
        m.idleAnonMiB = mem.anon! / MiB;
        m.idleWriteKiBps = Number(r.idle.ioWriteBytes) / 1024 / Number(r.idle.seconds);
        const cs = /^([\d.]+),,context-switches/m.exec(String(r.idle.perf ?? ''));
        if (cs) m.idleWakeupsPerS = Number(cs[1]) / Number(r.idle.seconds);
      }
      break;
    }
  }
  return m;
}

export interface CellSummary {
  cell: Cell;
  rounds: number[];
  /** Rounds with no clean attempt (the last successful one was used). */
  taintedRounds: number[];
  failedRounds: number[];
  metrics: Record<string, Summary>;
  /** Metrics whose IQR/median passes the limit. */
  noisy: string[];
}

function loadRuns(results: string): Map<string, RunRecord[]> {
  const out = new Map<string, RunRecord[]>();
  const runs = join(results, 'runs');
  if (!existsSync(runs)) return out;
  for (const d of readdirSync(runs)) {
    const recs = readdirSync(join(runs, d))
      .filter(f => f.endsWith('.json'))
      .map(f => JSON.parse(readFileSync(join(runs, d, f), 'utf8')) as RunRecord);
    if (recs.length) out.set(recs[0]!.cellId, recs);
  }
  return out;
}

export function summarizeCell(recs: RunRecord[]): CellSummary {
  const cell = recs[0]!.cell;
  const byRound = new Map<number, RunRecord[]>();
  for (const r of recs) if (r.round >= 1) byRound.set(r.round, [...(byRound.get(r.round) ?? []), r]);
  const chosen: RunRecord[] = [];
  const taintedRounds: number[] = [];
  const failedRounds: number[] = [];
  for (const [round, rs] of [...byRound].sort((a, b) => a[0] - b[0])) {
    const ok = rs.filter(r => r.status === 'ok').sort((a, b) => a.attempt - b.attempt);
    const clean = ok.filter(r => !r.tainted.length);
    if (clean.length) chosen.push(clean[clean.length - 1]!);
    else if (ok.length) {
      chosen.push(ok[ok.length - 1]!);
      taintedRounds.push(round);
    } else failedRounds.push(round);
  }
  const per = chosen.map(metrics);
  const keys = [...new Set(per.flatMap(m => Object.keys(m)))];
  const ms: Record<string, Summary> = {};
  for (const k of keys) ms[k] = summarize(per.map(m => m[k] ?? NaN));
  const headline = HEADLINE[cell.kind];
  const noisy = keys.filter(k => headline.includes(k) && !SHOWN_NOT_JUDGED.has(k) && ms[k]!.spread > SPREAD_LIMIT);
  return { cell, rounds: chosen.map(r => r.round), taintedRounds, failedRounds, metrics: ms, noisy };
}

/** In the table, but a maximum: its spread across rounds isn't flagged as noise. */
const SHOWN_NOT_JUDGED = new Set(['seederStatusMaxMs']);

/** The metrics each kind of cell is judged on, in table order. */
export const HEADLINE: Record<Cell['kind'], string[]> = {
  download: ['clientS', 'goodputMbit', 'startS', 'steadyMbit', 'wireS', 'durableS', 'cpuSPerGiB', 'memAnonPeakMiB'],
  seed: ['clientS', 'goodputMbit', 'startS', 'steadyMbit', 'cpuSPerGiB', 'memAnonPeakMiB', 'blockReadAmp', 'seederStatusMaxMs'],
  recheck: ['coldS', 'warmS', 'coldCpuS', 'warmCpuS', 'coldApiS', 'warmApiS', 'residentPct', 'warmDiskReadPct'],
  loaded: ['allReadyS', 'apiReadyS', 'listP50Ms', 'stopS', 'idleCpuPct', 'idleAnonMiB', 'idleWakeupsPerS'],
};

const fmt = (v: number) => (!Number.isFinite(v) ? '–' : Math.abs(v) >= 100 ? v.toFixed(0) : Math.abs(v) >= 10 ? v.toFixed(1) : v.toFixed(2));

/** The cell's id without the client: cells that differ only by client share a table. */
const groupKey = (c: Cell) => c.id.split('/').slice(0, -1).join('/');

export function analyze(results: string): void {
  const manifest = JSON.parse(readFileSync(join(results, 'run-manifest.json'), 'utf8')) as Manifest;
  const runs = loadRuns(results);
  const cells = [...runs.values()].map(summarizeCell);
  writeFileSync(join(results, 'summary.json'), JSON.stringify({ manifest: { suite: manifest.suite, seed: manifest.seed, commit: manifest.commit, ceilings: manifest.ceilings }, cells }, null, 2));

  const csv = ['cell,client,round,attempt,status,tainted,metric,value'];
  for (const recs of runs.values()) {
    for (const r of recs) {
      if (r.status !== 'ok') {
        csv.push([r.cellId, r.cell.client, r.round, r.attempt, r.status, '', '', ''].join(','));
        continue;
      }
      for (const [k, v] of Object.entries(metrics(r))) {
        csv.push([r.cellId, r.cell.client, r.round, r.attempt, r.status, r.tainted.length ? 1 : 0, k, v].join(','));
      }
    }
  }
  writeFileSync(join(results, 'points.csv'), csv.join('\n') + '\n');

  const groups = new Map<string, CellSummary[]>();
  for (const c of cells) groups.set(groupKey(c.cell), [...(groups.get(groupKey(c.cell)) ?? []), c]);
  const md: string[] = [
    `# ${manifest.suite}: summary`,
    '',
    `Commit ${manifest.commit}, seed \`${manifest.seed}\`. Median (IQR) over the measured rounds; warmup excluded.`,
    `Generated from the raw records in \`runs/\`; every point is in \`points.csv\`.`,
    '',
  ];
  for (const [p, c] of Object.entries(manifest.ceilings)) {
    md.push(`- Link ${p}: iperf3 ${(c!.downBps / 1e6).toFixed(0)} Mbit/s down, ${(c!.upBps / 1e6).toFixed(0)} Mbit/s up, ping ${c!.rttMs[1]} ms`);
  }
  for (const [key, cs] of [...groups].sort((a, b) => a[0].localeCompare(b[0]))) {
    const kind = cs[0]!.cell.kind;
    const cols = HEADLINE[kind].filter(k => cs.some(c => c.metrics[k]?.n));
    md.push('', `## ${key}`, '', `| client | ${cols.join(' | ')} | rounds | notes |`, `|---|${cols.map(() => '---:').join('|')}|---:|---|`);
    for (const c of cs.sort((a, b) => a.cell.client.localeCompare(b.cell.client))) {
      const notes = [
        c.cell.sameStack ? 'same stack as a reference' : '',
        c.taintedRounds.length ? `tainted rounds ${c.taintedRounds.join(',')}` : '',
        c.failedRounds.length ? `failed rounds ${c.failedRounds.join(',')}` : '',
        c.noisy.length ? `IQR/median > 10%: ${c.noisy.join(', ')}` : '',
      ].filter(Boolean);
      const cells = cols.map(k => {
        const s = c.metrics[k];
        return s?.n ? `${fmt(s.median)} (${fmt(s.q1)}–${fmt(s.q3)})` : '–';
      });
      md.push(`| ${client(c.cell.client).name} | ${cells.join(' | ')} | ${c.rounds.length} | ${notes.join('; ')} |`);
    }
  }
  md.push(...templateBuilds(results));
  writeFileSync(join(results, 'summary.md'), md.join('\n') + '\n');
}

/**
 * S5's add-to-seeding: measured once per client, when its loaded template is built, at
 * the client's own default checking policy. One value each, so no median or IQR.
 */
function templateBuilds(results: string): string[] {
  const dir = join(results, 'template-builds');
  if (!existsSync(dir)) return [];
  const builds = readdirSync(dir)
    .filter(f => f.endsWith('.json'))
    .map(f => JSON.parse(readFileSync(join(dir, f), 'utf8')) as { client: ClientId; fixture: string; torrents: number; addApiS: number; addToSeedingS: number; cpuS: number; stopS: number })
    .sort((a, b) => a.fixture.localeCompare(b.fixture) || a.client.localeCompare(b.client));
  if (!builds.length) return [];
  const md = [
    '',
    '## Adding N torrents whose data is in place (once per client, n = 1)',
    '',
    '| client | torrents | addApiS | addToSeedingS | cpuS | stopS |',
    '|---|---:|---:|---:|---:|---:|',
  ];
  for (const b of builds) md.push(`| ${client(b.client).name} | ${b.torrents} | ${fmt(b.addApiS)} | ${fmt(b.addToSeedingS)} | ${fmt(b.cpuS)} | ${fmt(b.stopS)} |`);
  return md;
}
