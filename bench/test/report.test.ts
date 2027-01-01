import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CellSummary } from '../src/analyze';
import { benchDir } from '../src/config';
import { suiteCells } from '../src/matrix';
import { fill, fmt, load, rows, SOURCES, verdict } from '../src/report';
import { summarize } from '../src/stats';

const loaded = load(join(benchDir(), 'results'));

describe('report', () => {
  test('RESULTS.md matches the raw results (if not: bun src/cli.ts report)', () => {
    const doc = readFileSync(join(benchDir(), 'RESULTS.md'), 'utf8').replace(/\r\n/g, '\n');
    expect(fill(doc, loaded)).toBe(doc);
  });

  test('every cell of the four suites is in the report', () => {
    const want = ['night1', 'night2', 'night3', 'night4'].flatMap(s => suiteCells(s).map(c => c.id));
    expect([...loaded.cells.keys()].sort()).toEqual(want.sort());
  });

  test('every apitorrent cell comes from one commit', () => {
    const commits = SOURCES.filter(s => s.dir.includes('-apitorrent-')).map(s => loaded.commits.get(s.dir));
    expect(commits).toEqual(Array(4).fill('5582d3a50d0e2052105b3fed6978da0591a442ed'));
  });

  test('a document with a missing block is refused', () => {
    expect(() => fill('# Nothing here\n', loaded)).toThrow('blocks missing or repeated');
  });

  test('numbers keep two to four significant digits', () => {
    expect([0.0693, 0.284, 2.25, 39.1, 345, 10004].map(fmt)).toEqual(['0.069', '0.28', '2.25', '39.1', '345', '10,004']);
  });
});

describe('verdict', () => {
  const S1 = suiteCells('night1').filter(c => c.scenario === 'S1' && c.cfg.transport === 'tcp');
  const time = { key: 'clientS', title: '', name: '', unit: 's', class: 'speed' as const, transfer: true };
  const make = (client: string, ref: string, goodput: number[], taintedRounds: number[] = []): CellSummary => ({
    cell: S1.find(c => c.client === client && c.peers[0]!.client === ref)!,
    rounds: [1, 2, 3],
    taintedRounds,
    failedRounds: [],
    metrics: { goodputMbit: summarize(goodput) },
    noisy: [],
  });
  const us = make('apitorrent', 'transmission', [700, 701, 702]);

  test('a faster client is ahead, a slower one behind', () => {
    expect(verdict(us, make('rqbit', 'transmission', [580, 581, 582]), time, new Map())).toBe('ahead');
    expect(verdict(us, make('rqbit', 'transmission', [800, 801, 802]), time, new Map())).toBe('behind');
  });

  test('two clients at the link rate tie', () => {
    const them = make('rqbit', 'transmission', [800, 801, 802]);
    const at = (a: number, b: number) => new Map([[us.cell.id, a], [them.cell.id, b]]);
    expect(verdict(us, them, time, at(700, 700))).toBe('tie');
    // Held to the faster of the two nights' links, apitorrent didn't fill it.
    expect(verdict(us, them, time, at(700, 800))).toBe('behind');
  });

  test('a tainted transfer time is not ranked', () => {
    expect(verdict(us, make('rqbit', 'transmission', [500, 501, 502], [1]), time, new Map())).toBe('not ranked');
  });

  test("S1 against the client's own stack is not ranked", () => {
    const a = make('apitorrent', 'qbittorrent', [900, 901, 902]);
    expect(verdict(a, make('deluge', 'qbittorrent', [500, 501, 502]), time, new Map())).toBe('not ranked');
  });

  test('every other client in a ranked row gets exactly one verdict', () => {
    for (const r of rows(loaded)) {
      const seen = Object.values(r.by).flatMap(cs => cs.map(c => c.cell.client));
      expect(seen.length).toBeGreaterThan(0);
      expect(new Set(seen).size).toBe(seen.length);
    }
  });
});
