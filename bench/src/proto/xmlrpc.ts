// XML-RPC over SCGI, for rTorrent. Just the value types rTorrent uses.

import { connect } from 'node:net';

export type XValue = string | number | bigint | boolean | Uint8Array | XValue[] | { [k: string]: XValue };

export class Base64 {
  constructor(readonly data: Uint8Array) {}
}

const esc = (s: string) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

function value(v: XValue | Base64): string {
  if (v instanceof Base64) return `<value><base64>${Buffer.from(v.data).toString('base64')}</base64></value>`;
  if (typeof v === 'string') return `<value><string>${esc(v)}</string></value>`;
  if (typeof v === 'boolean') return `<value><boolean>${v ? 1 : 0}</boolean></value>`;
  if (typeof v === 'number' || typeof v === 'bigint') return `<value><i8>${v}</i8></value>`;
  if (v instanceof Uint8Array) return `<value><base64>${Buffer.from(v).toString('base64')}</base64></value>`;
  if (Array.isArray(v)) return `<value><array><data>${v.map(value).join('')}</data></array></value>`;
  return `<value><struct>${Object.entries(v)
    .map(([k, x]) => `<member><name>${esc(k)}</name>${value(x)}</member>`)
    .join('')}</struct></value>`;
}

export function call(method: string, params: Array<XValue | Base64>): string {
  return `<?xml version="1.0"?><methodCall><methodName>${esc(method)}</methodName><params>${params
    .map(p => `<param>${value(p)}</param>`)
    .join('')}</params></methodCall>`;
}

const unesc = (s: string) =>
  s.replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&quot;', '"').replaceAll('&apos;', "'").replaceAll('&amp;', '&');

const TYPES = ['string', 'i4', 'i8', 'int', 'boolean', 'double', 'base64', 'array', 'struct'];

/** A small recursive-descent reader for XML-RPC responses. */
class Reader {
  i = 0;
  constructor(private s: string) {}

  private skip() {
    while (/\s/.test(this.s[this.i] ?? '')) this.i++;
  }

  private tag(): string {
    this.skip();
    if (this.s[this.i] !== '<') throw new Error(`xmlrpc: expected a tag at ${this.i}`);
    const end = this.s.indexOf('>', this.i);
    const t = this.s.slice(this.i + 1, end);
    this.i = end + 1;
    return t;
  }

  private peek(): string {
    const save = this.i;
    const t = this.tag();
    this.i = save;
    return t;
  }

  private expect(t: string) {
    const got = this.tag();
    if (got !== t) throw new Error(`xmlrpc: expected <${t}>, got <${got}>`);
  }

  private text(): string {
    const end = this.s.indexOf('<', this.i);
    const t = this.s.slice(this.i, end);
    this.i = end;
    return unesc(t);
  }

  value(): XValue {
    this.expect('value');
    let out: XValue;
    const save = this.i;
    this.skip();
    // A type tag, or (no tag) a bare string.
    const t = this.s[this.i] === '<' ? this.peek() : '';
    if (TYPES.includes(t.replace(/\/$/, ''))) {
      if (t.endsWith('/')) {
        // An empty element, like <string/> or <array/>.
        this.tag();
        out = t === 'array/' ? [] : t === 'struct/' ? {} : t === 'base64/' ? new Uint8Array() : '';
      } else {
        this.tag();
        if (t === 'array') {
          const items: XValue[] = [];
          // rTorrent sends an empty list as <array><data/></array>.
          if (this.peek() === 'data/') this.tag();
          else {
            this.expect('data');
            while (this.peek() === 'value') items.push(this.value());
            this.expect('/data');
          }
          out = items;
        } else if (t === 'struct') {
          const o: Record<string, XValue> = {};
          while (this.peek() === 'member') {
            this.expect('member');
            this.expect('name');
            const k = this.text();
            this.expect('/name');
            o[k] = this.value();
            this.expect('/member');
          }
          out = o;
        } else {
          const raw = this.text();
          if (t === 'string') out = raw;
          else if (t === 'boolean') out = raw.trim() === '1';
          else if (t === 'double') out = Number(raw);
          else if (t === 'base64') out = new Uint8Array(Buffer.from(raw, 'base64'));
          else {
            const big = BigInt(raw.trim());
            out = Number.isSafeInteger(Number(big)) ? Number(big) : big;
          }
        }
        this.expect(`/${t}`);
      }
    } else {
      // A bare <value>text</value> is a string.
      this.i = save;
      out = this.text();
    }
    this.expect('/value');
    return out;
  }

  response(): XValue {
    const start = this.s.indexOf('<methodResponse>');
    if (start < 0) throw new Error(`xmlrpc: not a response: ${this.s.slice(0, 200)}`);
    this.i = start + '<methodResponse>'.length;
    const t = this.tag();
    if (t === 'fault') {
      const f = this.value() as Record<string, XValue>;
      throw new Error(`xmlrpc fault ${String(f.faultCode)}: ${String(f.faultString)}`);
    }
    this.expect('param');
    const v = this.value();
    return v;
  }
}

export function parseResponse(xml: string): XValue {
  return new Reader(xml).response();
}

/** One SCGI request; returns the response body. */
export function scgi(host: string, port: number, body: string): Promise<string> {
  const payload = Buffer.from(body);
  const headers = `CONTENT_LENGTH\0${payload.length}\0SCGI\x001\0CONTENT_TYPE\0text/xml\0`;
  const req = Buffer.concat([Buffer.from(`${Buffer.byteLength(headers)}:${headers},`), payload]);
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    const sock = connect({ host, port }, () => sock.end(req));
    sock.setTimeout(30_000, () => sock.destroy(new Error('scgi timeout')));
    sock.on('data', (c: Buffer) => chunks.push(c));
    sock.on('error', reject);
    sock.on('close', () => {
      const text = Buffer.concat(chunks).toString('utf8');
      const sep = text.indexOf('\r\n\r\n');
      resolve(sep >= 0 ? text.slice(sep + 4) : text);
    });
  });
}

export async function xcall(host: string, port: number, method: string, params: Array<XValue | Base64> = []): Promise<{ value: XValue; bytes: number }> {
  const body = await scgi(host, port, call(method, params));
  return { value: parseResponse(body), bytes: body.length };
}
