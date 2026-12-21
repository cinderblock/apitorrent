// Measurements taken from outside the clients: cgroup v2 files, /proc, and bt0 counters.
// Nothing here asks a client how it's doing.

import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { SLICE } from './config';
import type { Container } from './docker';
import { pidsOf } from './docker';
import { bt0Counters } from './net';
import { mono, run } from './util';

export interface CgroupStat {
  cpuUsec: number;
  userUsec: number;
  systemUsec: number;
  memCurrent: number;
  anon: number;
  file: number;
  shmem: number;
  slab: number;
  fileMapped: number;
  pgfault: number;
  pgmajfault: number;
  ioReadBytes: number;
  ioWriteBytes: number;
}

function keyed(text: string): Record<string, number> {
  const out: Record<string, number> = {};
  for (const line of text.split('\n')) {
    const [k, v] = line.trim().split(/\s+/);
    if (k && v !== undefined) out[k] = Number(v);
  }
  return out;
}

const readText = (p: string) => readFileSync(p, 'utf8');

/** The cgroup's total CPU time (µs), alone: cheap enough to read every few ms. */
export function cpuUsageUsec(cg: string): number {
  const m = /^usage_usec (\d+)$/m.exec(readText(`${cg}/cpu.stat`));
  if (!m) throw new Error(`no usage_usec in ${cg}/cpu.stat`);
  return Number(m[1]);
}

/**
 * The bench filesystem's block device (MAJ:MIN). io.stat lists every device a cgroup
 * touched, and a loop device's I/O is charged again to the disk under it, so only this
 * one is counted.
 */
let ioDevice: string | undefined;
export function setIoDevice(majMin: string): void {
  if (!/^\d+:\d+$/.test(majMin)) throw new Error(`not a MAJ:MIN device: "${majMin}"`);
  ioDevice = majMin;
}

export function readCgroup(cg: string): CgroupStat {
  const cpu = keyed(readText(`${cg}/cpu.stat`));
  const mem = keyed(readText(`${cg}/memory.stat`));
  if (!ioDevice) throw new Error('the bench disk device is not set (setIoDevice)');
  let rb = 0;
  let wb = 0;
  if (existsSync(`${cg}/io.stat`)) {
    for (const line of readText(`${cg}/io.stat`).split('\n')) {
      if (!line.startsWith(`${ioDevice} `)) continue;
      for (const field of line.split(/\s+/).slice(1)) {
        const [k, v] = field.split('=');
        if (k === 'rbytes') rb += Number(v);
        if (k === 'wbytes') wb += Number(v);
      }
    }
  }
  return {
    cpuUsec: cpu.usage_usec ?? 0,
    userUsec: cpu.user_usec ?? 0,
    systemUsec: cpu.system_usec ?? 0,
    memCurrent: Number(readText(`${cg}/memory.current`).trim()),
    anon: mem.anon ?? 0,
    file: mem.file ?? 0,
    shmem: mem.shmem ?? 0,
    slab: mem.slab ?? 0,
    fileMapped: mem.file_mapped ?? 0,
    pgfault: mem.pgfault ?? 0,
    pgmajfault: mem.pgmajfault ?? 0,
    ioReadBytes: rb,
    ioWriteBytes: wb,
  };
}

export function readCgroupFinal(cg: string): Record<string, unknown> {
  const read = (f: string) => (existsSync(`${cg}/${f}`) ? readText(`${cg}/${f}`) : undefined);
  return {
    memoryPeak: Number(read('memory.peak')?.trim() ?? NaN),
    memoryEvents: keyed(read('memory.events') ?? ''),
    memoryPressure: read('memory.pressure')?.trim(),
    cpuPressure: read('cpu.pressure')?.trim(),
    ioPressure: read('io.pressure')?.trim(),
    memoryMax: read('memory.max')?.trim(),
    cpusetEffective: read('cpuset.cpus.effective')?.trim(),
  };
}

/** Summed /proc/<pid>/io over a container's processes (includes exited threads). */
export function procIo(c: Container): Record<string, number> {
  const sum: Record<string, number> = {};
  for (const pid of pidsOf(c)) {
    try {
      for (const [k, v] of Object.entries(keyed(readText(`/proc/${pid}/io`).replaceAll(':', '')))) {
        sum[k] = (sum[k] ?? 0) + v;
      }
    } catch {
      // A process that exited between listing and reading has nothing left to count.
    }
  }
  return sum;
}

export function openFds(c: Container): number {
  let n = 0;
  for (const pid of pidsOf(c)) {
    try {
      n += readdirSync(`/proc/${pid}/fd`).length;
    } catch {
      // exited
    }
  }
  return n;
}

