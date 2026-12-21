// A suite: every cell of the matrix, one warmup round and then the measured rounds, the
// order shuffled each round with a recorded seed. Results are written run by run, so an
// interrupted suite resumes where it stopped. A manifest pins what was measured: if the
// images change, the suite refuses to resume into the same directory.

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { client } from './clients';
import type { Host } from './config';
import { imageId, removeAllLabelled, startContainer } from './docker';
import { FIXTURES } from './fixtures';
import { type Cell, cutLink, estimateSuite, type ProfileId, suiteCells } from './matrix';
import { coresBetween, othersCpu, setIoDevice } from './collect';
import { DataPlane } from './net';
import { type Ctx, type RunRecord, runOnce } from './runner';
import { isoNow, log, mono, prng, run, shuffle, sleep } from './util';

export const MAX_ATTEMPTS = 3;

const safe = (id: string) => id.replaceAll('/', '__');

export const runDir = (results: string, cell: Cell) => join(results, 'runs', safe(cell.id));

interface Attempt {
  round: number;
  attempt: number;
  status: RunRecord['status'];
  tainted: string[];
}

function attempts(results: string, cell: Cell, round: number): Attempt[] {
  const dir = runDir(results, cell);
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter(f => f.startsWith(`r${round}-a`) && f.endsWith('.json'))
    .map(f => {
      const r = JSON.parse(readFileSync(join(dir, f), 'utf8')) as RunRecord;
      return { round: r.round, attempt: r.attempt, status: r.status, tainted: r.tainted };
    });
}

const clean = (a: Attempt) => a.status === 'ok' && a.tainted.length === 0;

// --- calibration ---------------------------------------------------------------------

export interface LinkCeiling {
  /** iperf3 TCP goodput, peer -> client (download direction), bit/s: median of 3. */
  downBps: number;
  /** client -> peer (upload direction). */
  upBps: number;
  /** ping RTT through the router, ms: min/avg/max/mdev. */
  rttMs: number[];
}

/** iperf3 and ping between two probe containers wired like the client and one reference. */
async function linkCeiling(host: Host, profile: ProfileId): Promise<LinkCeiling> {
  await removeAllLabelled();
  const aux = host.cpus.aux;
  const plane = await DataPlane.create('bench-router', 'apitorrent-bench/base', aux);
  try {
    await plane.firewall({ transport: 'any' });
    const probe = (name: string, cpus: number[]) =>
      startContainer({ name, image: 'apitorrent-bench/controller', cpus, network: 'none', entrypoint: 'sleep', cmd: ['infinity'] });
    const a = await probe('bench-probe-cut', host.cpus.cut);
    const b = await probe('bench-probe-ref', aux);
    const link = cutLink(profile);
    const peerOneWay = profile === 'P3' ? 0 : profile === 'P2' ? 10 : 5;
    const rtt = 2 * (link.up.oneWayMs + peerOneWay);
    await plane.attach(a, '10.77.1.10', { up: link.up, down: link.down }, link.offloads, rtt);
    await plane.attach(b, '10.77.2.10', { up: { oneWayMs: peerOneWay }, down: { oneWayMs: peerOneWay } }, link.offloads, rtt);
    await run(['docker', 'exec', b.name, 'iperf3', '-s', '-D']);
    await Bun.sleep(500);
    const iperf = async (reverse: boolean) => {
      const out: number[] = [];
      for (let i = 0; i < 3; i++) {
        const args = ['docker', 'exec', a.name, 'iperf3', '-c', '10.77.2.10', '-t', '10', '-O', '2', '-J'];
        if (reverse) args.push('-R');
        const j = JSON.parse((await run(args)).stdout) as { end: { sum_received: { bits_per_second: number } } };
        out.push(j.end.sum_received.bits_per_second);
      }
      return out.sort((x, y) => x - y)[1]!;
    };
    const downBps = await iperf(true);
    const upBps = await iperf(false);
    const ping = (await run(['docker', 'exec', a.name, 'ping', '-c', '20', '-i', '0.2', '-q', '10.77.2.10'])).stdout;
    const m = /= ([\d.]+)\/([\d.]+)\/([\d.]+)\/([\d.]+) ms/.exec(ping);
    if (!m) throw new Error(`can't read ping output: ${ping}`);
    return { downBps, upBps, rttMs: m.slice(1).map(Number) };
  } finally {
    await removeAllLabelled();
  }
}

// --- manifest ------------------------------------------------------------------------

export interface Manifest {
  suite: string;
  seed: string;
  startedAt: string;
  commit: string;
  images: Record<string, string>;
  host: Record<string, unknown>;
  ceilings: Partial<Record<ProfileId, LinkCeiling>>;
}

const readOr = (p: string) => (existsSync(p) ? readFileSync(p, 'utf8').trim() : undefined);

