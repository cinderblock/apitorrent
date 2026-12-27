// The test matrix: every cell (one client in one configuration of one scenario), grouped
// into suites that fit a night each. plans/client-benchmarks.md has the reasoning.

import { CLIENTS, MAIN, SAME_STACK, type ClientId } from './clients';
import type { ClientConfig, Encryption, Tier, Transport } from './clients/types';
import type { LinkShape } from './net';

export type Kind = 'download' | 'seed' | 'loaded' | 'recheck';
export type ProfileId = 'P1' | 'P2' | 'P3' | 'S2';
export type Storage = 'ext4' | 'tmpfs';

export interface Peer {
  client: ClientId;
  /** One-way delay of this peer's link, ms. */
  oneWayMs: number;
  /** Upload rate of this peer's link, Mbit/s (undefined: unshaped). */
  upMbit?: number;
  /** Download rate of this peer's link, Mbit/s (undefined: unshaped). */
  downMbit?: number;
}

/** Seconds from the first add. */
export interface Flow {
  startS: number;
  forS: number;
}

export interface Cell {
  id: string;
  scenario: string;
  kind: Kind;
  client: ClientId;
  cfg: ClientConfig;
  fixture: string;
  profile: ProfileId;
  storage: Storage;
  /** Download: seeders. Seed: leechers. */
  peers: Peer[];
  /** Download: leechers that already download from the seeders, and take their upload slots. */
  rivals?: Peer[];
  /** Download: upload slots of each (Transmission) seeder, instead of the equalized ones. */
  seederSlots?: number;
  /** Download: one TCP download from elsewhere that shares the client's link. */
  flow?: Flow;
  cores: 1 | 4;
  memory?: string;
  rounds: number;
  /** Loaded: idle window, seconds (measured in rounds 1-5; startup and API latency every round). */
  idleS?: number;
  /** Marked in reports: the reference shares this client's stack. */
  sameStack: boolean;
  note?: string;
}

/** The client's link in each profile. */
export function cutLink(p: ProfileId): { up: LinkShape; down: LinkShape; offloads: boolean } {
  switch (p) {
    case 'P1':
      return { up: { rateMbit: 1000, oneWayMs: 5 }, down: { rateMbit: 1000, oneWayMs: 5 }, offloads: false };
    case 'P2':
      return {
        up: { rateMbit: 200, oneWayMs: 10, lossPct: 0.05 },
        down: { rateMbit: 200, oneWayMs: 10, lossPct: 0.05 },
        offloads: false,
      };
    case 'S2':
      return { up: { rateMbit: 1000, oneWayMs: 2.5 }, down: { rateMbit: 1000, oneWayMs: 2.5 }, offloads: false };
    case 'P3':
      return { up: { oneWayMs: 0 }, down: { oneWayMs: 0 }, offloads: true };
  }
}

/** Round-trip time between the client and a peer, for queue sizing and the record. */
export function rttMs(p: ProfileId, peer: Peer): number {
  return 2 * (cutLink(p).up.oneWayMs + peer.oneWayMs);
}

const ref = (client: ClientId, profile: ProfileId): Peer => ({
  client,
  oneWayMs: profile === 'P3' ? 0 : profile === 'P2' ? 10 : 5,
});

/** The reference from the other stack. */
function crossRef(c: ClientId): ClientId {
  return (SAME_STACK[c] ?? []).includes('qbittorrent') ? 'transmission' : 'qbittorrent';
}

interface CellOpts {
  scenario: string;
  kind: Kind;
  tier: Tier;
  transport?: Transport;
  encryption?: Encryption;
  fixture: string;
  profile: ProfileId;
  storage: Storage;
  peers: Peer[];
  rivals?: Peer[];
  seederSlots?: number;
  flow?: Flow;
  utpToTcp?: boolean;
  utpAckEvery?: 1 | 2 | 4;
  cores?: 1 | 4;
  memory?: string;
  rounds: number;
  idleS?: number;
  note?: string;
}

