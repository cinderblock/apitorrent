// The certificate a user shows the peers of an SSL torrent: what they paste or choose, and what
// is wrong with the one the server has.

import { t } from "@lingui/core/macro";

import type { CertificateFacts } from "../api/generated/CertificateFacts";
import type { CertificateFiles } from "../api/generated/CertificateFiles";
import type { CertificateProblem } from "../api/generated/CertificateProblem";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatDateTime } from "../format";

/** The PEM texts found so far; empty while one is missing. */
export interface PemParts {
  certificate: string;
  privateKey: string;
  dhParams: string;
}

export const NO_PEM: PemParts = { certificate: "", privateKey: "", dhParams: "" };

const BLOCK = /-----BEGIN ([A-Z0-9 ]+)-----[\s\S]*?-----END \1-----/g;

/**
 * Sort the PEM blocks in a text by what they are. New ones replace those there were, so choosing
 * another file corrects a mistake. `rest` is the text without them.
 */
export function takePem(text: string, had: PemParts): { parts: PemParts; rest: string; found: number } {
  const certificates: string[] = [];
  const parts = { ...had };
  let found = 0;
  for (const [block, label = ""] of text.matchAll(BLOCK)) {
    // oxlint-disable lingui/no-unlocalized-strings -- PEM labels
    if (label === "CERTIFICATE") certificates.push(block);
    else if (label.endsWith("PRIVATE KEY")) parts.privateKey = `${block}\n`;
    else if (label.endsWith("DH PARAMETERS")) parts.dhParams = `${block}\n`;
    // oxlint-enable lingui/no-unlocalized-strings
    else continue;
    found++;
  }
  if (certificates.length > 0) parts.certificate = `${certificates.join("\n")}\n`;
  return { parts, rest: text.replace(BLOCK, "").trim(), found };
}

/** What the API takes; without a key, the server keeps the one it has. */
export function toFiles(p: PemParts): CertificateFiles {
  return { certificate: p.certificate, privateKey: p.privateKey || null, dhParams: p.dhParams || null };
}

export function describeCertificateProblem(problem: CertificateProblem): string {
  switch (problem) {
    case "missing":
      return t`This torrent needs an SSL certificate from its publisher. Add yours to connect to peers.`;
    case "badPublisher":
      return t`The publisher's certificate in this torrent can't be read. Ask the publisher for a new .torrent file.`;
    case "publisherExpired":
      return t`The publisher's certificate in this torrent has expired. Ask the publisher for a new .torrent file.`;
    case "notYetValid":
      return t`Your SSL certificate isn't valid yet. The torrent will start once the certificate becomes valid. If that seems wrong, check the server's clock.`;
    case "expired":
      return t`Your SSL certificate has expired. Ask the publisher for a new one.`;
    case "otherPublisher":
      return t`Your SSL certificate isn't from this torrent's publisher. Replace it with one from this publisher.`;
    case "otherTorrent":
      return t`Your SSL certificate is for a different torrent. Replace it with one for this torrent.`;
    case "wrongUse":
      return t`Your SSL certificate doesn't allow both outgoing and incoming connections. Ask the publisher for a certificate that allows both.`;
    case "unusable":
      return t`Your SSL certificate can't be used. Its signature type may not be supported. Ask the publisher for a new certificate.`;
  }
}

/** Why a torrent has stopped, in the interface's language where the server says it in a code. */
export function whyStopped(s: Pick<TorrentSummary, "error" | "certificateProblem">): string | null {
  return s.certificateProblem ? describeCertificateProblem(s.certificateProblem) : s.error;
}

/** What a certificate is for, and until when. */
export function describeCertificate(c: CertificateFacts): string {
  const until = formatDateTime(c.validUntil);
  if (c.names.includes("*")) return t`Valid until ${until} (for all torrents from this publisher)`;
  return t`Valid until ${until}`;
}
