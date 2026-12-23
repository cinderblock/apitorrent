// The benchmark data plane. Each container gets an interface `bt0` (a veth pair whose
// other end sits in a router container's network namespace); all peer and tracker
// traffic goes through the router, where nftables enforces the transport and counts
// bytes. Links are shaped with netem on both ends of each veth: the node's end carries
// its upload, the router's end its download. The controller does all of this from
// outside, so client containers need no extra capabilities.
//
// Latency model: a node's link adds `oneWayMs` in each direction, so the round trip
// between nodes A and B is 2 * (A.oneWayMs + B.oneWayMs).

import { readFileSync, writeFileSync } from 'node:fs';
import type { Container } from './docker';
import { startContainer } from './docker';
import { run } from './util';

// Data-plane addresses are in 10.77.0.0/16.
export const ROUTER_IP = '10.77.0.1';
export const TRACKER_IP = '10.77.0.2';
export const TRACKER_PORT = 6969;
export const PEER_PORT = 6881;

export interface LinkShape {
  /** Rate in Mbit/s; undefined = unshaped. */
  rateMbit?: number;
  oneWayMs: number;
  lossPct?: number;
}

export interface NodeLink {
  /** Node -> router (the node's upload). */
  up: LinkShape;
  /** Router -> node (the node's download). */
  down: LinkShape;
}

export type TransportRule = 'any' | 'tcp-only' | 'utp-only';

export interface FirewallSpec {
  transport: TransportRule;
  /** Addresses that may not talk to each other (seeding test: leecher <-> leecher). */
  isolated?: string[];
}

export function nsenter(pid: number, cmd: string[]): string[] {
  return ['nsenter', `--net=/proc/${pid}/ns/net`, ...cmd];
}

const inNs = (pid: number, cmd: string[], input?: string) => run(nsenter(pid, cmd), { input });

/** netem queue: one bandwidth-delay product of the path, at least 1000 packets. */
function queueLimit(shape: LinkShape, rttMs: number): number {
  if (!shape.rateMbit) return 1000;
  const bdpBytes = (shape.rateMbit * 1e6 * (rttMs / 1000)) / 8;
  return Math.max(1000, Math.ceil(bdpBytes / 1500));
}

async function shape(pid: number, dev: string, s: LinkShape, rttMs: number): Promise<void> {
  if (!s.rateMbit && !s.oneWayMs && !s.lossPct) return;
  const args = ['tc', 'qdisc', 'replace', 'dev', dev, 'root', 'netem', 'delay', `${s.oneWayMs}ms`];
  if (s.rateMbit) args.push('rate', `${s.rateMbit}mbit`);
  if (s.lossPct) args.push('loss', `${s.lossPct}%`);
  args.push('limit', String(queueLimit(s, rttMs)));
  await inNs(pid, args);
}

async function offloadsOff(pid: number, dev: string): Promise<void> {
  await inNs(pid, ['ethtool', '-K', dev, 'tso', 'off', 'gso', 'off', 'gro', 'off']);
}

export interface Attached {
  container: Container;
  ip: string;
  routerDev: string;
  link: NodeLink;
}

export class DataPlane {
  private next = 0;
  readonly nodes: Attached[] = [];

  private constructor(readonly router: Container) {}

  /** Starts the router: a container with nothing running but `sleep`, used for its netns. */
  static async create(name: string, image: string, cpus: number[]): Promise<DataPlane> {
    const router = await startContainer({
      name,
      image,
      cpus,
      network: 'none',
      entrypoint: 'sleep',
      cmd: ['infinity'],
    });
    const p = router.pid;
    for (const key of [
      'net.ipv4.ip_forward=1',
      'net.ipv4.conf.all.rp_filter=0',
      'net.ipv4.conf.default.rp_filter=0',
    ]) {
      await inNs(p, ['sysctl', '-q', '-w', key]);
    }
    return new DataPlane(router);
  }