function cell(client: ClientId, o: CellOpts): Cell {
  const cfg: ClientConfig = {
    tier: o.tier,
    transport: o.transport ?? 'default',
    encryption: o.encryption ?? (o.tier === 'ootb' ? 'default' : 'off'),
    ...(o.utpToTcp === undefined ? {} : { utpToTcp: o.utpToTcp }),
    ...(o.utpAckEvery === undefined ? {} : { utpAckEvery: o.utpAckEvery }),
  };
  const refs = [...new Set(o.peers.map(p => p.client))].join('+');
  const parts = [
    o.scenario, o.tier, `${cfg.transport}`, `enc-${cfg.encryption}`, o.fixture, o.profile, o.storage,
    `peers-${refs}`, `cpu${o.cores ?? 4}`, o.memory ? `mem${o.memory}` : '',
    o.utpToTcp === undefined ? '' : `to-tcp-${o.utpToTcp ? 'on' : 'off'}`,
    o.utpAckEvery === undefined ? '' : `ack-${o.utpAckEvery}`, client,
  ].filter(Boolean);
  return {
    id: parts.join('/'),
    scenario: o.scenario,
    kind: o.kind,
    client,
    cfg,
    fixture: o.fixture,
    profile: o.profile,
    storage: o.storage,
    peers: o.peers,
    rivals: o.rivals,
    seederSlots: o.seederSlots,
    ...(o.flow === undefined ? {} : { flow: o.flow }),
    cores: o.cores ?? 4,
    memory: o.memory,
    rounds: o.rounds,
    idleS: o.idleS,
    sameStack: o.peers.some(p => (SAME_STACK[client] ?? []).includes(p.client)),
    note: o.note,
  };
}

const supports = (c: ClientId, what: 'utp' | 'encryption' | 'v2' | 'hybrid' | 'recheck') => CLIENTS[c].support[what];

