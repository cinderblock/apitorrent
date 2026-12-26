// Whether a download still gives way to other traffic: the `yielding` suite. The limits were set
// before the first run (plans/adaptive-transport.md, "The yielding test").

import type { RunRecord } from './runner';
import { quantile } from './stats';

/** With the switch on in Y1, or with fewer acknowledgements, the flow must keep this much of its rate. */
export const SAME = 0.9;
/** After a move (Y2), the flow keeping this much of its rate is a pass. */
export const KEEPS = 0.8;
/** After a move (Y2), a flow that gets less than this much of our own rate is a stop. */
export const FAIR = 0.8;
/** The flow's first seconds, while it grows, aren't counted. */
const RAMP_S = 5;

export interface FlowSecond {
  t: number;
  bytesPerS: number;
}

/** iperf3's JSON, one entry a second; `at` is when it started, on the run's clock. */
export function flowSeconds(json: string, at: number): FlowSecond[] {
  const out = JSON.parse(json) as { error?: string; intervals?: { sum: { start: number; bits_per_second: number } }[] };
  if (out.error || !out.intervals?.length) throw new Error(`the competing flow: ${out.error ?? 'no intervals'}`);
  return out.intervals.map(i => ({ t: at + i.sum.start, bytesPerS: i.sum.bits_per_second / 8 }));
}

type Rec = Pick<RunRecord, 'cell' | 'round' | 'status' | 'tainted' | 'timings' | 'peerSamples' | 'flowSamples'>;
export type Verdict = 'pass' | 'trade-off' | 'stop' | 'no answer';

const mean = (xs: number[]) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : NaN);
const median = (xs: number[]) => (xs.length ? quantile([...xs].sort((a, b) => a - b), 0.5) : NaN);
const percent = (x: number) => `${(x * 100).toFixed(0)}%`;
const MB = (x: number) => (x / 1e6).toFixed(1);

/** Mean rates while both ran, without the flow's first seconds, in bytes/s, and when a peer was first on TCP. */
function measure(r: Rec) {
  const seconds = r.flowSamples ?? [];
  const start = (seconds[0]?.t ?? NaN) + RAMP_S;
  const flowEnd = (seconds.at(-1)?.t ?? NaN) + 1;
  const end = Math.min(flowEnd, r.timings.client ?? NaN);
  const samples = r.peerSamples ?? [];
  return {
    flow: mean(seconds.filter(s => s.t >= start && s.t + 1 <= end).map(s => s.bytesPerS)),
    ours: mean(samples.filter(s => s.t >= start && s.t <= end).map(s => s.peers.reduce((a, p) => a + p.down, 0))),
    tcpAt: samples.find(s => s.peers.some(p => p.transport === 'tcp'))?.t,
    flowEnd,
  };
}

/** Every finished run counts, the first round too: rates are compared, not whole downloads. */
export function compareYielding(records: Rec[]) {
  const runs = records.filter(r => r.status === 'ok' && r.cell.flow).map(r => ({ r, m: measure(r) }));
  runs.sort((a, b) => a.r.cell.id.localeCompare(b.r.cell.id) || a.r.round - b.r.round);
  const of = (scenario: string, on: boolean) => runs.filter(x => x.r.cell.scenario === scenario && x.r.cell.cfg.utpToTcp === on);
  const flow = (xs: typeof runs) => median(xs.map(x => x.m.flow));
  const lines = runs.map(({ r, m }) =>
    [
      r.cell.scenario, r.cell.cfg.utpToTcp ? 'on ' : 'off', `ack ${r.cell.cfg.utpAckEvery}`, `r${r.round}`,
      `flow ${MB(m.flow)} MB/s`, `ours ${MB(m.ours)} MB/s`,
      m.tcpAt === undefined ? 'stayed on uTP' : `TCP from ${m.tcpAt.toFixed(0)} s`,
      `${r.timings.client!.toFixed(1)} s in all`, ...r.tainted,
    ].join(', '),
  );
  const verdicts: Record<'stays' | 'gives' | 'acks', Verdict> = { stays: 'no answer', gives: 'no answer', acks: 'no answer' };

  const [y1off, y1on, y2off] = [of('Y1-before', false), of('Y1-before', true), of('Y2-after', false)];
  // Y2 asks about a peer that has moved: a run in which it hadn't when the flow began says nothing.
  const y2on = of('Y2-after', true).filter(x => x.m.tcpAt !== undefined && x.m.tcpAt < x.r.cell.flow!.startS);

  const same = flow(y1on) / flow(y1off);
  if (Number.isFinite(same)) {
    const moved = y1on.filter(x => x.m.tcpAt !== undefined && x.m.tcpAt < x.m.flowEnd).length;
    verdicts.stays = moved === 0 && same >= SAME ? 'pass' : 'stop';
    lines.push(`Y1, the flow first: ${moved} of ${y1on.length} moved while it ran, and it kept ${percent(same)} of its rate: ${verdicts.stays}`);
  }
  const kept = flow(y2on) / flow(y2off);
  if (Number.isFinite(kept)) {
    const share = median(y2on.map(x => x.m.flow / x.m.ours));
    verdicts.gives = share < FAIR ? 'stop' : kept >= KEEPS ? 'pass' : 'trade-off';
    lines.push(`Y2, the flow after the move (${y2on.length} runs): it kept ${percent(kept)} of its rate, ${share.toFixed(2)}x ours: ${verdicts.gives}`);
  }
  // With the switch off, so that only uTP is compared.
  const every = (xs: typeof runs, n: number) => flow(xs.filter(x => x.r.cell.cfg.utpAckEvery === n));
  const acks = [y1off, y2off].map(xs => every(xs, 4) / every(xs, 1));
  if (acks.every(Number.isFinite)) {
    verdicts.acks = acks.every(x => x >= SAME) ? 'pass' : 'stop';
    lines.push(`Every 4th packet against every packet, switch off: the flow kept ${acks.map(percent).join(' (Y1) and ')} (Y2) of its rate: ${verdicts.acks}`);
  }
  // The acknowledgements are a separate decision, so they don't stop the move.
  return { lines, verdicts, stop: verdicts.stays === 'stop' || verdicts.gives === 'stop' };
}
