// Benchmark payloads and their .torrent files. Payloads are an OpenSSL ChaCha20 keystream keyed by
// the fixture and file name: incompressible, and the same bytes on every machine. The
// torrents are made by libtorrent's own creator (tools/make_torrents.py, run in the
// Deluge image), private, with our tracker as the only one.

import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import type { Host } from './config';
import { TRACKER_IP, TRACKER_PORT } from './net';
import { GiB, KiB, log, MiB, prng, run } from './util';

export type TorrentVersion = 'v1' | 'v2' | 'hybrid';

export interface FixtureSpec {
  id: string;
  /** One torrent per entry of `torrents`; each is one file or a directory of files. */
  torrents: Array<{ name: string; files: Array<{ path: string; size: number }> }>;
  pieceLength: number;
  version: TorrentVersion;
}

/**
 * The info hashes a client announces for `t`, as hex: the v1 hash and the v2 hash
 * truncated to 20 bytes (a hybrid torrent is announced under both).
 */
export function announceHashes(t: FixtureTorrent): string[] {
  return [t.v1, t.v2?.slice(0, 40)].filter((h): h is string => !!h);
}

export interface FixtureTorrent {
  name: string;
  torrentFile: string;
  size: number;
  v1: string | null;
  v2: string | null;
  /** relative path (inside the save dir) -> sha256 */
  files: Record<string, string>;
}

export interface Fixture {
  id: string;
  dir: string;
  payloadDir: string;
  torrents: FixtureTorrent[];
  totalBytes: number;
}

const single = (id: string, size: number, pieceLength: number, version: TorrentVersion = 'v1'): FixtureSpec => ({
  id,
  pieceLength,
  version,
  torrents: [{ name: `${id}.bin`, files: [{ path: `${id}.bin`, size }] }],
});

function manyFiles(id: string, count: number, total: number, pieceLength: number): FixtureSpec {
  const rand = prng(id);
  const lo = Math.log(16 * KiB);
  const hi = Math.log(10 * MiB);
  const raw = Array.from({ length: count }, () => Math.exp(lo + rand() * (hi - lo)));
  const scale = total / raw.reduce((a, b) => a + b, 0);
  const sizes = raw.map(s => Math.max(1, Math.floor(s * scale)));
  sizes[sizes.length - 1]! += total - sizes.reduce((a, b) => a + b, 0);
  return {
    id,
    pieceLength,
    version: 'v1',
    torrents: [
      {
        name: id,
        files: sizes.map((size, i) => ({ path: `${id}/d${String(i % 10).padStart(2, '0')}/f${String(i).padStart(4, '0')}.bin`, size })),
      },
    ],
  };
}

function manyTorrents(id: string, count: number, size: number, pieceLength: number): FixtureSpec {
  return {
    id,
    pieceLength,
    version: 'v1',
    torrents: Array.from({ length: count }, (_, i) => {
      const name = `${id}-${String(i).padStart(5, '0')}.bin`;
      return { name, files: [{ path: name, size }] };
    }),
  };
}

export const FIXTURES: Record<string, FixtureSpec> = {
  'single-4g': single('single-4g', 4 * GiB, 2 * MiB),
  'single-2g-v2': single('single-2g-v2', 2 * GiB, 1 * MiB, 'v2'),
  'single-2g-hybrid': single('single-2g-hybrid', 2 * GiB, 1 * MiB, 'hybrid'),
  'single-512m': single('single-512m', 512 * MiB, 512 * KiB),
  'single-256m': single('single-256m', 256 * MiB, 512 * KiB),
  'files-1000': manyFiles('files-1000', 1000, 2 * GiB, 1 * MiB),
  // 3, not 4: qBittorrent seeds 3 torrents at once by default, and ootb S4 keeps defaults.
  'seed-3x341m': manyTorrents('seed-3x341m', 3, 341 * MiB, 512 * KiB),
  'burst-100x16m': manyTorrents('burst-100x16m', 100, 16 * MiB, 256 * KiB),
  'loaded-1k': manyTorrents('loaded-1k', 1000, 64 * KiB, 64 * KiB),
  'loaded-10k': manyTorrents('loaded-10k', 10000, 64 * KiB, 64 * KiB),
};

/**
 * Writes one payload file (OpenSSL's ChaCha20 keystream: zeros encrypted with a key derived
 * from `key`, all-zero IV) and returns its sha256.
 */
