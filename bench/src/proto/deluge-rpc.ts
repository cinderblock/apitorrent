// Deluge 2 daemon RPC: TLS, then frames of a version byte (1) + u32 length +
// zlib(rencode(message)) (deluge/transfer.py, MESSAGE_HEADER_FORMAT '!BI').
// Requests are [[id, method, args, kwargs]]; replies are [1, id, result] or
// [2, id, type, message, traceback]; events are [3, name, args].
//
// The daemon makes its own self-signed certificate. We trust exactly that certificate
// (read from its config directory), so the connection is still verified.

import { createHash, X509Certificate } from 'node:crypto';
import { connect, type TLSSocket } from 'node:tls';
import { deflateSync, inflateSync } from 'node:zlib';
import { decode, encode, type RValue } from './rencode';

const PROTOCOL_VERSION = 1;

export class DelugeRpc {
  private socket!: TLSSocket;
  private buf = Buffer.alloc(0);
  private nextId = 1;
  private pending = new Map<number, { resolve: (v: RValue) => void; reject: (e: Error) => void }>();

  private constructor() {}

  static async connect(host: string, port: number, certPem: string): Promise<DelugeRpc> {
    const rpc = new DelugeRpc();
    const expected = new X509Certificate(certPem).fingerprint256;
    await new Promise<void>((resolve, reject) => {
      rpc.socket = connect({
        host,
        port,
        ca: certPem,
        // Pinned: the certificate must be the daemon's own, whatever name it carries.
        checkServerIdentity: (_host, cert) => {
          const got = cert.fingerprint256;
          return got === expected ? undefined : new Error(`deluged certificate ${got} is not the pinned ${expected}`);
        },
      });
      rpc.socket.once('secureConnect', () => resolve());
      rpc.socket.once('error', reject);
    });
    rpc.socket.on('data', (chunk: Buffer) => rpc.onData(chunk));
    rpc.socket.on('error', e => rpc.failAll(e));
    rpc.socket.on('close', () => rpc.failAll(new Error('deluged closed the connection')));
    return rpc;
  }

  private failAll(e: Error): void {
    for (const p of this.pending.values()) p.reject(e);
    this.pending.clear();
  }

  private onData(chunk: Buffer): void {
    this.buf = Buffer.concat([this.buf, chunk]);
    while (this.buf.length >= 5) {
      if (this.buf[0] !== PROTOCOL_VERSION) {
        this.failAll(new Error(`deluged sent an unknown frame (${this.buf[0]})`));
        return;
      }
      const len = this.buf.readUInt32BE(1);
      if (this.buf.length < 5 + len) return;
      const body = this.buf.subarray(5, 5 + len);
      this.buf = this.buf.subarray(5 + len);
      this.onMessage(decode(new Uint8Array(inflateSync(body))));
    }
  }

  private onMessage(msg: RValue): void {
    if (!Array.isArray(msg)) return;
    const [kind, id] = msg as [number, number];
    if (kind === 3) return; // event
    const p = this.pending.get(id);
    if (!p) return;
    this.pending.delete(id);
    if (kind === 1) p.resolve(msg[2] as RValue);
    else p.reject(new Error(`deluged ${String(msg[2])}: ${String(msg[3])}`));
  }

  /** Fails after `timeoutMs` without a reply, rather than waiting forever. */
  call(method: string, args: RValue[] = [], kwargs: Record<string, RValue> = {}, timeoutMs = 120_000): Promise<RValue> {
    const id = this.nextId++;
    const body = deflateSync(Buffer.from(encode([[id, method, args, kwargs]])));
    const header = Buffer.alloc(5);
    header[0] = PROTOCOL_VERSION;
    header.writeUInt32BE(body.length, 1);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        const e = new Error(`deluged: no reply to ${method} after ${timeoutMs / 1000} s`);
        e.name = 'TimeoutError';
        reject(e);
      }, timeoutMs);
      const done = () => clearTimeout(timer);
      this.pending.set(id, {
        resolve: v => (done(), resolve(v)),
        reject: e => (done(), reject(e)),
      });
      this.socket.write(Buffer.concat([header, body]));
    });
  }

  close(): void {
    this.socket.destroy();
  }
}

/** sha256 of a PEM, for the manifest. */
export const certFingerprint = (pem: string) => createHash('sha256').update(pem).digest('hex');
