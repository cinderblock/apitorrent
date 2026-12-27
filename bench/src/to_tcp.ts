// What moving uTP downloads to TCP gained: the `to-tcp-*` suites, off against on.

import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { RunRecord } from './runner';
import { quantile } from './stats';

/** The least gain that keeps the idea alive (plans/adaptive-transport.md). */
export const WORTH_IT = 1.25;

type Rec = Pick<RunRecord, 'cell' | 'round' | 'status' | 'tainted' | 'timings' | 'peerSamples' | 'moves'>;

/** Seconds from the first sample in which a peer was on uTP to the first with one unchoked over TCP. */
export function movedAt(r: Rec): number | undefined {
  const samples = r.peerSamples ?? [];
  const utp = samples.findIndex(s => s.peers.some(p => p.transport === 'utp'));
  if (utp < 0) return undefined;
  return samples.slice(utp).find(s => s.peers.some(p => p.transport === 'tcp' && p.unchoked))?.t;
}

const seconds = (rs: Rec[]) => rs.map(r => r.timings.client!).sort((a, b) => a - b);

/** One line per scenario and run. The warmup round and failed runs are shown but not counted. */
export function compareMoves(records: Rec[]): { lines: string[]; gain: Map<string, number> } {
  const lines: string[] = [];
  const gain = new Map<string, number>();
  for (const scenario of [...new Set(records.map(r => r.cell.scenario))].sort()) {
    const of = (on: boolean) => records.filter(r => r.cell.scenario === scenario && r.cell.cfg.utpToTcp === on);
    const counted = (on: boolean) => seconds(of(on).filter(r => r.round > 0 && r.status === 'ok'));
    const [off, on] = [counted(false), counted(true)];
    if (off.length && on.length) {
      const g = quantile(off, 0.5) / quantile(on, 0.5);
      gain.set(scenario, g);
      lines.push(`${scenario}: off ${quantile(off, 0.5).toFixed(1)} s, on ${quantile(on, 0.5).toFixed(1)} s, ${g.toFixed(2)}x as fast (${off.length} and ${on.length} runs)`);
    } else {
      lines.push(`${scenario}: ${off.length} runs off and ${on.length} on, nothing to compare`);
    }
    for (const r of [...of(false), ...of(true)].sort((a, b) => a.round - b.round)) {
      const at = movedAt(r);
      const parts = [
        `r${r.round}`, r.cell.cfg.utpToTcp ? 'on ' : 'off', r.status === 'ok' ? `${r.timings.client!.toFixed(1)} s` : 'failed',
        at === undefined ? 'stayed' : `TCP from ${at.toFixed(0)} s`, `${r.moves?.length ?? 0} log lines`, ...r.tainted,
      ];
      lines.push(`  ${parts.join(', ')}`);
    }
  }
  return { lines, gain };
}

export function readRecords(dir: string): Rec[] {
  const runs = join(dir, 'runs');
  if (!existsSync(runs)) throw new Error(`no runs in ${dir}`);
  return readdirSync(runs).flatMap(cell =>
    readdirSync(join(runs, cell))
      .filter(f => /^r\d+-a\d+\.json$/.test(f))
      .map(f => JSON.parse(readFileSync(join(runs, cell, f), 'utf8')) as Rec),
  );
}