async function writePayload(path: string, size: number, key: string): Promise<string> {
  mkdirSync(dirname(path), { recursive: true });
  const k = createHash('sha256').update(key).digest('hex');
  await run([
    'sh', '-c', 'head -c "$1" /dev/zero | openssl enc -chacha20 -K "$2" -iv "$3" -out "$4"',
    'payload', String(size), k, '0'.repeat(32), path,
  ]);
  const got = statSync(path).size;
  if (got !== size) throw new Error(`${path}: wrote ${got} bytes, wanted ${size}`);
  return sha256File(path);
}

async function sha256File(path: string): Promise<string> {
  const h = new Bun.CryptoHasher('sha256');
  for await (const chunk of Bun.file(path).stream()) h.update(chunk);
  return h.digest('hex');
}

export function fixtureDir(host: Host, id: string): string {
  return join(host.fixtures, id);
}

export function loadFixture(host: Host, id: string): Fixture {
  const f = join(fixtureDir(host, id), 'fixture.json');
  if (!existsSync(f)) throw new Error(`fixture ${id} isn't built: run \`bench fixtures\``);
  return JSON.parse(readFileSync(f, 'utf8')) as Fixture;
}

/** Builds a fixture if it isn't there yet (payload, then torrents). */
export async function ensureFixture(host: Host, spec: FixtureSpec): Promise<Fixture> {
  const dir = fixtureDir(host, spec.id);
  const done = join(dir, 'fixture.json');
  if (existsSync(done)) return loadFixture(host, spec.id);
  rmSync(dir, { recursive: true, force: true });
  const payloadDir = join(dir, 'payload');
  const torrentDir = join(dir, 'torrents');
  mkdirSync(torrentDir, { recursive: true });
  log(`fixture ${spec.id}: writing payload`);
  const torrents: FixtureTorrent[] = [];
  const jobs: unknown[] = [];
  for (const t of spec.torrents) {
    const files: Record<string, string> = {};
    for (const f of t.files) {
      files[f.path] = await writePayload(join(payloadDir, f.path), f.size, `${spec.id}/${f.path}`);
    }
    const torrentFile = join(torrentDir, `${t.name}.torrent`);
    jobs.push({
      path: `/fixtures/${spec.id}/payload/${t.name}`,
      out: `/fixtures/${spec.id}/torrents/${t.name}.torrent`,
      pieceLength: spec.pieceLength,
      version: spec.version,
      tracker: `http://${TRACKER_IP}:${TRACKER_PORT}/announce`,
    });
    torrents.push({ name: t.name, torrentFile, size: t.files.reduce((a, f) => a + f.size, 0), v1: null, v2: null, files });
  }
  log(`fixture ${spec.id}: making ${torrents.length} torrent(s) with libtorrent`);
  const out = await run(
    [
      'docker', 'run', '--rm', '-i', '--network', 'none',
      '--entrypoint', 'python3',
      '-v', `${host.fixtures}:/fixtures`,
      '-v', `${join(host.benchDir, 'tools')}:/bench-tools:ro`,
      'apitorrent-bench/deluge', '/bench-tools/make_torrents.py',
    ],
    { input: JSON.stringify(jobs) },
  );
  const made = out.stdout.trim().split('\n').map(l => JSON.parse(l) as { out: string; v1: string | null; v2: string | null; size: number });
  if (made.length !== torrents.length) throw new Error(`made ${made.length} torrents, wanted ${torrents.length}`);
  made.forEach((m, i) => {
    const t = torrents[i]!;
    if (m.size !== t.size) throw new Error(`${t.name}: torrent says ${m.size} bytes, payload is ${t.size}`);
    t.v1 = m.v1;
    t.v2 = m.v2;
  });
  const fixture: Fixture = {
    id: spec.id,
    dir,
    payloadDir,
    torrents,
    totalBytes: torrents.reduce((a, t) => a + t.size, 0),
  };
  writeFileSync(done, JSON.stringify(fixture, null, 2));
  return fixture;
}

/** Checks every file of `t` under `saveDir` against the fixture's hashes. */
export async function verifyDownload(saveDir: string, t: FixtureTorrent): Promise<void> {
  for (const [path, want] of Object.entries(t.files)) {
    const file = join(saveDir, path);
    if (!existsSync(file)) throw new Error(`missing ${relative(saveDir, file)}`);
    const got = await sha256File(file);
    if (got !== want) throw new Error(`${path}: sha256 ${got}, expected ${want}`);
  }
}
