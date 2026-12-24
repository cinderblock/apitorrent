// Container lifecycle through the Docker CLI. Every container and network the harness
// makes carries the `apitorrent-bench` label, so `bench clean` can find all of them.

import { readFileSync } from 'node:fs';
import { CONTROLLER_NAME, LABEL, SLICE } from './config';
import { run } from './util';

export interface ContainerSpec {
  name: string;
  image: string;
  cpus: number[];
  network: string;
  /** Fixed address on `network` (the management network has a fixed subnet). */
  ip?: string;
  /** host path -> container path (append ":ro" to the container path for read-only) */
  binds?: Record<string, string>;
  /** container path -> size (tmpfs), e.g. "/data" -> "12g" */
  tmpfs?: Record<string, string>;
  env?: Record<string, string>;
  cmd?: string[];
  /** e.g. "512m": sets memory.max (and no swap). */
  memory?: string;
  stopSignal?: string;
  labels?: Record<string, string>;
  /** Replaces the image's entrypoint (the router and probes skip bench-entry). */
  entrypoint?: string;
}

export interface Container {
  name: string;
  id: string;
  /** Host PID of the container's init. */
  pid: number;
  /** cgroup v2 directory on the host, e.g. /sys/fs/cgroup/apitorrentbench.slice/docker-<id>.scope */
  cgroup: string;
  ip: string;
}

export async function startContainer(spec: ContainerSpec): Promise<Container> {
  const args = [
    'docker', 'run', '--detach', '--init',
    '--name', spec.name,
    '--label', `${LABEL}=1`,
    '--cgroup-parent', SLICE,
    '--network', spec.network,
    ...(spec.ip ? ['--ip', spec.ip] : []),
    '--cpuset-cpus', spec.cpus.join(','),
    '--ulimit', 'nofile=65536:65536',
    '--stop-timeout', '120',
    '--log-driver', 'json-file', '--log-opt', 'max-size=20m',
  ];
  for (const [k, v] of Object.entries(spec.labels ?? {})) args.push('--label', `${k}=${v}`);
  for (const [host, ctr] of Object.entries(spec.binds ?? {})) args.push('-v', `${host}:${ctr}`);
  for (const [ctr, size] of Object.entries(spec.tmpfs ?? {})) args.push('--tmpfs', `${ctr}:rw,size=${size},mode=1777`);
  for (const [k, v] of Object.entries(spec.env ?? {})) args.push('-e', `${k}=${v}`);
  if (spec.memory) args.push('--memory', spec.memory, '--memory-swap', spec.memory);
  if (spec.stopSignal) args.push('--stop-signal', spec.stopSignal);
  if (spec.entrypoint) args.push('--entrypoint', spec.entrypoint);
  args.push(spec.image, ...(spec.cmd ?? []));
  const id = (await run(args)).stdout.trim();
  return inspect(spec.name, id);
}

export async function inspect(name: string, id?: string): Promise<Container> {
  const out = await run([
    'docker', 'inspect', '-f',
    '{{.Id}} {{.State.Pid}} {{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}',
    name,
  ]);
  const [fullId, pidText, ip] = out.stdout.trim().split(/\s+/);
  const pid = Number(pidText);
  if (!pid) throw new Error(`container ${name} has no PID (not running?)`);
  return { name, id: id ?? fullId!, pid, cgroup: cgroupOf(pid), ip: ip ?? '' };
}

/** The cgroup v2 directory a host PID is in. */
export function cgroupOf(pid: number): string {
  const text = readFileSync(`/proc/${pid}/cgroup`, 'utf8');
  const line = text.split('\n').find(l => l.startsWith('0::'));
  if (!line) throw new Error(`PID ${pid} has no cgroup v2 entry: ${text}`);
  return `/sys/fs/cgroup${line.slice(3)}`;
}

/** Every PID in a container's cgroup. */
export function pidsOf(c: Container): number[] {
  return readFileSync(`${c.cgroup}/cgroup.procs`, 'utf8')
    .split('\n')
    .filter(Boolean)
    .map(Number);
}

export async function stopContainer(name: string, timeoutS = 120): Promise<void> {
  await run(['docker', 'stop', '-t', String(timeoutS), name]);
}

/**
 * Stops a container and checks the client shut down by itself: 137 means it was still
 * running at the timeout and Docker killed it. Returns the exit code.
 */
export async function stopGracefully(name: string, timeoutS: number): Promise<number> {
  await stopContainer(name, timeoutS);
  const code = Number((await run(['docker', 'inspect', '-f', '{{.State.ExitCode}}', name])).stdout.trim());
  if (code === 137) throw new Error(`${name} didn't stop within ${timeoutS} s and was killed`);
  return code;
}

export async function removeContainer(name: string): Promise<void> {
  await run(['docker', 'rm', '-f', '-v', name], { allowFail: true });
}

export async function exec(name: string, cmd: string[], input?: string): Promise<string> {
  const args = ['docker', 'exec'];
  if (input !== undefined) args.push('-i');
  args.push(name, ...cmd);
  return (await run(args, { input })).stdout;
}

export async function containerLogs(name: string): Promise<string> {
  const r = await run(['docker', 'logs', '--tail', '200', name], { allowFail: true });
  return r.stdout + r.stderr;
}

/** Every line of a container's log that matches. */
export async function logLines(name: string, wanted: RegExp): Promise<string[]> {
  const r = await run(['docker', 'logs', name]);
  // No colors: a pattern may span them.
  const lines = Bun.stripANSI(r.stdout + r.stderr).split('\n');
  return lines.filter(l => wanted.test(l));
}

export async function imageId(image: string): Promise<string> {
  return (await run(['docker', 'image', 'inspect', '-f', '{{.Id}}', image])).stdout.trim();
}

/**
 * All labelled containers, for cleanup. Images carry a different label key
 * (`apitorrent-bench.image`), since containers inherit their image's labels; the
 * controller is excluded by name as well.
 */
export async function labelledContainers(): Promise<string[]> {
  const out = await run(['docker', 'ps', '-a', '--filter', `label=${LABEL}`, '--format', '{{.Names}}']);
  return out.stdout.split('\n').filter(n => n && n !== CONTROLLER_NAME);
}

export async function removeAllLabelled(): Promise<void> {
  const names = await labelledContainers();
  if (names.length) await run(['docker', 'rm', '-f', '-v', ...names]);
}

/**
 * Settles with `work`, or rejects as soon as the container stops running, so a client
 * that dies at startup fails now instead of after the caller's readiness timeout.
 */
export async function whileRunning<T>(name: string, work: Promise<T>): Promise<T> {
  let settled = false;
  const watch = (async (): Promise<never> => {
    for (;;) {
      await Bun.sleep(500);
      if (settled) return new Promise<never>(() => {});
      const r = await run(['docker', 'inspect', '-f', '{{.State.Status}} {{.State.ExitCode}}', name], { allowFail: true });
      const [status, code] = r.stdout.trim().split(' ');
      if (status !== 'running') throw new Error(`container ${name} is ${status || 'gone'} (exit code ${code ?? '?'})`);
    }
  })();
  try {
    return await Promise.race([work, watch]);
  } finally {
    settled = true;
  }
}

/** Starts a stopped container again (same writable layer, new PID and network namespace). */
export async function restartStopped(name: string): Promise<Container> {
  await run(['docker', 'start', name]);
  return inspect(name);
}
