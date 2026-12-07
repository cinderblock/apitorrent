import { apitorrent } from './apitorrent';
import { deluge } from './deluge';
import { qbittorrent, qbittorrentLt12 } from './qbittorrent';
import { rqbit } from './rqbit';
import { rtorrent } from './rtorrent';
import { transmission } from './transmission';
import type { ClientDef, ClientId } from './types';

export const CLIENTS: Record<ClientId, ClientDef> = {
  apitorrent,
  qbittorrent,
  'qbittorrent-lt12': qbittorrentLt12,
  transmission,
  deluge,
  rtorrent,
  rqbit,
};

/** The clients compared in every scenario. */
export const MAIN: ClientId[] = ['apitorrent', 'qbittorrent', 'transmission', 'deluge', 'rtorrent', 'rqbit'];

/** Reference peers: two independent stacks. */
export const REFERENCES: ClientId[] = ['qbittorrent', 'transmission'];

/** Which reference shares a stack with which client (those cells are marked). */
export const SAME_STACK: Partial<Record<ClientId, ClientId[]>> = {
  qbittorrent: ['qbittorrent'],
  'qbittorrent-lt12': ['qbittorrent'],
  deluge: ['qbittorrent'],
  transmission: ['transmission'],
};

export function client(id: ClientId): ClientDef {
  const c = CLIENTS[id];
  if (!c) throw new Error(`unknown client ${id}`);
  return c;
}

export type { ClientDef, ClientId } from './types';