async function hostFacts(host: Host): Promise<Record<string, unknown>> {
  const cpuinfo = readFileSync('/proc/cpuinfo', 'utf8');
  const sysctl = (k: string) => readOr(`/proc/sys/${k.replaceAll('.', '/')}`);
  return {
    kernel: readOr('/proc/version'),
    cpu: /model name\s*:\s*(.*)/.exec(cpuinfo)?.[1],
    memTotal: /MemTotal:\s*(.*)/.exec(readFileSync('/proc/meminfo', 'utf8'))?.[1],
    cpus: host.cpus,
    governor: readOr(`/sys/devices/system/cpu/cpu${host.cpus.cut[0]}/cpufreq/scaling_governor`),
    epp: readOr(`/sys/devices/system/cpu/cpu${host.cpus.cut[0]}/cpufreq/energy_performance_preference`),
    sysctl: Object.fromEntries(
      ['net.core.rmem_max', 'net.core.wmem_max', 'net.ipv4.tcp_congestion_control', 'net.ipv4.tcp_rmem', 'net.ipv4.tcp_wmem', 'vm.dirty_ratio', 'vm.dirty_background_ratio'].map(
        k => [k, sysctl(k)],
      ),
    ),
    disk: (await run(['findmnt', '-no', 'SOURCE,FSTYPE,OPTIONS', host.disk])).stdout.trim(),
    docker: (await run(['docker', 'version', '-f', '{{.Server.Version}}'])).stdout.trim(),
    versions: host.versions,
  };
}

export async function suiteImages(cells: Cell[]): Promise<Record<string, string>> {
  const tags = new Set(['apitorrent-bench/base', 'apitorrent-bench/tracker', 'apitorrent-bench/controller']);
  for (const c of cells) {
    tags.add(client(c.client).image);
    for (const p of c.peers) tags.add(client(p.client).image);
  }
  const out: Record<string, string> = {};
  for (const t of [...tags].sort()) out[t] = await imageId(t);
  return out;
}

/** Checks the suite can run: ext4 disk, fixtures built, images built. */
export async function preflight(host: Host, cells: Cell[]): Promise<void> {
  const fs = (await run(['findmnt', '-no', 'FSTYPE', host.disk], { allowFail: true })).stdout.trim();
  if (fs !== 'ext4') throw new Error(`BENCH_DISK ${host.disk} must be its own ext4 mount (found "${fs || 'not a mount point'}")`);
  setIoDevice((await run(['findmnt', '-no', 'MAJ:MIN', host.disk])).stdout.trim());
  const ids = [...new Set(cells.map(c => c.fixture))].filter(f => f !== 'none');
  for (const f of ids) if (!FIXTURES[f]) throw new Error(`unknown fixture ${f}`);
  const missing = ids.filter(f => !existsSync(join(host.fixtures, f, 'fixture.json')));
  if (missing.length) throw new Error(`fixtures not built: ${missing.join(', ')} (run \`bench fixtures\`)`);
  await suiteImages(cells);
}

// --- the suite -----------------------------------------------------------------------

export interface SuiteOpts {
  seed?: string;
  /** Only cells whose id matches. */
  only?: RegExp;
  /** Give cells whose earlier attempts all failed a fresh set of attempts (after a fix). */
  retryFailed?: boolean;
  /** Before each run, wait while the rest of the host keeps more than this many cores busy. */
  quietCores?: number;
  /** Start no run after this time (epoch ms); the suite resumes from there next time. */
  until?: number;
}

/** Exit code of a suite that stopped at its deadline with runs left. */
export const STOPPED = 4;

const past = (until?: number) => until !== undefined && Date.now() >= until;

/**
 * Waits for a quiet host: a two-second look, and if that is busy, a full minute of quiet.
 * Returns false when the deadline came first.
 */
export async function waitQuiet(
  limit: number,
  until?: number,
  measure: (ms: number) => Promise<number> = async ms => {
    const [a, t] = [othersCpu(), mono()];
    await sleep(ms);
    return coresBetween(a, othersCpu(), mono() - t);
  },
): Promise<boolean> {
  const first = await measure(2000);
  if (first <= limit) return !past(until);
  log(`the rest of the host keeps ${first.toFixed(1)} cores busy (limit ${limit}); waiting for a quiet minute`);
  const t0 = mono();
  for (let quiet = 0; quiet < 6; ) {
    if (past(until)) return false;
    quiet = (await measure(10_000)) <= limit ? quiet + 1 : 0;
  }
  log(`quiet again after ${((mono() - t0) / 60).toFixed(1)} min`);
  return !past(until);
}

