// Where things live and which CPUs do what. Paths are the same on the host and inside the
// controller container (bench.sh mounts them at their host paths), because the controller
// hands them to `docker run -v`.

import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

export interface Versions {
  debian: string;
  debianSnapshot: string;
  rust: string;
  bun: string;
  dockerCli: string;
  sources: Record<string, { url: string; sha256: string }>;
  git: Record<string, { repo: string; tag: string; commit: string }>;
  debianPackages: Record<string, string>;
}

export interface CpuPlan {
  /** The client under test: one thread on each of 4 physical cores. */
  cut: number[];
  /** The 1-core sweep. */
  cutOne: number[];
  /** SMT siblings of `cut`: kept idle; load on them taints a run. */
  idle: number[];
  /** Reference peers, router, tracker, controller. */
  aux: number[];
  /** How the plan was chosen, for the manifest. */
  note: string;
}

export interface Host {
  benchDir: string;
  repoDir: string;
  disk: string;
  fixtures: string;
  work: string;
  /** tmpfs directory shared by reference seeders (one copy of each payload in RAM). */
  ram: string;
  results: string;
  /** The repo commit the harness and apitorrent image came from (bench.sh sets it). */
  commit: string;
  mgmtNetwork: string;
  cpus: CpuPlan;
  versions: Versions;
}

export const MGMT_NETWORK = 'apitorrent-bench-mgmt';
/** The management network's subnet: fixed, so client addresses repeat run to run. */
export const MGMT_SUBNET = '10.78.0.0/24';
export const CONTROLLER_MGMT_IP = '10.78.0.2';
export const LABEL = 'apitorrent-bench';
/** bench.sh names the controller container this. */
export const CONTROLLER_NAME = 'apitorrent-bench-controller';
/**
 * Top-level systemd slice for every bench container (bench.sh puts the controller there too).
 * It sits outside system.slice and user.slice, so a host can keep everything else off the
 * client's cores by setting AllowedCPUs on those two slices without touching the bench.
 * No dash in the name: systemd reads dashes as nesting.
 */
export const SLICE = 'apitorrentbench.slice';

export function benchDir(): string {
  return resolve(import.meta.dir, '..');
}

export function loadVersions(dir = benchDir()): Versions {
  return JSON.parse(readFileSync(join(dir, 'images', 'versions.json'), 'utf8')) as Versions;
}

/** Reads the host layout from the environment that bench.sh sets. */
export function loadHost(): Host {
  const dir = benchDir();
  const disk = process.env.BENCH_DISK;
  if (!disk) throw new Error('BENCH_DISK is not set: the mount point of the dedicated ext4 filesystem');
  const results = process.env.BENCH_RESULTS;
  if (!results) throw new Error('BENCH_RESULTS is not set: where this suite writes its results');
  const commit = process.env.BENCH_COMMIT;
  if (!commit) throw new Error('BENCH_COMMIT is not set: the repo commit under test');
  const ram = process.env.BENCH_RAM;
  if (!ram) throw new Error('BENCH_RAM is not set: a tmpfs directory for reference seeders');
  return {
    benchDir: dir,
    repoDir: resolve(dir, '..'),
    disk,
    fixtures: join(disk, 'fixtures'),
    work: join(disk, 'work'),
    ram,
    results,
    commit,
    mgmtNetwork: MGMT_NETWORK,
    cpus: planCpus(),
    versions: loadVersions(dir),
  };
}

export function parseCpuList(s: string): number[] {
  const out: number[] = [];
  for (const part of s.trim().split(',')) {
    if (!part) continue;
    const [a, b] = part.split('-').map(Number);
    if (b === undefined) out.push(a!);
    else for (let i = a!; i <= b; i++) out.push(i);
  }
  return out;
}

export const cpuList = (cpus: number[]) => cpus.join(',');

interface CpuInfo {
  cpu: number;
  core: string;
  l3: string;
  l3Size: number;
}

function readCpus(sys = '/sys/devices/system/cpu'): CpuInfo[] {
  const out: CpuInfo[] = [];
  for (const name of readdirSync(sys)) {
    const m = /^cpu(\d+)$/.exec(name);
    if (!m) continue;
    const base = join(sys, name);
    if (!existsSync(join(base, 'topology'))) continue;
    const read = (p: string) => readFileSync(join(base, p), 'utf8').trim();
    const core = `${read('topology/physical_package_id')}:${read('topology/core_id')}`;
    const l3 = existsSync(join(base, 'cache/index3/shared_cpu_list')) ? read('cache/index3/shared_cpu_list') : 'all';
    const sizeText = existsSync(join(base, 'cache/index3/size')) ? read('cache/index3/size') : '0K';
    out.push({ cpu: Number(m[1]), core, l3, l3Size: parseInt(sizeText, 10) });
  }
  return out.sort((a, b) => a.cpu - b.cpu);
}

/**
 * The client under test gets one thread on each of four physical cores, all sharing one
 * L3 (one CCD). On parts whose CCDs differ (the 7900X3D's V-cache CCD), it's the CCD with
 * the smaller L3: the higher-clocked, more ordinary one. Everything else runs on the other
 * CCD, and the client's SMT siblings stay idle. BENCH_CUT_CPUS / BENCH_AUX_CPUS override.
 */
export function planCpus(): CpuPlan {
  const env = process.env;
  if (env.BENCH_CUT_CPUS && env.BENCH_AUX_CPUS) {
    const cut = parseCpuList(env.BENCH_CUT_CPUS);
    return {
      cut,
      cutOne: [cut[0]!],
      idle: env.BENCH_IDLE_CPUS ? parseCpuList(env.BENCH_IDLE_CPUS) : [],
      aux: parseCpuList(env.BENCH_AUX_CPUS),
      note: 'set by BENCH_CUT_CPUS / BENCH_AUX_CPUS / BENCH_IDLE_CPUS',
    };
  }
  const cpus = readCpus();
  const groups = new Map<string, CpuInfo[]>();
  for (const c of cpus) groups.set(c.l3, [...(groups.get(c.l3) ?? []), c]);
  const ordered = [...groups.values()].sort((a, b) => a[0]!.l3Size - b[0]!.l3Size || b[0]!.cpu - a[0]!.cpu);
  const cutGroup = ordered[0]!;
  const coreOf = new Map(cpus.map(c => [c.cpu, c.core]));
  const firstThreads: number[] = [];
  const seen = new Set<string>();
  for (const c of cutGroup) {
    if (seen.has(c.core)) continue;
    seen.add(c.core);
    firstThreads.push(c.cpu);
  }
  if (firstThreads.length < 5) throw new Error(`need 5+ physical cores in one L3 group, found ${firstThreads.length}`);
  const cut = firstThreads.slice(0, 4);
  const cutCores = new Set(cut.map(c => coreOf.get(c)));
  const idle = cpus.filter(c => cutCores.has(c.core) && !cut.includes(c.cpu)).map(c => c.cpu);
  const aux =
    ordered.length > 1
      ? ordered.slice(1).flat().map(c => c.cpu)
      : cpus.filter(c => !cutCores.has(c.core)).map(c => c.cpu);
  return {
    cut,
    cutOne: [cut[0]!],
    idle,
    aux: aux.sort((a, b) => a - b),
    note:
      ordered.length > 1
        ? `client under test on the L3 group ${cutGroup[0]!.l3} (${cutGroup[0]!.l3Size} KiB L3); others on the rest`
        : 'one L3 group: client under test on 4 cores, others on the remaining cores',
  };
}