export function threadCount(c: Container): number {
  let n = 0;
  for (const pid of pidsOf(c)) {
    try {
      n += readdirSync(`/proc/${pid}/task`).length;
    } catch {
      // exited
    }
  }
  return n;
}

/** utime+stime ticks of every thread in a container, keyed by tid, with its name. */
function threadTicks(c: Container): Map<string, { ticks: number; comm: string }> {
  const out = new Map<string, { ticks: number; comm: string }>();
  for (const pid of pidsOf(c)) {
    let tids: string[];
    try {
      tids = readdirSync(`/proc/${pid}/task`);
    } catch {
      continue;
    }
    for (const tid of tids) {
      try {
        const stat = readText(`/proc/${pid}/task/${tid}/stat`);
        const rest = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
        // Fields after the command: state is [0]; utime is field 14 overall, [11] here.
        const comm = stat.slice(stat.indexOf('(') + 1, stat.lastIndexOf(')'));
        out.set(tid, { ticks: Number(rest[11]) + Number(rest[12]), comm });
      } catch {
        // exited
      }
    }
  }
  return out;
}

interface CpuTimes {
  task: number; // user + nice + system
  irq: number; // irq + softirq
  total: number;
}

function perCpuTimes(): Map<number, CpuTimes> {
  const out = new Map<number, CpuTimes>();
  for (const line of readText('/proc/stat').split('\n')) {
    const m = /^cpu(\d+)\s+(.*)$/.exec(line);
    if (!m) continue;
    const f = m[2]!.split(/\s+/).map(Number);
    const [user, nice, system, idle, iowait, irq, softirq, steal] = f as [number, number, number, number, number, number, number, number];
    out.set(Number(m[1]), {
      task: user + nice + system,
      irq: irq + softirq,
      total: user + nice + system + idle + iowait + irq + softirq + steal,
    });
  }
  return out;
}

const TICK = 100; // USER_HZ

export interface Sample {
  t: number;
  rx: number;
  tx: number;
  cg?: CgroupStat;
  fds?: number;
  threads?: number;
  /** Busiest single thread of any reference peer over the last second, in % of a core. */
  refMaxThreadPct?: number;
  /** That thread: container and thread name. */
  refMaxThread?: string;
  /** CPU used on the client's cores by anything outside its cgroup, % of those cores. */
  outsideCutPct?: number;
  /** CPU used on the idle SMT siblings, % of those CPUs. */
  siblingsPct?: number;
  /** Cores kept busy by the rest of the host, anywhere on it: shared cache and memory reach past the pinning. */
  hostCores?: number;
}

export interface SamplerOpts {
  cut: Container;
  refs: Container[];
  cutCpus: number[];
  idleCpus: number[];
}

/**
 * Samples bt0 counters at 10 Hz (for wire timing) and everything else at 1 Hz. File reads
 * only, no forks, from a process pinned to the other CCD.
 */
export class Sampler {
  readonly samples: Sample[] = [];
  private fast?: ReturnType<typeof setInterval>;
  private slow?: ReturnType<typeof setInterval>;
  private prevThreads = new Map<string, Map<string, { ticks: number; comm: string }>>();
  private prevCpu = perCpuTimes();
  private prevOthers = othersCpu();
  private prevCut?: CgroupStat;
  private prevT = mono();
  readonly t0 = mono();

  constructor(private opts: SamplerOpts) {}

  start(): void {
    this.prevCut = readCgroup(this.opts.cut.cgroup);
    for (const r of this.opts.refs) this.prevThreads.set(r.name, threadTicks(r));
    this.fast = setInterval(() => this.tickFast(), 100);
    this.slow = setInterval(() => this.tickSlow(), 1000);
  }

  stop(): Sample[] {
    clearInterval(this.fast);
    clearInterval(this.slow);
    return this.samples;
  }

  private counters() {
    const c = bt0Counters(this.opts.cut.pid);
    return { rx: c.rxBytes, tx: c.txBytes };
  }

  private tickFast(): void {
    try {
      this.samples.push({ t: mono() - this.t0, ...this.counters() });
    } catch {
      // The container is going away.
    }
  }

