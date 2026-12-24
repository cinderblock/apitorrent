// Client-side auth decisions, kept free of React and the DOM so they can be tested.

import { plural, t } from "@lingui/core/macro";

import { ApiRequestError } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";

export type AuthView = "loading" | "unreachable" | "setup" | "login" | "secondFactor" | "app";

/** Which page to show for a status (`null` while loading, `undefined` if it failed). */
export function viewFor(status: AuthStatus | null | undefined): AuthView {
  if (status === null) return "loading";
  if (status === undefined) return "unreachable";
  if (status.user) return "app";
  if (status.setupRequired) return "setup";
  if (status.secondFactorRequired) return "secondFactor";
  return "login";
}

/**
 * The setup token from a `#token=…` fragment. The daemon prints the link that way because
 * a fragment never reaches the server, so the token can't end up in an access log.
 */
export function readSetupToken(hash: string): string | null {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  const token = params.get("token")?.trim();
  return token ? token : null;
}

/**
 * Run `action`; if the server asks for a fresh sign-in first (`reauth_required`), run
 * `reauth` and try once more. Credential changes need a sign-in from the last few minutes.
 */
export async function withReauth<T>(action: () => Promise<T>, reauth: () => Promise<void>): Promise<T> {
  try {
    return await action();
  } catch (e) {
    if (e instanceof ApiRequestError && e.code === "reauth_required") {
      await reauth();
      return await action();
    }
    throw e;
  }
}

/** Thrown when the user dismisses a dialog; callers show nothing for it. */
export class Cancelled extends Error {
  constructor() {
    super("cancelled");
    // oxlint-disable-next-line lingui/no-unlocalized-strings -- an error class, never shown
    this.name = "Cancelled";
  }
}

/**
 * An API error, translated where its code says all there is to say. Codes that cover several
 * problems (`invalid_request`, `conflict`) keep the server's own English message.
 */
function describeApiError(e: ApiRequestError): string {
  if (e.code === "rate_limited" && e.retryAfter !== null) {
    return plural(e.retryAfter, {
      one: "Too many attempts. Try again in # second.",
      other: "Too many attempts. Try again in # seconds.",
    });
  }
  return describeCode(e.code) ?? e.message;
}

/** What an API error's code says, where that is all there is to say. */
export function describeCode(code: string): string | null {
  switch (code) {
    case "unauthorized":
      return t`That didn't work. Check your passkey or password and try again.`;
    case "invalid_setup_token":
      return t`The setup token is wrong or has expired.`;
    case "file_checking":
      return t`The torrent's files are still being checked. Try again in a moment.`;
    case "file_stopped":
      return t`This part isn't downloaded yet, and the torrent is paused.`;
    case "file_no_space":
      return t`This part isn't downloaded yet, because the server's disk is full. Free up some space, and try again.`;
    case "file_skipped":
      return t`This file is set to Skip, so it isn't downloading. Give it another priority to download it.`;
    case "file_no_peers":
      return t`This part isn't downloaded yet, and no connected peer has it.`;
    case "file_stalled":
      return t`This part is taking too long to download. Try again in a moment.`;
    case "file_leads_outside":
      return t`This file points outside the torrent's folder, so the server won't send it.`;
    case "file_unfinished":
      return t`Some of these files aren't finished yet.`;
    case "nothing_finished":
      return t`None of these files are finished yet.`;
    case "no_news_server":
      return t`No Usenet server is set up. An admin can add one in Settings → Transfers.`;
    case "too_many_downloads":
      return t`Too many files are being sent at once. Close a player, or wait for a download to finish.`;
    case "archive_password_needed":
    case "archive_wrong_password":
      return t`The archive needs a password. Enter it in the torrent's Files tab.`;
    case "archive_busy":
      return t`Too many files are being unpacked at once. Close a player, or wait for a download to finish.`;
    case "archive_reading":
      return t`The archive is still being read. Try again in a moment.`;
    case "certificate_missing":
      return t`No certificate was found. Add the one the publisher gave you, in PEM format.`;
    case "certificate_unreadable":
      return t`The certificate can't be read. It may be damaged or incomplete. Try adding the full certificate again, or ask the publisher for a new copy.`;
    case "certificate_version":
      return t`This certificate uses an older format (X.509 version 1) that isn't supported. Ask the publisher for an X.509 version 3 certificate.`;
    case "private_key_missing":
      return t`Add the certificate's private key too.`;
    case "private_key_locked":
      return t`The private key has a passphrase, which isn't supported. Remove the passphrase or ask the publisher for a key without one, then add it again.`;
    case "private_key_unreadable":
      return t`The private key can't be read. It may be damaged, incomplete, or in an unsupported format. Try adding it again, or ask the publisher for a new one.`;
    case "private_key_mismatch":
      return t`The private key doesn't match the certificate. Add the matching certificate and private key from the publisher.`;
    case "private_torrent":
      return t`This is a private torrent. Its peers come only from its trackers, so you can't add peers manually.`;
  }
  return null;
}

/** A message for the user, from an API error or a WebAuthn `DOMException`. */
export function describeError(e: unknown): string | null {
  if (e instanceof Cancelled) return null;
  if (e instanceof ApiRequestError) return describeApiError(e);
  const name = e instanceof Error ? e.name : "";
  switch (name) {
    case "NotAllowedError":
      return t`The passkey request was cancelled or timed out.`;
    case "InvalidStateError":
      return t`This authenticator already has a passkey for this account.`;
    case "SecurityError":
      return t`The browser refused: passkeys need https, or http://localhost.`;
    case "NotSupportedError":
      return t`This browser or authenticator doesn't support passkeys.`;
    case "AbortError":
      return null;
  }
  return e instanceof Error ? e.message : String(e);
}

/** A short name for the device a session came from, from its user agent. */
export function describeUserAgent(ua: string | null): string {
  if (!ua) return t`Unknown device`;
  const browser =
    /Edg\//.test(ua) ? "Edge"
    : /Firefox\//.test(ua) ? "Firefox"
    : /Chrome\//.test(ua) ? "Chrome"
    : /Safari\//.test(ua) ? "Safari"
    : null;
  const os =
    /Windows/.test(ua) ? "Windows"
    : /iPhone|iPad/.test(ua) ? "iOS"
    : /Mac OS X/.test(ua) ? "macOS"
    : /Android/.test(ua) ? "Android"
    : /Linux/.test(ua) ? "Linux"
    : null;
  if (browser && os) return t`${browser} on ${os}`;
  if (browser ?? os) return (browser ?? os)!;
  return ua.length > 40 ? `${ua.slice(0, 40)}…` : ua;
}
