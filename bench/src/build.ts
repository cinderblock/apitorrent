// Builds every image from images/versions.json. Base images are pinned by digest, sources
// by SHA-256, git by commit; `docker build` gets them as build args.

import { join } from 'node:path';
import type { Host, Versions } from './config';
import { log, runInherit } from './util';

export interface ImageDef {
  tag: string;
  dir: string;
  /** Build context relative to bench/ (default: the image's own directory). */
  context?: 'repo';
  args: (v: Versions) => Record<string, string>;
}

const src = (v: Versions, name: string) => {
  const s = v.sources[name];
  if (!s) throw new Error(`versions.json has no source ${name}`);
  return s;
};

const lt = (v: Versions, version: string) => {
  const s = src(v, `libtorrent-rasterbar-${version}`);
  return { LT_URL: s.url, LT_SHA256: s.sha256 };
};

const qbt = (v: Versions) => {
  const s = src(v, 'qbittorrent-5.3.1');
  return { QBT_URL: s.url, QBT_SHA256: s.sha256 };
};

/** In build order: base and builder first. */
export const IMAGES: ImageDef[] = [
  { tag: 'apitorrent-bench/base', dir: 'base', args: v => ({ DEBIAN: v.debian, DEBIAN_SNAPSHOT: v.debianSnapshot }) },
  { tag: 'apitorrent-bench/builder', dir: 'builder', args: () => ({}) },
  { tag: 'apitorrent-bench/controller', dir: 'controller', args: v => ({ BUN: v.bun, DOCKER_CLI: v.dockerCli }) },
  { tag: 'apitorrent-bench/tracker', dir: 'tracker', args: v => ({ OPENTRACKER_VERSION: v.debianPackages.opentracker! }) },
  { tag: 'apitorrent-bench/apitorrent', dir: 'apitorrent', context: 'repo', args: v => ({ BUN: v.bun, RUST: v.rust }) },
  { tag: 'apitorrent-bench/qbittorrent', dir: 'qbittorrent', args: v => ({ ...lt(v, '2.1.3'), ...qbt(v) }) },
  { tag: 'apitorrent-bench/qbittorrent-lt12', dir: 'qbittorrent', args: v => ({ ...lt(v, '1.2.20'), ...qbt(v) }) },
  {
    tag: 'apitorrent-bench/transmission',
    dir: 'transmission',
    args: v => {
      const s = src(v, 'transmission-4.1.4');
      return { TR_URL: s.url, TR_SHA256: s.sha256 };
    },
  },
  {
    tag: 'apitorrent-bench/deluge',
    dir: 'deluge',
    args: v => {
      const s = src(v, 'deluge-2.2.0');
      return { ...lt(v, '2.0.16'), DELUGE_URL: s.url, DELUGE_SHA256: s.sha256 };
    },
  },
  {
    tag: 'apitorrent-bench/rtorrent',
    dir: 'rtorrent',
    args: v => {
      const lib = src(v, 'libtorrent-0.16.29');
      const rt = src(v, 'rtorrent-0.16.29');
      return { LIB_URL: lib.url, LIB_SHA256: lib.sha256, RT_URL: rt.url, RT_SHA256: rt.sha256 };
    },
  },
  {
    tag: 'apitorrent-bench/rqbit',
    dir: 'rqbit',
    args: v => {
      const g = v.git.rqbit;
      if (!g) throw new Error('versions.json has no git.rqbit');
      return { RUST: v.rust, RQBIT_REPO: g.repo, RQBIT_COMMIT: g.commit };
    },
  },
];

/** Builds each image in order; a failure doesn't stop the rest, and all failures are thrown at the end. */
export async function buildImages(host: Host, only?: string[]): Promise<void> {
  const failed: string[] = [];
  for (const img of IMAGES) {
    const short = img.tag.split('/')[1]!;
    if (only?.length && !only.includes(short)) continue;
    const dockerfile = join(host.benchDir, 'images', img.dir, 'Dockerfile');
    const context = img.context === 'repo' ? host.repoDir : join(host.benchDir, 'images', img.dir);
    // No provenance or SBOM attestations: they carry the build's time, so every rebuild got a
    // new image ID even with all layers cached, and the suite refused to resume.
    const args = ['docker', 'build', '--provenance=false', '--sbom=false', '-t', img.tag, '-f', dockerfile, '--label', 'apitorrent-bench.image=1'];
    for (const [k, v] of Object.entries(img.args(host.versions))) args.push('--build-arg', `${k}=${v}`);
    args.push(context);
    log(`building ${img.tag}`);
    try {
      await runInherit(args, { DOCKER_BUILDKIT: '1' });
    } catch (e) {
      log(`FAILED ${img.tag}: ${String(e).split('\n')[0]}`);
      failed.push(img.tag);
    }
  }
  if (failed.length) throw new Error(`images failed to build: ${failed.join(', ')}`);
}