export async function runSuite(host: Host, suite: string, opts: SuiteOpts = {}): Promise<number> {
  const cells = suiteCells(suite).filter(c => !opts.only || opts.only.test(c.id));
  if (!cells.length) throw new Error('no cells to run');
  if (past(opts.until)) {
    log(`${suite}: not started, the deadline has passed`);
    return STOPPED;
  }
  await preflight(host, cells);
  const images = await suiteImages(cells);
  const results = host.results;
  mkdirSync(results, { recursive: true });
  const manifestFile = join(results, 'run-manifest.json');
  let manifest: Manifest;
  if (existsSync(manifestFile)) {
    manifest = JSON.parse(readFileSync(manifestFile, 'utf8')) as Manifest;
    if (manifest.suite !== suite) throw new Error(`${results} holds suite ${manifest.suite}, not ${suite}`);
    for (const [tag, id] of Object.entries(images)) {
      if (manifest.images[tag] && manifest.images[tag] !== id) {
        throw new Error(`${tag} changed since this suite started (${manifest.images[tag]} -> ${id}); use a new BENCH_RESULTS`);
      }
    }
    manifest.images = { ...images, ...manifest.images };
    log(`resuming ${suite} (seed ${manifest.seed})`);
  } else {
    manifest = {
      suite,
      seed: opts.seed ?? `${suite}-${isoNow()}`,
      startedAt: isoNow(),
      commit: host.commit,
      images,
      host: await hostFacts(host),
      ceilings: {},
    };
  }
  const ready = () => (opts.quietCores === undefined ? Promise.resolve(!past(opts.until)) : waitQuiet(opts.quietCores, opts.until));
  if (!(await ready())) {
    log(`${suite}: not started, the host stayed busy until the deadline`);
    return STOPPED;
  }
  for (const p of [...new Set(cells.map(c => c.profile))]) {
    if (p === 'S2' || manifest.ceilings[p]) continue;
    log(`calibrating link ${p} (iperf3, ping)`);
    manifest.ceilings[p] = await linkCeiling(host, p);
    log(`  ${p}: down ${(manifest.ceilings[p]!.downBps / 1e6).toFixed(0)} Mbit/s, up ${(manifest.ceilings[p]!.upBps / 1e6).toFixed(0)} Mbit/s, rtt ${manifest.ceilings[p]!.rttMs[1]} ms`);
  }
  writeFileSync(manifestFile, JSON.stringify(manifest, null, 2));

  const est = estimateSuite(cells);
  log(`${suite}: ${cells.length} cells, ${est.runs} runs, about ${est.hours.toFixed(1)} h before retries`);
  const ctx: Ctx = { host, images };
  const broken = new Set<string>();
  const failures: string[] = [];
  let ran = 0;
  const maxRounds = Math.max(...cells.map(c => c.rounds));
  for (let round = 0; round <= maxRounds; round++) {
    const order = shuffle(
      cells.filter(c => round <= c.rounds),
      prng(`${manifest.seed}/round${round}`),
    );
    for (const cell of order) {
      if (broken.has(cell.id)) continue;
      const prior = attempts(results, cell, round);
      const budget = opts.retryFailed && !prior.some(a => a.status === 'ok') ? prior.length + MAX_ATTEMPTS : MAX_ATTEMPTS;
      if (prior.some(clean) || prior.length >= budget) continue;
      let ok = false;
      for (let attempt = prior.length + 1; attempt <= budget; attempt++) {
        if (!(await ready())) {
          log(`${suite}: stopped at its deadline in round ${round}, after ${ran} runs; run it again to resume`);
          return STOPPED;
        }
        const rec = await runOnce(ctx, cell, round, attempt);
        ran++;
        const dir = runDir(results, cell);
        mkdirSync(dir, { recursive: true });
        writeFileSync(join(dir, `r${round}-a${attempt}.json`), JSON.stringify(rec));
        const what = rec.status === 'failed' ? `FAILED: ${rec.error?.split('\n')[0]}` : rec.tainted.length ? `tainted: ${rec.tainted.join('; ')}` : 'ok';
        const t = rec.timings.client ?? rec.timings.cold ?? rec.timings.allReady;
        log(`[r${round} a${attempt}] ${cell.id} ${t !== undefined ? `${t.toFixed(2)} s ` : ''}${what}`);
        if (rec.status === 'ok') ok = true;
        if (rec.status === 'ok' && !rec.tainted.length) break;
      }
      if (!ok) {
        broken.add(cell.id);
        failures.push(`${cell.id} (round ${round})`);
        log(`giving up on ${cell.id} for this invocation after ${MAX_ATTEMPTS} failed attempts`);
      }
    }
  }
  log(`${suite}: ${ran} runs this invocation; ${failures.length} cell(s) failed`);
  for (const f of failures) log(`  failed: ${f}`);
  return failures.length ? 1 : 0;
}
