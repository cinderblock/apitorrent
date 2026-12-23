// rencode, the serialization Deluge's daemon RPC uses (port of the reference rencode.py
// type codes). Strings decode to JS strings when they're valid UTF-8, as Deluge's own
// client does (decode_utf8=True), and to Uint8Array otherwise.

export type RValue = null | boolean | number | bigint | string | Uint8Array | RValue[] | { [k: string]: RValue };

const CHR_LIST = 59;
const CHR_DICT = 60;
const CHR_INT = 61;
const CHR_INT1 = 62;
const CHR_INT2 = 63;
const CHR_INT4 = 64;
const CHR_INT8 = 65;
const CHR_FLOAT32 = 66;
const CHR_FLOAT64 = 44;
const CHR_TRUE = 67;
const CHR_FALSE = 68;
const CHR_NONE = 69;
const CHR_TERM = 127;
const INT_POS_FIXED_START = 0;
const INT_POS_FIXED_COUNT = 44;
const INT_NEG_FIXED_START = 70;
const INT_NEG_FIXED_COUNT = 32;
const DICT_FIXED_START = 102;
const DICT_FIXED_COUNT = 25;
const STR_FIXED_START = 128;
const STR_FIXED_COUNT = 64;
const LIST_FIXED_START = STR_FIXED_START + STR_FIXED_COUNT;
const LIST_FIXED_COUNT = 64;

const utf8 = new TextEncoder();
const strictUtf8 = new TextDecoder('utf-8', { fatal: true });

export function encode(v: RValue): Uint8Array {
  const out: number[] = [];
  enc(v, out);
  return Uint8Array.from(out);
}

function pushBytes(out: number[], b: Uint8Array): void {
  for (const x of b) out.push(x);
}

function encInt(n: bigint, out: number[]): void {
  if (n >= 0n && n < BigInt(INT_POS_FIXED_COUNT)) {
    out.push(INT_POS_FIXED_START + Number(n));
  } else if (n < 0n && n >= -BigInt(INT_NEG_FIXED_COUNT)) {
    out.push(INT_NEG_FIXED_START - 1 - Number(n));
  } else if (n >= -128n && n < 128n) {
    out.push(CHR_INT1, Number(BigInt.asUintN(8, n)));
  } else if (n >= -32768n && n < 32768n) {
    const b = new DataView(new ArrayBuffer(2));
    b.setInt16(0, Number(n));
    out.push(CHR_INT2, ...new Uint8Array(b.buffer));
  } else if (n >= -2147483648n && n < 2147483648n) {
    const b = new DataView(new ArrayBuffer(4));
    b.setInt32(0, Number(n));
    out.push(CHR_INT4, ...new Uint8Array(b.buffer));
  } else if (n >= -(2n ** 63n) && n < 2n ** 63n) {
    const b = new DataView(new ArrayBuffer(8));
    b.setBigInt64(0, n);
    out.push(CHR_INT8, ...new Uint8Array(b.buffer));
  } else {
    out.push(CHR_INT);
    pushBytes(out, utf8.encode(n.toString()));
    out.push(CHR_TERM);
  }
}

function encStr(b: Uint8Array, out: number[]): void {
  if (b.length < STR_FIXED_COUNT) {
    out.push(STR_FIXED_START + b.length);
  } else {
    pushBytes(out, utf8.encode(`${b.length}:`));
  }
  pushBytes(out, b);
}

function enc(v: RValue, out: number[]): void {
  if (v === null) out.push(CHR_NONE);
  else if (v === true) out.push(CHR_TRUE);
  else if (v === false) out.push(CHR_FALSE);
  else if (typeof v === 'bigint') encInt(v, out);
  else if (typeof v === 'number') {
    if (Number.isInteger(v)) encInt(BigInt(v), out);
    else {
      const b = new DataView(new ArrayBuffer(8));
      b.setFloat64(0, v);
      out.push(CHR_FLOAT64, ...new Uint8Array(b.buffer));
    }
  } else if (typeof v === 'string') encStr(utf8.encode(v), out);
  else if (v instanceof Uint8Array) encStr(v, out);
  else if (Array.isArray(v)) {
    if (v.length < LIST_FIXED_COUNT) {
      out.push(LIST_FIXED_START + v.length);
      for (const x of v) enc(x, out);
    } else {
      out.push(CHR_LIST);
      for (const x of v) enc(x, out);
      out.push(CHR_TERM);
    }
  } else {
    const keys = Object.keys(v);
    if (keys.length < DICT_FIXED_COUNT) {
      out.push(DICT_FIXED_START + keys.length);
    } else {
      out.push(CHR_DICT);
    }
    for (const k of keys) {
      enc(k, out);
      enc(v[k]!, out);
    }
    if (keys.length >= DICT_FIXED_COUNT) out.push(CHR_TERM);
  }
}

