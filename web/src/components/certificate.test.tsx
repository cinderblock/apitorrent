import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { CertificateProblem } from "../api/generated/CertificateProblem";
import type { SslStatus } from "../api/generated/SslStatus";
import { CertificateEditor, CertificateFields } from "./Certificate";
import { describeCertificateProblem, NO_PEM, takePem, toFiles, whyStopped } from "./certificateModel";

const pem = (label: string, body: string) => `-----BEGIN ${label}-----\n${body}\n-----END ${label}-----`;
const CERT = pem("CERTIFICATE", "AAAA");
const CHAIN = pem("CERTIFICATE", "BBBB");
const KEY = pem("EC PRIVATE KEY", "CCCC");
const DH = pem("DH PARAMETERS", "DDDD");

const noop = () => {};

describe("an SSL torrent's certificate", () => {
  test("PEM blocks are sorted by what they are, in any order", () => {
    const { parts, rest, found } = takePem(`Bag Attributes\n${KEY}\r\n${CERT}\n${CHAIN}\n${DH}\nthe end`, NO_PEM);
    expect(parts).toEqual({ certificate: `${CERT}\n${CHAIN}\n`, privateKey: `${KEY}\n`, dhParams: `${DH}\n` });
    expect(found).toBe(4);
    expect(rest).not.toContain("PRIVATE KEY");
    expect(rest).toContain("the end");
  });

  test("a second file adds to the first, and one of the same kind replaces it", () => {
    const first = takePem(CERT, NO_PEM).parts;
    const both = takePem(KEY, first).parts;
    expect(both).toEqual({ certificate: `${CERT}\n`, privateKey: `${KEY}\n`, dhParams: "" });
    expect(takePem(CHAIN, both).parts.certificate).toBe(`${CHAIN}\n`);
  });

  test("other text is left alone", () => {
    const half = CERT.slice(0, -5);
    expect(takePem(half, NO_PEM)).toEqual({ parts: NO_PEM, rest: half, found: 0 });
    // What OpenSSL writes before an elliptic curve key.
    expect(takePem(pem("EC PARAMETERS", "BggqhkjOPQMBBw=="), NO_PEM).found).toBe(0);
  });

  test("a missing key is sent as null, which keeps the stored one", () => {
    expect(toFiles(takePem(CERT, NO_PEM).parts)).toEqual({ certificate: `${CERT}\n`, privateKey: null, dhParams: null });
  });

  test("every problem has words of its own", () => {
    const all: CertificateProblem[] = [
      "missing",
      "badPublisher",
      "publisherExpired",
      "notYetValid",
      "expired",
      "otherPublisher",
      "otherTorrent",
      "wrongUse",
      "unusable",
    ];
    expect(new Set(all.map(describeCertificateProblem)).size).toBe(all.length);
    expect(whyStopped({ error: "in English", certificateProblem: "expired" })).toBe(describeCertificateProblem("expired"));
    expect(whyStopped({ error: "disk full", certificateProblem: null })).toBe("disk full");
    expect(whyStopped({ error: null, certificateProblem: null })).toBeNull();
  });

  test("the form never shows what it was given", () => {
    const html = renderToStaticMarkup(<CertificateFields value={takePem(`${CERT}${KEY}`, NO_PEM).parts} onChange={noop} />);
    expect(html).toContain("Private key added");
    expect(html).not.toContain("CCCC");
    expect(renderToStaticMarkup(<CertificateFields value={NO_PEM} onChange={noop} />)).toContain("No private key yet");
  });

  test("the details say what is wrong, and only those who may change it get buttons", () => {
    const missing: SslStatus = { publisherValidUntil: null, certificate: null, problem: "missing" };
    const show = (ssl: SslStatus, readOnly: boolean) =>
      renderToStaticMarkup(<CertificateEditor id="a" ssl={ssl} refetch={noop} readOnly={readOnly} />);
    expect(show(missing, false)).toContain("Add certificate");
    expect(show(missing, false)).toContain("needs an SSL certificate");
    expect(show(missing, true)).not.toContain("<button");
    const other: SslStatus = { publisherValidUntil: null, certificate: { names: ["Another"], validFrom: 0, validUntil: 1_800_000_000_000 }, problem: "otherTorrent" };
    expect(show(other, false)).toContain("This certificate is for Another");
    expect(show(other, false)).toContain("Remove certificate");
    const good: SslStatus = { ...other, certificate: { ...other.certificate!, names: ["*"] }, problem: null };
    expect(show(good, false)).toContain("for all torrents from this publisher");
    expect(show(good, false)).not.toContain("error-text");
  });
});