  private tickSlow(): void {
    try {
      const now = mono();
      const dt = now - this.prevT;
      this.prevT = now;
      const cg = readCgroup(this.opts.cut.cgroup);
      let refMax = 0;
      let refMaxThread: string | undefined;
      for (const r of this.opts.refs) {
        const cur = threadTicks(r);
        const prev = this.prevThreads.get(r.name) ?? new Map();
        for (const [tid, { ticks, comm }] of cur) {
          const pct = ((ticks - (prev.get(tid)?.ticks ?? ticks)) / TICK / dt) * 100;
          if (pct > refMax) {
            refMax = pct;
            refMaxThread = `${r.name}:${comm}`;
          }
        }
        this.prevThreads.set(r.name, cur);
      }
      const cpu = perCpuTimes();
      const busy = (cpus: number[]) =>
        cpus.reduce((s, n) => s + ((cpu.get(n)?.task ?? 0) - (this.prevCpu.get(n)?.task ?? 0)), 0) / TICK;
      const cutBusyS = busy(this.opts.cutCpus);
      const cutOwnS = (cg.cpuUsec - (this.prevCut?.cpuUsec ?? cg.cpuUsec)) / 1e6;
      const outside = Math.max(0, cutBusyS - cutOwnS);
      const siblings = this.opts.idleCpus.length ? busy(this.opts.idleCpus) : 0;
      const others = othersCpu();
      const hostCores = coresBetween(this.prevOthers, others, dt);
      this.prevOthers = others;
      this.prevCpu = cpu;
      this.prevCut = cg;
      this.samples.push({
        t: now - this.t0,
        ...this.counters(),
        cg,
        fds: openFds(this.opts.cut),
        threads: threadCount(this.opts.cut),
        refMaxThreadPct: refMax,
        refMaxThread,
        outsideCutPct: (outside / (dt * this.opts.cutCpus.length)) * 100,
        hostCores,
        siblingsPct: this.opts.idleCpus.length ? (siblings / (dt * this.opts.idleCpus.length)) * 100 : 0,
      });
    } catch {
      // The container is going away.
    }
  }
}

/** Bytes of these files that are in the page cache (util-linux `fincore`, i.e. mincore(2)). */
export async function residentBytes(files: string[]): Promise<number> {
  if (!files.length) throw new Error('residentBytes: no files');
  const out = await run(['fincore', '--bytes', '--noheadings', '--raw', '--output', 'RES', ...files]);
  const lines = out.stdout.trim().split(/\r?\n/);
  if (lines.length !== files.length) throw new Error(`fincore: ${lines.length} lines for ${files.length} files: ${out.stdout}`);
  return lines.reduce((sum, l) => {
    const n = Number(l.trim());
    if (!Number.isFinite(n)) throw new Error(`fincore: unexpected line ${l}`);
    return sum + n;
  }, 0);
}

/** CPU time (µs) used so far by everything on the host outside the bench, per top-level cgroup. */
export function othersCpu(root = '/sys/fs/cgroup', bench: string = SLICE): Map<string, number> {
  const out = new Map<string, number>();
  for (const name of readdirSync(root)) {
    if (name === bench || !/\.(slice|scope)$/.test(name)) continue;
    const m = /^usage_usec (\d+)/m.exec(readText(`${root}/${name}/cpu.stat`));
    if (!m) throw new Error(`${root}/${name}/cpu.stat has no usage_usec`);
    out.set(name, Number(m[1]));
  }
  if (!out.size) throw new Error(`no cgroups besides ${bench} under ${root}`);
  return out;
}

/** Cores the rest of the host kept busy between two readings, on average. */
export function coresBetween(a: Map<string, number>, b: Map<string, number>, seconds: number): number {
  let us = 0;
  for (const [name, v] of b) us += Math.max(0, v - (a.get(name) ?? v));
  return us / 1e6 / seconds;
}

/** Host facts for the manifest. */
export function hostLoad(): Record<string, unknown> {
  return {
    loadavg: readText('/proc/loadavg').trim(),
    meminfo: Object.fromEntries(
      readText('/proc/meminfo')
        .split('\n')
        .slice(0, 6)
        .map(l => l.split(/:\s+/))
        .filter(p => p.length === 2),
    ),
  };
}

/** CPU clock and package temperature, if the host exposes them. */
export function cpuState(cpus: number[]): Record<string, unknown> {
  const freq: Record<number, number> = {};
  for (const n of cpus) {
    const p = `/sys/devices/system/cpu/cpu${n}/cpufreq/scaling_cur_freq`;
    if (existsSync(p)) freq[n] = Number(readText(p).trim());
  }
  const temps: Record<string, number> = {};
  const hw = '/sys/class/hwmon';
  if (existsSync(hw)) {
    for (const d of readdirSync(hw)) {
      try {
        const name = readText(`${hw}/${d}/name`).trim();
        if (!['k10temp', 'coretemp', 'nvme'].includes(name)) continue;
        const t1 = `${hw}/${d}/temp1_input`;
        if (existsSync(t1)) temps[`${name}:${d}`] = Number(readText(t1).trim()) / 1000;
      } catch {
        // not readable
      }
    }
  }
  return { freqKHz: freq, tempsC: temps };
}