  /**
   * Wires `c` into the data plane at `ip`. `offloads: false` turns off TSO/GSO/GRO on both
   * ends (shaped profiles: netem sees real 1500-byte packets). `rttMs` sizes the queues.
   */
  async attach(c: Container, ip: string, link: NodeLink, offloads: boolean, rttMs: number): Promise<Attached> {
    const r = this.router.pid;
    const dev = `v${this.next++}`;
    await inNs(r, ['ip', 'link', 'add', dev, 'mtu', '1500', 'type', 'veth', 'peer', 'name', 'bt0', 'mtu', '1500', 'netns', String(c.pid)]);
    await inNs(r, ['sysctl', '-q', '-w', `net.ipv4.conf.${dev}.rp_filter=0`]);
    await inNs(r, ['ip', 'addr', 'add', `${ROUTER_IP}/32`, 'dev', dev]);
    await inNs(r, ['ip', 'link', 'set', dev, 'up']);
    await inNs(r, ['ip', 'route', 'add', `${ip}/32`, 'dev', dev]);
    await inNs(c.pid, ['ip', 'addr', 'add', `${ip}/32`, 'dev', 'bt0']);
    await inNs(c.pid, ['ip', 'link', 'set', 'bt0', 'up']);
    await inNs(c.pid, ['ip', 'route', 'add', `${ROUTER_IP}/32`, 'dev', 'bt0']);
    // A default route, as on any real host: Transmission (and others) find their source
    // address by routing toward a public one and won't open peer connections without it.
    // The router has no route out, so nothing off the bench subnet goes anywhere.
    await inNs(c.pid, ['ip', 'route', 'add', 'default', 'via', ROUTER_IP, 'dev', 'bt0']);
    if (!offloads) {
      await offloadsOff(c.pid, 'bt0');
      await offloadsOff(r, dev);
    }
    await shape(c.pid, 'bt0', link.up, rttMs);
    await shape(r, dev, link.down, rttMs);
    const a = { container: c, ip, routerDev: dev, link };
    this.nodes.push(a);
    return a;
  }

  async firewall(spec: FirewallSpec): Promise<void> {
    await inNs(this.router.pid, ['nft', '-f', '-'], nftRuleset(spec));
  }

  async counters(): Promise<Record<string, { packets: number; bytes: number }>> {
    const out = await inNs(this.router.pid, ['nft', '-j', 'list', 'counters', 'table', 'inet', 'bench']);
    const parsed = JSON.parse(out.stdout) as { nftables: Array<{ counter?: { name: string; packets: number; bytes: number } }> };
    const result: Record<string, { packets: number; bytes: number }> = {};
    for (const item of parsed.nftables) {
      if (item.counter) result[item.counter.name] = { packets: item.counter.packets, bytes: item.counter.bytes };
    }
    return result;
  }

  /** Lets bench-entry start the client (it waits for this file). */
  static markReady(c: Container): void {
    writeFileSync(`/proc/${c.pid}/root/run/bench-ready`, '');
  }
}

/** The router's nftables ruleset: transport enforcement, isolation and byte counters. */
export function nftRuleset(spec: FirewallSpec): string {
  const lines = [
    'table inet bench {',
    '  counter tracker {}', '  counter peer_tcp {}', '  counter peer_udp {}',
    '  counter tcp_rejected {}', '  counter udp_rejected {}', '  counter isolated {}', '  counter other {}',
  ];
  const iso = spec.isolated ?? [];
  if (iso.length) lines.push(`  set isolated_hosts { type ipv4_addr; elements = { ${iso.join(', ')} } }`);
  lines.push(
    // `fwd` is an nftables keyword, so the chain has a longer name.
    '  chain forward_filter {',
    '    type filter hook forward priority 0; policy accept;',
    `    ip daddr ${TRACKER_IP} tcp dport ${TRACKER_PORT} counter name tracker accept`,
    `    ip saddr ${TRACKER_IP} tcp sport ${TRACKER_PORT} counter name tracker accept`,
  );
  if (iso.length) {
    lines.push('    ip saddr @isolated_hosts ip daddr @isolated_hosts counter name isolated reject with icmpx type admin-prohibited');
  }
  if (spec.transport === 'utp-only') lines.push('    meta l4proto tcp counter name tcp_rejected reject with tcp reset');
  if (spec.transport === 'tcp-only') lines.push('    meta l4proto udp counter name udp_rejected reject with icmpx type port-unreachable');
  lines.push(
    '    meta l4proto tcp counter name peer_tcp accept',
    '    meta l4proto udp counter name peer_udp accept',
    '    counter name other accept',
    '  }',
    '}',
  );
  return lines.join('\n') + '\n';
}

/** bt0 byte and packet counters of a container, read without forking. */
export function bt0Counters(pid: number): { rxBytes: number; txBytes: number; rxPackets: number; txPackets: number } {
  const text = readFileSync(`/proc/${pid}/net/dev`, 'utf8');
  const line = text.split('\n').find(l => l.trim().startsWith('bt0:'));
  if (!line) throw new Error(`no bt0 in /proc/${pid}/net/dev`);
  const f = line.split(':')[1]!.trim().split(/\s+/).map(Number);
  return { rxBytes: f[0]!, rxPackets: f[1]!, txBytes: f[8]!, txPackets: f[9]! };
}
