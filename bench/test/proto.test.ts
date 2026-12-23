import { describe, expect, test } from 'bun:test';
import { decode, encode } from '../src/proto/rencode';
import { Base64, call, parseResponse } from '../src/proto/xmlrpc';

const bytes = (...xs: number[]) => Uint8Array.from(xs);
const ascii = (s: string) => [...s].map(c => c.charCodeAt(0));

describe('rencode', () => {
  // Byte strings from the reference rencode.py.
  test.each([
    [0, bytes(0)],
    [43, bytes(43)],
    [-1, bytes(70)],
    [-32, bytes(101)],
    [100, bytes(62, 100)],
    [1000, bytes(63, 0x03, 0xe8)],
    [true, bytes(67)],
    [false, bytes(68)],
    [null, bytes(69)],
    ['abc', bytes(131, ...ascii('abc'))],
    [[1, 2], bytes(194, 1, 2)],
    [{ a: 1 }, bytes(103, 129, ...ascii('a'), 1)],
  ] as const)('encode %p', (v, want) => {
    expect(encode(v as never)).toEqual(want);
    expect(decode(want)).toEqual(v as never);
  });

  test('long strings and big ints round-trip', () => {
    const v = { name: 'x'.repeat(200), size: 4 * 1024 ** 3, neg: -70000, list: Array.from({ length: 80 }, (_, i) => i) };
    expect(decode(encode(v))).toEqual(v);
  });

  test('non-UTF-8 strings stay bytes', () => {
    const raw = bytes(0xff, 0xfe, 0x00);
    expect(decode(encode(raw))).toEqual(raw);
  });
});

describe('xmlrpc', () => {
  test('call encodes params', () => {
    const x = call('load.raw_start', ['', new Base64(bytes(1, 2, 3)), 'd.directory.set=/data']);
    expect(x).toContain('<methodName>load.raw_start</methodName>');
    expect(x).toContain('<base64>AQID</base64>');
  });

  test('parses nested responses', () => {
    const xml = `<?xml version="1.0"?><methodResponse><params><param><value><array><data>
      <value><array><data><value><string>a.bin</string></value><value><i8>4294967296</i8></value><value><i4>1</i4></value></data></array></value>
      <value><struct><member><name>k</name><value>bare</value></member><member><name>b</name><value><boolean>1</boolean></value></member></struct></value>
      </data></array></value></param></params></methodResponse>`;
    expect(parseResponse(xml)).toEqual([['a.bin', 4294967296, 1], { k: 'bare', b: true }]);
  });

  test('parses empty arrays and structs', () => {
    const empty = (v: string) => `<methodResponse><params><param><value>${v}</value></param></params></methodResponse>`;
    expect(parseResponse(empty('<array><data/></array>'))).toEqual([]);
    expect(parseResponse(empty('<array/>'))).toEqual([]);
    expect(parseResponse(empty('<struct/>'))).toEqual({});
    expect(parseResponse(empty('<struct></struct>'))).toEqual({});
  });

  test('faults throw', () => {
    const xml = `<methodResponse><fault><value><struct><member><name>faultCode</name><value><i4>-506</i4></value></member><member><name>faultString</name><value><string>no such method</string></value></member></struct></value></fault></methodResponse>`;
    expect(() => parseResponse(xml)).toThrow('xmlrpc fault -506: no such method');
  });
});
