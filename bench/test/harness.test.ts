import { describe, expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { peakAnon, steadyRate } from '../src/analyze';
import { IMAGES } from '../src/build';
import { CLIENTS } from '../src/clients';
import { Api as DelugeApi } from '../src/clients/deluge';
import type { RValue } from '../src/proto/rencode';
import { coresBetween, othersCpu } from '../src/collect';
import { loadVersions, parseCpuList } from '../src/config';
import { announceHashes, FIXTURES } from '../src/fixtures';
import { cutLink, estimateSuite, rttMs, SUITES, suiteCells } from '../src/matrix';
import { compare, quantile, summarize } from '../src/stats';
import { waitQuiet } from '../src/suite';
import { compareMoves, movedAt } from '../src/to_tcp';
import { prng, shuffle, stableJson } from '../src/util';
import { compareYielding, flowSeconds } from '../src/yielding';

describe('quiet host', () => {
  test('counts every top-level cgroup but the bench', () => {
    const root = mkdtempSync(join(tmpdir(), 'bench-cgroup-'));
    const use = (name: string, usec: number) => {
      mkdirSync(join(root, name), { recursive: true });
      writeFileSync(join(root, name, 'cpu.stat'), `usage_usec ${usec}\nuser_usec 1\n`);
    };
    try {
      use('user.slice', 1e6);
      use('system.slice', 5e6);
      use('apitorrentbench.slice', 9e6);
      const a = othersCpu(root);
      use('user.slice', 21e6);
      use('system.slice', 10e6);
      use('apitorrentbench.slice', 99e6);
      expect([...a.keys()].sort()).toEqual(['system.slice', 'user.slice']);
      expect(coresBetween(a, othersCpu(root), 10)).toBe(2.5);
    } finally {
      rmSync(root, { recursive: true });
    }
  });
  const feed = (values: number[]) => {
    const seen: number[] = [];
    return { seen, measure: async (ms: number) => (seen.push(ms), values[seen.length - 1] ?? 0) };
  };
  test('goes at once when quiet', async () => {
    const f = feed([1]);
    expect(await waitQuiet(3, undefined, f.measure)).toBe(true);
    expect(f.seen).toEqual([2000]);
  });
  test('after a busy look, waits for a whole quiet minute', async () => {
    const f = feed([9, 1, 1, 9, 1, 1, 1, 1, 1, 1]);
    expect(await waitQuiet(3, undefined, f.measure)).toBe(true);
    expect(f.seen).toHaveLength(10);
  });
  test('gives up at the deadline', async () => {
    expect(await waitQuiet(3, Date.now() - 1, feed([1]).measure)).toBe(false);
    expect(await waitQuiet(3, Date.now() - 1, feed([9]).measure)).toBe(false);
  });
});

describe('deluge', () => {
  // Deluge's torrents_status_update: each call asks libtorrent for an alert, and each alert
  // answers the oldest waiting call, with that call's keys. Here the first call's alert is
  // dropped. (No 1.5 s cache: every call here gets an alert.)
  function fakeDeluge(dropFirstAlert: boolean) {
    const waiting: { resolve: (v: RValue) => void; keys: RValue[] }[] = [];
    let calls = 0;
    let alerts = 0;
    const rpc = {
      call: (_method: string, args: RValue[] = []) =>
        new Promise<RValue>(resolve => {
          calls++;
          waiting.push({ resolve, keys: args[1] as RValue[] });
          if (dropFirstAlert && calls === 1) return;
          alerts++;
          setTimeout(() => {
            const w = waiting.shift();
            w?.resolve({ h: { name: `answer-${alerts}`, progress: 100, state: 'Seeding', keys: w.keys.join() } });
          }, 1);
        }),
      close: () => {},
    };
    return { rpc, calls: () => calls };
  }

  test('a status call whose alert was dropped is asked again', async () => {
    const d = fakeDeluge(true);
    const api = new DelugeApi(d.rpc, 20);
    const st = await api.status();
    expect(st.map(t => t.name)).toEqual(['answer-1']);
    expect(d.calls()).toBe(2);
    // From now on each alert answers the call before; that waiting call's answer serves it.
    const st2 = await api.status();
    expect(st2.map(t => t.name)).toEqual(['answer-2']);
    expect(d.calls()).toBe(3);
    // A list call's alert answers the waiting status call (other keys): it asks again, and
    // that alert answers the list call itself, without waiting.
    await api.listForLatency();
    expect(d.calls()).toBe(5);
  });

  test('a status call is asked once when Deluge answers', async () => {
    const d = fakeDeluge(false);
    const api = new DelugeApi(d.rpc, 20);
    expect((await api.status()).map(t => t.state)).toEqual(['seeding']);
    expect(d.calls()).toBe(1);
  });
});

describe('util', () => {
  test('prng and shuffle repeat for a seed', () => {
    const a = shuffle([1, 2, 3, 4, 5, 6, 7, 8], prng('night1/round1'));
    const b = shuffle([1, 2, 3, 4, 5, 6, 7, 8], prng('night1/round1'));
    const c = shuffle([1, 2, 3, 4, 5, 6, 7, 8], prng('night1/round2'));
    expect(a).toEqual(b);
    expect(a).not.toEqual(c);
    expect([...a].sort()).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  });

  test('prng is uniform enough', () => {
    const r = prng('x');
    const xs = Array.from({ length: 10000 }, r);
    expect(Math.min(...xs)).toBeGreaterThanOrEqual(0);
    expect(Math.max(...xs)).toBeLessThan(1);
    expect(Math.abs(xs.reduce((a, b) => a + b) / xs.length - 0.5)).toBeLessThan(0.02);
  });

  test('stableJson sorts keys', () => {
    expect(stableJson({ b: 1, a: [{ d: 1, c: 2 }] })).toBe('{"a":[{"c":2,"d":1}],"b":1}');
  });

  test('parseCpuList', () => {
    expect(parseCpuList('0-2,6,18-19')).toEqual([0, 1, 2, 6, 18, 19]);
  });
});

describe('stats', () => {
  test('quantiles match numpy', () => {
    const s = [1, 2, 3, 4, 10];
    expect(quantile(s, 0.25)).toBe(2);
    expect(quantile(s, 0.5)).toBe(3);
    expect(quantile([1, 2, 3, 4], 0.5)).toBe(2.5);
    expect(summarize([10, 1, 3, 2, 4]).iqr).toBe(2);
  });

  test('tie rule', () => {
    const fast = summarize([100, 101, 102, 103, 104]);
    const slow = summarize([80, 81, 82, 83, 84]);
    const close = summarize([98, 99, 100, 101, 102]);
    expect(compare(fast, close, true)).toEqual({ tie: true, why: 'within 5%' });
    expect(compare(fast, slow, true)).toMatchObject({ tie: false, better: 'a' });
    expect(compare(fast, slow, false)).toMatchObject({ tie: false, better: 'b' });
    expect(compare(fast, slow, true, 84)).toEqual({ tie: true, why: 'link-saturated' });
    const wide = summarize([60, 80, 92, 102, 120]);
    expect(compare(fast, wide, true)).toEqual({ tie: true, why: 'overlapping IQRs' });
  });
});

describe('matrix', () => {
  for (const name of Object.keys(SUITES)) {
    test(`${name}: cells are unique, valid and supported`, () => {
      const cells = suiteCells(name);
      expect(cells.length).toBeGreaterThan(0);
      for (const c of cells) {
        const def = CLIENTS[c.client];
        expect(def).toBeDefined();
        if (c.fixture !== 'none') expect(FIXTURES[c.fixture]).toBeDefined();
        if (c.cfg.transport === 'utp') expect(def.support.utp).toBe(true);
        if (c.cfg.encryption === 'required') expect(def.support.encryption).toBe(true);
        if (c.kind === 'recheck') expect(def.support.recheck).toBe(true);
        if (c.fixture.endsWith('-v2')) expect(def.support.v2).toBe(true);
        if (c.fixture.endsWith('-hybrid')) expect(def.support.hybrid).toBe(true);
        if (c.kind === 'download' || c.kind === 'seed') expect(c.peers.length).toBeGreaterThan(0);
      }
    });
  }

  test('P1 is 20 ms round trip to a reference', () => {
    expect(rttMs('P1', { client: 'qbittorrent', oneWayMs: 5 })).toBe(20);
    expect(rttMs('P2', { client: 'qbittorrent', oneWayMs: 10 })).toBe(40);
    expect(cutLink('P3').offloads).toBe(true);
  });

  test('S2 seeders sit at 15/30/60/100 ms', () => {
    const s2 = suiteCells('night2').find(c => c.scenario === 'S2')!;
    expect(s2.peers.map(p => rttMs('S2', p))).toEqual([15, 30, 60, 100]);
  });
});

describe('moving to TCP', () => {
  const [off, on] = suiteCells('to-tcp-1');
  const peer = (transport: 'tcp' | 'utp', unchoked = true) => ({ address: 'x', transport, unchoked, down: 1, downloaded: 1 });
  const run = (cell: typeof off, round: number, client: number, peerSamples = [{ t: 1, peers: [peer('utp')] }]) => ({
    cell: cell!, round, status: 'ok' as const, tainted: [], timings: { client }, peerSamples, moves: [],
  });

  test('a pair differs in the setting alone', () => {
    for (const suite of ['to-tcp-1', 'to-tcp-2']) {
      const cells = suiteCells(suite);
      for (let i = 0; i < cells.length; i += 2) {
        const same = (c: (typeof cells)[number]) => ({ ...c, id: '', cfg: { ...c.cfg, utpToTcp: undefined } });
        expect(same(cells[i]!)).toEqual(same(cells[i + 1]!));
        expect([cells[i]!.cfg.utpToTcp, cells[i + 1]!.cfg.utpToTcp]).toEqual([false, true]);
        // Only `any` lets both transports through the router.
        expect(cells[i]!.cfg.transport).toBe('default');
      }
    }
  });
  test('the flag goes to apitorrent, and logs come both ways', async () => {
    const spec = (c: typeof off) => CLIENTS.apitorrent.prepare('', c!.cfg, 'x');
    expect((await spec(off)).cmd).not.toContain('--utp-to-tcp');
    expect((await spec(on)).cmd).toContain('--utp-to-tcp');
    expect((await spec(off)).env).toEqual((await spec(on)).env);
    const published = suiteCells('night1').find(c => c.client === 'apitorrent')!;
    expect((await spec(published)).env).toBeUndefined();
  });
  test('the gain is of medians, without the warmup', () => {
    const runs = [run(off, 0, 500), run(off, 1, 98), run(off, 2, 100), run(off, 3, 99), run(on, 0, 1), run(on, 1, 50), run(on, 2, 49), run(on, 3, 60)];
    expect(compareMoves(runs).gain.get('T1')).toBeCloseTo(99 / 50);
  });
  test('a move counts from when TCP may download', () => {
    const samples = [{ t: 1, peers: [peer('utp')] }, { t: 2, peers: [peer('tcp', false)] }, { t: 3, peers: [peer('tcp')] }];
    expect(movedAt(run(on, 1, 50, samples))).toBe(3);
    expect(movedAt(run(on, 1, 50))).toBeUndefined();
  });
});

describe('yielding', () => {
  const cells = suiteCells('yielding');
  type C = (typeof cells)[number];
  const pick = (scenario: string, on: boolean, ack: number) =>
    cells.find(c => c.scenario === scenario && c.cfg.utpToTcp === on && c.cfg.utpAckEvery === ack)!;
  /** A run at 1 Hz: the flow's and our rates in MB/s while the flow runs, and when the peer moved. */
  const run = (cell: C, flow: number, ours: number, movedS = Infinity) => {
    const { startS, forS } = cell.flow!;
    const during = (t: number) => t >= startS && t < startS + forS;
    const ts = Array.from({ length: 100 }, (_, i) => i);
    return {
      cell, round: 0, status: 'ok' as const, tainted: [], timings: { client: 100 }, moves: [],
      peerSamples: ts.map(t => ({
        t,
        peers: [{ address: 'x', transport: t >= movedS ? ('tcp' as const) : ('utp' as const), unchoked: true, down: (during(t) ? ours : 50) * 1e6, downloaded: 1 }],
      })),
      flowSamples: ts.filter(during).map(t => ({ t, bytesPerS: flow * 1e6 })),
    };
  };
  const all = ({ moved = Infinity, ack4 = 85, y2 = [75, 45] as [number, number], y2Moved = 28 }) =>
    ([1, 4] as const).flatMap(ack => [
      run(pick('Y1-before', false, ack), ack === 4 ? ack4 : 85, 30),
      run(pick('Y1-before', true, ack), ack === 4 ? ack4 : 85, 30, moved),
      run(pick('Y2-after', false, ack), 85, 30),
      run(pick('Y2-after', true, ack), ...y2, y2Moved),
    ]);

  test('every pair differs in the switch alone, and the suite fits its slot', () => {
    expect(cells.length).toBe(8);
    for (let i = 0; i < cells.length; i += 2) {
      const same = (c: C) => ({ ...c, id: '', cfg: { ...c.cfg, utpToTcp: undefined } });
      expect(same(cells[i]!)).toEqual(same(cells[i + 1]!));
      expect([cells[i]!.cfg.utpToTcp, cells[i + 1]!.cfg.utpToTcp]).toEqual([false, true]);
      expect(cells[i]!.cfg.transport).toBe('default');
    }
    expect(estimateSuite(cells).hours).toBeLessThan(0.75);
    for (const suite of Object.keys(SUITES).filter(s => s !== 'yielding')) {
      for (const c of suiteCells(suite)) expect('flow' in c).toBe(false);
    }
  });
  test("reads iperf3 second by second, on the run's clock", () => {
    const sum = (start: number, bits_per_second: number) => ({ sum: { start, end: start + 1, bits_per_second } });
    expect(flowSeconds(JSON.stringify({ intervals: [sum(0, 8e6), sum(1, 16e6)] }), 40)).toEqual([
      { t: 40, bytesPerS: 1e6 },
      { t: 41, bytesPerS: 2e6 },
    ]);
    expect(() => flowSeconds(JSON.stringify({ intervals: [], error: 'refused' }), 0)).toThrow('refused');
  });
  test('passes when the flow keeps its rate', () => {
    const r = compareYielding(all({}));
    expect([r.stop, r.verdicts]).toEqual([false, { stays: 'pass', gives: 'pass', acks: 'pass' }]);
  });
  test('stops when a peer moves while the flow runs, but not after it', () => {
    expect(compareYielding(all({ moved: 30 })).verdicts.stays).toBe('stop');
    expect(compareYielding(all({ moved: 70 })).verdicts.stays).toBe('pass');
  });
  test('a fair half is a trade-off for the user, less than that a stop', () => {
    const fair = compareYielding(all({ y2: [58, 58] }));
    expect([fair.stop, fair.verdicts.gives]).toEqual([false, 'trade-off']);
    const less = compareYielding(all({ y2: [40, 76] }));
    expect([less.stop, less.verdicts.gives]).toEqual([true, 'stop']);
  });
  test("fewer acknowledgements are a separate decision, and don't stop the move", () => {
    const r = compareYielding(all({ ack4: 70 }));
    expect([r.stop, r.verdicts.acks]).toEqual([false, 'stop']);
  });
  test('a run without its move, or a missing run, decides nothing', () => {
    expect(compareYielding(all({ y2Moved: 45 })).verdicts.gives).toBe('no answer');
    expect(compareYielding([]).verdicts).toEqual({ stays: 'no answer', gives: 'no answer', acks: 'no answer' });
  });
});

describe('uTP acknowledgements', () => {
  const cells = suiteCells('utp-cpu');
  test('each seeder gets every rate over uTP, and TCP', () => {
    for (const seeder of ['qbittorrent', 'transmission']) {
      const of = cells.filter(c => c.peers[0]!.client === seeder);
      expect(of.map(c => [c.cfg.transport, c.cfg.utpAckEvery])).toEqual([['utp', 1], ['utp', 2], ['utp', 4], ['tcp', undefined]]);
      const same = (c: (typeof cells)[number]) => ({ ...c, id: '', cfg: { ...c.cfg, transport: '', utpAckEvery: undefined } });
      for (const c of of) expect(same(c)).toEqual(same(of[0]!));
    }
  });
  test('the rate goes to apitorrent, and only in these cells', async () => {
    const cmd = async (c: (typeof cells)[number]) => (await CLIENTS.apitorrent.prepare('', c.cfg, 'x')).cmd!.join(' ');
    expect(await cmd(cells[2]!)).toContain('--utp-ack-every 4');
    expect(cells[2]!.id).toContain('/ack-4/');
    expect(await cmd(cells[3]!)).not.toContain('--utp-ack-every');
    for (const suite of ['night1', 'night2', 'night3', 'night4', 'to-tcp-1']) {
      for (const c of suiteCells(suite)) expect([c.cfg.utpAckEvery, c.id.includes('/ack-')]).toEqual([undefined, false]);
    }
  });
});

describe('images', () => {
  test('every image resolves its build args from versions.json', () => {
    const v = loadVersions();
    for (const img of IMAGES) {
      for (const [k, val] of Object.entries(img.args(v))) {
        expect(val, `${img.tag} ${k}`).toBeTruthy();
      }
    }
    for (const c of Object.values(CLIENTS)) expect(IMAGES.some(i => i.tag === c.image)).toBe(true);
  });
});

describe('fixtures', () => {
  test('announce hashes: v1 as is, v2 truncated to 20 bytes, hybrid both', () => {
    const v1 = 'a'.repeat(40);
    const v2 = 'b'.repeat(40) + 'c'.repeat(24);
    const t = (a: string | null, b: string | null) => ({ name: 'x', torrentFile: 'x', size: 1, v1: a, v2: b, files: {} });
    expect(announceHashes(t(v1, null))).toEqual([v1]);
    expect(announceHashes(t(null, v2))).toEqual(['b'.repeat(40)]);
    expect(announceHashes(t(v1, v2))).toEqual([v1, 'b'.repeat(40)]);
  });
});

describe('analysis', () => {
  // 10 Hz samples of a 100 Mbit/s transfer that moves data only every 5th sample (timed bursts).
  const bursty = Array.from({ length: 101 }, (_, i) => ({ t: i / 10, rx: Math.floor(i / 5) * 5 * 1.25e6, tx: 0 }));
  test('steadyRate is bytes over time across the middle 80%, not a median of bursts', () => {
    const r = steadyRate({ samples: bursty, sampleT0: 0, timings: { client: 10 } }, 'rx');
    expect(r / 1e6).toBeCloseTo(100, 0);
  });
  test('peakAnon takes the highest anon sample and ignores page cache', () => {
    const cg = (anon: number, file: number) => ({ anon, file }) as never;
    const samples = [{ t: 0, rx: 0, tx: 0, cg: cg(10, 4e9) }, { t: 1, rx: 0, tx: 0, cg: cg(30, 4e9) }, { t: 2, rx: 0, tx: 0, cg: cg(20, 4e9) }];
    expect(peakAnon({ samples })).toBe(30);
    expect(peakAnon({ samples: [] })).toBeNaN();
  });
});