export function decode(data: Uint8Array): RValue {
  const [v, end] = dec(data, 0);
  if (end !== data.length) throw new Error(`rencode: ${data.length - end} trailing bytes`);
  return v;
}

function str(b: Uint8Array): string | Uint8Array {
  try {
    return strictUtf8.decode(b);
  } catch {
    return b;
  }
}

function dictKey(k: RValue): string {
  if (typeof k === 'string') return k;
  if (typeof k === 'number' || typeof k === 'bigint') return String(k);
  if (k instanceof Uint8Array) return Buffer.from(k).toString('hex');
  return JSON.stringify(k);
}

function dec(d: Uint8Array, i: number): [RValue, number] {
  const c = d[i];
  if (c === undefined) throw new Error('rencode: unexpected end');
  const view = new DataView(d.buffer, d.byteOffset, d.byteLength);
  if (c >= INT_POS_FIXED_START && c < INT_POS_FIXED_START + INT_POS_FIXED_COUNT) return [c - INT_POS_FIXED_START, i + 1];
  if (c >= INT_NEG_FIXED_START && c < INT_NEG_FIXED_START + INT_NEG_FIXED_COUNT) return [-1 - (c - INT_NEG_FIXED_START), i + 1];
  if (c >= STR_FIXED_START && c < STR_FIXED_START + STR_FIXED_COUNT) {
    const n = c - STR_FIXED_START;
    return [str(d.subarray(i + 1, i + 1 + n)), i + 1 + n];
  }
  if (c >= LIST_FIXED_START && c < LIST_FIXED_START + LIST_FIXED_COUNT) {
    const n = c - LIST_FIXED_START;
    const out: RValue[] = [];
    let j = i + 1;
    for (let k = 0; k < n; k++) {
      const [v, next] = dec(d, j);
      out.push(v);
      j = next;
    }
    return [out, j];
  }
  if (c >= DICT_FIXED_START && c < DICT_FIXED_START + DICT_FIXED_COUNT) {
    const n = c - DICT_FIXED_START;
    const out: Record<string, RValue> = {};
    let j = i + 1;
    for (let k = 0; k < n; k++) {
      const [key, a] = dec(d, j);
      const [val, b] = dec(d, a);
      out[dictKey(key)] = val;
      j = b;
    }
    return [out, j];
  }
  if (c >= 48 && c <= 57) {
    const colon = d.indexOf(58, i);
    const n = Number(new TextDecoder().decode(d.subarray(i, colon)));
    return [str(d.subarray(colon + 1, colon + 1 + n)), colon + 1 + n];
  }
  switch (c) {
    case CHR_NONE:
      return [null, i + 1];
    case CHR_TRUE:
      return [true, i + 1];
    case CHR_FALSE:
      return [false, i + 1];
    case CHR_INT1:
      return [view.getInt8(i + 1), i + 2];
    case CHR_INT2:
      return [view.getInt16(i + 1), i + 3];
    case CHR_INT4:
      return [view.getInt32(i + 1), i + 5];
    case CHR_INT8: {
      const big = view.getBigInt64(i + 1);
      const asNum = Number(big);
      return [Number.isSafeInteger(asNum) ? asNum : big, i + 9];
    }
    case CHR_INT: {
      const end = d.indexOf(CHR_TERM, i);
      const big = BigInt(new TextDecoder().decode(d.subarray(i + 1, end)));
      const asNum = Number(big);
      return [Number.isSafeInteger(asNum) ? asNum : big, end + 1];
    }
    case CHR_FLOAT32:
      return [view.getFloat32(i + 1), i + 5];
    case CHR_FLOAT64:
      return [view.getFloat64(i + 1), i + 9];
    case CHR_LIST: {
      const out: RValue[] = [];
      let j = i + 1;
      while (d[j] !== CHR_TERM) {
        const [v, next] = dec(d, j);
        out.push(v);
        j = next;
      }
      return [out, j + 1];
    }
    case CHR_DICT: {
      const out: Record<string, RValue> = {};
      let j = i + 1;
      while (d[j] !== CHR_TERM) {
        const [key, a] = dec(d, j);
        const [val, b] = dec(d, a);
        out[dictKey(key)] = val;
        j = b;
      }
      return [out, j + 1];
    }
  }
  throw new Error(`rencode: unknown type code ${c} at ${i}`);
}