function s1(): Cell[] {
  const out: Cell[] = [];
  for (const r of ['qbittorrent', 'transmission'] as const) {
    for (const c of MAIN) {
      const base = { scenario: 'S1', kind: 'download' as const, fixture: 'single-4g', rounds: 5 };
      out.push(cell(c, { ...base, tier: 'ootb', profile: 'P1', storage: 'ext4', peers: [ref(r, 'P1')] }));
      out.push(cell(c, { ...base, tier: 'equalized', transport: 'tcp', profile: 'P1', storage: 'ext4', peers: [ref(r, 'P1')] }));
      if (supports(c, 'utp')) {
        out.push(cell(c, { ...base, tier: 'equalized', transport: 'utp', profile: 'P1', storage: 'ext4', peers: [ref(r, 'P1')] }));
      }
    }
  }
  for (const c of MAIN) {
    const peers = [ref(crossRef(c), 'P1')];
    out.push(cell(c, { scenario: 'S1-ceiling', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-4g', profile: 'P3', storage: 'tmpfs', peers: [ref(crossRef(c), 'P3')], rounds: 5 }));
    out.push(cell(c, { scenario: 'S1-mem512', kind: 'download', tier: 'ootb', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers, memory: '512m', rounds: 5 }));
    out.push(cell(c, { scenario: 'S1-1core', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers, cores: 1, rounds: 5 }));
  }
  return out;
}

/** Encryption forced, against the cross-stack reference; its baseline is S1 equalized TCP. */
function s8(): Cell[] {
  const out: Cell[] = [];
  for (const c of MAIN.filter(c => supports(c, 'encryption'))) {
    out.push(cell(c, { scenario: 'S8', kind: 'download', tier: 'equalized', transport: 'tcp', encryption: 'required', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers: [ref(crossRef(c), 'P1')], rounds: 5 }));
    out.push(cell(c, { scenario: 'S8-1core', kind: 'download', tier: 'equalized', transport: 'tcp', encryption: 'required', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers: [ref(crossRef(c), 'P1')], cores: 1, rounds: 5 }));
  }
  return out;
}

const S2_SEEDERS: Peer[] = [
  { client: 'qbittorrent', oneWayMs: 5, upMbit: 300 }, // 15 ms RTT
  { client: 'transmission', oneWayMs: 12.5, upMbit: 300 }, // 30 ms
  { client: 'qbittorrent', oneWayMs: 27.5, upMbit: 300 }, // 60 ms
  { client: 'transmission', oneWayMs: 47.5, upMbit: 300 }, // 100 ms
];

const POOL = (n: number, profile: ProfileId): Peer[] =>
  Array.from({ length: n }, (_, i) => ref(i % 2 ? 'transmission' : 'qbittorrent', profile));

/**
 * Seed cells: equalized runs the whole swarm over TCP (the references follow the cell's
 * transport in seed cells). Transmission leechers dial a seeder over uTP only and never fall
 * back to TCP at encryption 0, so with uTP on, seeders without uTP got no Transmission
 * leechers, and seeders with it served a different uTP/TCP mix than those without. ootb
 * keeps every client's default transport.
 */
const seedTransport = (tier: 'ootb' | 'equalized') => (tier === 'equalized' ? { transport: 'tcp' as const } : {});

function night2(): Cell[] {
  const out: Cell[] = [];
  for (const c of MAIN) {
    for (const tier of ['ootb', 'equalized'] as const) {
      out.push(cell(c, { scenario: 'S2', kind: 'download', tier, fixture: 'single-4g', profile: 'S2', storage: 'ext4', peers: S2_SEEDERS, rounds: 5 }));
      out.push(cell(c, { scenario: 'S4', kind: 'seed', tier, ...seedTransport(tier), fixture: 'seed-3x341m', profile: 'P1', storage: 'ext4', peers: POOL(8, 'P1'), rounds: 5 }));
    }
    out.push(cell(c, { scenario: 'S4', kind: 'seed', tier: 'equalized', transport: 'tcp', fixture: 'seed-3x341m', profile: 'P1', storage: 'tmpfs', peers: POOL(8, 'P1'), rounds: 5 }));
    out.push(cell(c, { scenario: 'S3', kind: 'download', tier: 'equalized', fixture: 'files-1000', profile: 'P1', storage: 'ext4', peers: POOL(4, 'P1'), rounds: 5 }));
    out.push(cell(c, { scenario: 'S9', kind: 'download', tier: 'equalized', fixture: 'burst-100x16m', profile: 'P1', storage: 'ext4', peers: POOL(2, 'P1'), rounds: 5 }));
    if (supports(c, 'v2')) out.push(cell(c, { scenario: 'S10-v2', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-2g-v2', profile: 'P1', storage: 'ext4', peers: [ref('qbittorrent', 'P1')], rounds: 5 }));
    if (supports(c, 'hybrid')) out.push(cell(c, { scenario: 'S10-hybrid', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-2g-hybrid', profile: 'P1', storage: 'ext4', peers: [ref('qbittorrent', 'P1')], rounds: 5 }));
  }
  return out;
}

function night3(): Cell[] {
  const out: Cell[] = [];
  for (const c of MAIN) {
    const loaded = { kind: 'loaded' as const, tier: 'equalized' as const, profile: 'P1' as const, storage: 'ext4' as const, peers: [] };
    out.push(cell(c, { ...loaded, scenario: 'S5-0', fixture: 'none', rounds: 7, idleS: 180 }));
    out.push(cell(c, { ...loaded, scenario: 'S5-1k', fixture: 'loaded-1k', rounds: 7, idleS: 180 }));
    if (supports(c, 'recheck')) {
      const recheck = { kind: 'recheck' as const, tier: 'equalized' as const, fixture: 'single-4g', profile: 'P1' as const, storage: 'ext4' as const, peers: [], rounds: 7 };
      out.push(cell(c, { ...recheck, scenario: 'S6' }));
      out.push(cell(c, { ...recheck, scenario: 'S6-1core', cores: 1 }));
    }
    for (const r of ['qbittorrent', 'transmission'] as const) {
      for (const transport of ['tcp', 'utp'] as const) {
        if (transport === 'utp' && !supports(c, 'utp')) continue;
        out.push(cell(c, { scenario: 'S7', kind: 'download', tier: 'equalized', transport, fixture: 'single-512m', profile: 'P2', storage: 'ext4', peers: [ref(r, 'P2')], rounds: 7 }));
      }
    }
  }
  return out;
}

function night4(): Cell[] {
  const out: Cell[] = [];
  for (const c of MAIN) {
    out.push(cell(c, { scenario: 'S5-10k', kind: 'loaded', tier: 'equalized', fixture: 'loaded-10k', profile: 'P1', storage: 'ext4', peers: [], rounds: 7, idleS: 310 }));
  }
  // Appendix: qBittorrent on libtorrent 1.2, the build qBittorrent suggests for heavy seeding.
  const lt12: ClientId = 'qbittorrent-lt12';
  for (const r of ['qbittorrent', 'transmission'] as const) {
    out.push(cell(lt12, { scenario: 'S1', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers: [ref(r, 'P1')], rounds: 5 }));
  }
  out.push(cell(lt12, { scenario: 'S4', kind: 'seed', tier: 'equalized', transport: 'tcp', fixture: 'seed-3x341m', profile: 'P1', storage: 'ext4', peers: POOL(8, 'P1'), rounds: 5 }));
  out.push(cell(lt12, { scenario: 'S6', kind: 'recheck', tier: 'equalized', fixture: 'single-4g', profile: 'P1', storage: 'ext4', peers: [], rounds: 7 }));
  return out;
}

/** A small end-to-end pass over every client and every kind of run. */
function smoke(): Cell[] {
  const out: Cell[] = [];
  for (const c of [...MAIN, 'qbittorrent-lt12' as const]) {
    out.push(cell(c, { scenario: 'smoke-dl', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-256m', profile: 'P1', storage: 'ext4', peers: [ref(crossRef(c), 'P1')], rounds: 1 }));
  }
  for (const c of ['apitorrent', 'qbittorrent'] as const) {
    out.push(cell(c, { scenario: 'smoke-utp', kind: 'download', tier: 'equalized', transport: 'utp', fixture: 'single-256m', profile: 'P1', storage: 'tmpfs', peers: [ref('transmission', 'P1')], rounds: 1 }));
    out.push(cell(c, { scenario: 'smoke-seed', kind: 'seed', tier: 'equalized', transport: 'tcp', fixture: 'seed-3x341m', profile: 'P1', storage: 'ext4', peers: POOL(2, 'P1'), rounds: 1 }));
    // 512 MiB: a warm recheck of 256 MiB can finish before the first status poll sees it.
    out.push(cell(c, { scenario: 'smoke-recheck', kind: 'recheck', tier: 'equalized', fixture: 'single-512m', profile: 'P1', storage: 'ext4', peers: [], rounds: 1 }));
    out.push(cell(c, { scenario: 'smoke-loaded', kind: 'loaded', tier: 'equalized', fixture: 'loaded-1k', profile: 'P1', storage: 'ext4', peers: [], rounds: 1, idleS: 20 }));
  }
  return out;
}

/**
 * Reference calibration: each reference seeds the other, unshaped, to tmpfs. The plan asks
 * for >= 2 Gbit/s from each before it serves as a reference.
 */
function calibrate(): Cell[] {
  return (['qbittorrent', 'transmission'] as const).map(c =>
    cell(c, { scenario: 'calibrate', kind: 'download', tier: 'equalized', transport: 'tcp', fixture: 'single-4g', profile: 'P3', storage: 'tmpfs', peers: [ref(crossRef(c), 'P3')], rounds: 3 }),
  );
}

/**
 * Moving uTP downloads to TCP, off and on (plans/adaptive-transport.md, step 6). To RAM, so it
 * needs no disk of its own. `to-tcp-1` decides whether `to-tcp-2` is worth running.
 */
const toTcp = (o: Pick<CellOpts, 'scenario' | 'profile' | 'peers' | 'rounds'> & Partial<CellOpts>) =>
  [false, true].map(utpToTcp =>
    cell('apitorrent', { kind: 'download', tier: 'equalized', fixture: 'single-4g', storage: 'tmpfs', utpToTcp, ...o }),
  );

const toTcp1 = () => toTcp({ scenario: 'T1', profile: 'P1', peers: [ref('transmission', 'P1')], rounds: 5 });

/**
 * What uTP downloads cost in CPU, against TCP (plans/adaptive-transport.md, steps 8 and 12), and
 * with an acknowledgement for every 1, 2, or 4 packets. To RAM.
 */
const utpCpu = () =>
  (['qbittorrent', 'transmission'] as const).flatMap(seeder =>
    ([1, 2, 4, undefined] as const).map(utpAckEvery =>
      cell('apitorrent', {
        scenario: 'CPU', kind: 'download', tier: 'equalized', transport: utpAckEvery ? 'utp' : 'tcp',
        utpAckEvery, fixture: 'single-4g', profile: 'P1', storage: 'tmpfs', peers: [ref(seeder, 'P1')], rounds: 2,
      }),
    ),
  );

function toTcp2(): Cell[] {
  // Further away than in T1. At 20 ms a libtorrent seeder fills the link over uTP, and so do four
  // of Transmission: the download is over before a move could pay off.
  const at = (client: ClientId, rtt: number): Peer => ({ client, oneWayMs: rtt / 2 - 2.5 });
  const rival: Peer = { ...ref('qbittorrent', 'P1'), downMbit: 200 };
  return [
    ...toTcp({ scenario: 'T2-qbittorrent', profile: 'S2', peers: [at('qbittorrent', 60)], rounds: 3 }),
    ...toTcp({ scenario: 'T2-deluge', profile: 'S2', peers: [at('deluge', 60)], rounds: 3 }),
    ...toTcp({ scenario: 'T3-four', profile: 'S2', peers: Array.from({ length: 4 }, () => at('transmission', 100)), rounds: 3 }),
    ...toTcp({ scenario: 'T4-slots', profile: 'P1', peers: [ref('transmission', 'P1')], seederSlots: 3, rivals: [rival, rival, rival], rounds: 3 }),
  ];
}

/**
 * Whether the client still gives way: one TCP download shares its link (plans/adaptive-transport.md,
 * "The yielding test"). In Y1 it starts before the client could have seen the signs of a held-back
 * peer, in Y2 after the move. The link is T1's, where every move held.
 */
const yielding = () =>
  ([['Y1-before', { startS: 2, forS: 60 }], ['Y2-after', { startS: 40, forS: 30 }]] as const).flatMap(([scenario, flow]) =>
    ([1, 4] as const).flatMap(utpAckEvery =>
      toTcp({ scenario, profile: 'P1', peers: [ref('transmission', 'P1')], flow, utpAckEvery, rounds: 1 }),
    ),
  );

export const SUITES: Record<string, () => Cell[]> = {
  smoke,
  calibrate,
  night1: () => [...s1(), ...s8()],
  night2,
  night3,
  night4,
  'to-tcp-1': toTcp1,
  'to-tcp-2': toTcp2,
  'utp-cpu': utpCpu,
  yielding,
};

export function suiteCells(name: string): Cell[] {
  const f = SUITES[name];
  if (!f) throw new Error(`unknown suite ${name}; have ${Object.keys(SUITES).join(', ')}`);
  const cells = f();
  const ids = new Set<string>();
  for (const c of cells) {
    if (ids.has(c.id)) throw new Error(`duplicate cell ${c.id}`);
    ids.add(c.id);
  }
  return cells;
}

/** Rough seconds per run, for planning (setup + transfer + teardown). */
export function estimateRunS(c: Cell): number {
  const setup = 25 + c.peers.length * 4;
  const bytes: Record<string, number> = {
    'single-4g': 4096, 'single-2g-v2': 2048, 'single-2g-hybrid': 2048, 'single-512m': 512,
    'single-256m': 256, 'files-1000': 2048, 'seed-3x341m': 1023 * 8, 'burst-100x16m': 1600,
  };
  const mbit = c.profile === 'P2' ? 200 : c.profile === 'P3' ? 4000 : 1000;
  switch (c.kind) {
    case 'download':
    case 'seed': {
      // Held back over uTP, and about half of the link while the flow runs.
      if (c.flow) return setup + 110;
      const mib = bytes[c.fixture] ?? 1024;
      return setup + (mib * 8.4) / mbit * (c.cores === 1 ? 1.5 : 1.15) + 10;
    }
    case 'recheck':
      return setup + 30;
    case 'loaded': {
      // Rounds start from the loaded template; the restart itself is seconds. Idle windows
      // run in rounds 1-5 of 7 (+ warmup): about 5/8 of runs.
      const copy = c.fixture === 'loaded-10k' ? 60 : c.fixture === 'loaded-1k' ? 10 : 0;
      return setup + copy + 30 + ((c.idleS ?? 0) * 5) / 8;
    }
  }
}

export function estimateSuite(cells: Cell[]): { runs: number; hours: number } {
  let s = 0;
  let runs = 0;
  for (const c of cells) {
    runs += c.rounds + 1;
    s += estimateRunS(c) * (c.rounds + 1);
    // The loaded template, once per cell: libtorrent's default checks one torrent a second.
    if (c.kind === 'loaded') s += c.fixture === 'loaded-10k' ? 10_000 : c.fixture === 'loaded-1k' ? 1000 : 0;
  }
  return { runs, hours: s / 3600 };
}
