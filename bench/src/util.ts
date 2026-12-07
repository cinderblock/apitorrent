// Small helpers shared by the harness. Everything here fails loudly: a command that exits
// non-zero throws with its output, so a broken run never turns into a quiet bad number.

export interface RunResult {
  stdout: string;
  stderr: string;
  code: number;
}

/** Runs a command and returns its output; throws if it exits non-zero (unless `allowFail`). */
export async function run(
  cmd: string[],
  opts: { input?: string | Uint8Array; allowFail?: boolean; env?: Record<string, string> } = {},
): Promise<RunResult> {
  const proc = Bun.spawn(cmd, {
    stdin: opts.input === undefined ? 'ignore' : 'pipe',
    stdout: 'pipe',
    stderr: 'pipe',
    env: opts.env ? { ...process.env, ...opts.env } : undefined,
  });
  if (opts.input !== undefined && proc.stdin) {
    proc.stdin.write(opts.input);
    await proc.stdin.end();
  }
  const [stdout, stderr, code] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  if (code !== 0 && !opts.allowFail) {
    throw new Error(`${cmd.join(' ')} exited ${code}\n${stderr || stdout}`);
  }
  return { stdout, stderr, code };
}

/** Like `run`, but streams output to this process's stdout/stderr (for long builds). */
export async function runInherit(cmd: string[], env?: Record<string, string>): Promise<void> {
  const proc = Bun.spawn(cmd, {
    stdout: 'inherit',
    stderr: 'inherit',
    env: env ? { ...process.env, ...env } : undefined,
  });
  const code = await proc.exited;
  if (code !== 0) throw new Error(`${cmd.join(' ')} exited ${code}`);
}

export const sleep = (ms: number) => new Promise<void>(r => setTimeout(r, ms));

/** Monotonic seconds, for durations. */
export const mono = () => performance.now() / 1000;

/** Wall-clock UTC ISO-8601, for records. */
export const isoNow = () => new Date().toISOString();

export function log(...parts: unknown[]): void {
  console.log(`[${isoNow()}]`, ...parts);
}

/** Polls `check` until it returns a value (not undefined) or `timeoutS` passes. */
export async function waitFor<T>(
  what: string,
  timeoutS: number,
  check: () => Promise<T | undefined>,
  intervalMs = 100,
): Promise<T> {
  const deadline = mono() + timeoutS;
  let last: unknown;
  for (;;) {
    try {
      const v = await check();
      if (v !== undefined) return v;
    } catch (e) {
      last = e;
    }
    if (mono() > deadline) {
      throw new Error(`timed out after ${timeoutS} s waiting for ${what}${last ? `: ${String(last)}` : ''}`);
    }
    await sleep(intervalMs);
  }
}

/** A seeded PRNG (SplitMix64 folded to 53-bit floats), so fixtures and orders repeat. */
export function prng(seed: string): () => number {
  let h = 0xcbf29ce484222325n;
  for (const c of new TextEncoder().encode(seed)) {
    h ^= BigInt(c);
    h = (h * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  let state = h;
  return () => {
    state = (state + 0x9e3779b97f4a7c15n) & 0xffffffffffffffffn;
    let z = state;
    z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & 0xffffffffffffffffn;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & 0xffffffffffffffffn;
    z ^= z >> 31n;
    return Number(z >> 11n) / 2 ** 53;
  };
}

/** Fisher–Yates with a seeded PRNG; returns a new array. */
export function shuffle<T>(items: readonly T[], rand: () => number): T[] {
  const out = [...items];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(rand() * (i + 1));
    [out[i], out[j]] = [out[j]!, out[i]!];
  }
  return out;
}

export function must<T>(v: T | undefined | null, what: string): T {
  if (v === undefined || v === null) throw new Error(`missing ${what}`);
  return v;
}

export const KiB = 1024;
export const MiB = 1024 * KiB;
export const GiB = 1024 * MiB;

/** Stable JSON for hashing configs: object keys sorted. */
export function stableJson(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(stableJson).join(',')}]`;
  if (v && typeof v === 'object') {
    const o = v as Record<string, unknown>;
    return `{${Object.keys(o)
      .sort()
      .filter(k => o[k] !== undefined)
      .map(k => `${JSON.stringify(k)}:${stableJson(o[k])}`)
      .join(',')}}`;
  }
  return JSON.stringify(v);
}

export function sha256Hex(data: string | Uint8Array): string {
  return new Bun.CryptoHasher('sha256').update(data).digest('hex');
}
