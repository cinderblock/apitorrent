// Words for invitations, links and users, kept free of React so they can be tested.

import { plural, t } from "@lingui/core/macro";

import { isolate } from "../i18n/direction";
import type { EnrollmentState } from "../api/generated/EnrollmentState";
import type { InvitationInfo } from "../api/generated/InvitationInfo";
import type { Role } from "../api/generated/Role";
import type { SpaceRole } from "../api/generated/SpaceRole";

export const ROLE_TEXT: Record<Role, string> = {
  admin: t`Server admin`,
  user: t`User`,
  viewer: t`Viewer (reads only, everywhere)`,
};

export const SPACE_ROLE_TEXT: Record<SpaceRole, string> = {
  viewer: t`Viewer`,
  user: t`User`,
  admin: t`Admin`,
};

/** A role inside a sentence or list. */
export const SPACE_ROLE_WORD: Record<SpaceRole, string> = {
  viewer: t`viewer`,
  user: t`user`,
  admin: t`admin`,
};

export const STATE_TEXT: Record<EnrollmentState, string> = {
  pending: t`Waiting`,
  used: t({ message: "Used", context: "invitation" }),
  revoked: t`Revoked`,
  expired: t`Expired`,
};

/** Link lifetimes the forms offer, in days. The server takes 1 to 30. */
export const LIFETIMES = [1, 3, 7, 14, 30] as const;

/** "tv (user), movies (viewer)": what an invitation grants. */
export function describeGrants(inv: Pick<InvitationInfo, "spaces">): string {
  if (inv.spaces.length === 0) return t`no spaces`;
  return inv.spaces.map((s) => `${isolate(s.name)} (${SPACE_ROLE_WORD[s.role]})`).join(", ");
}

/** "in 3 days", "in 5 hours", "expired": how long a link has left, from `now`. */
export function timeLeft(expiresAt: number, now: number): string {
  const ms = expiresAt - now;
  if (ms <= 0) return t`expired`;
  const hours = Math.floor(ms / 3_600_000);
  // Whole days to the nearest: a 3-day link a minute old still says "in 3 days".
  if (hours >= 48) return plural({ days: Math.round(ms / 86_400_000) }, { one: "in # day", other: "in # days" });
  if (hours >= 1) return plural(hours, { one: "in # hour", other: "in # hours" });
  const minutes = Math.max(1, Math.floor(ms / 60_000));
  return plural(minutes, { one: "in # minute", other: "in # minutes" });
}

/**
 * The same enrollment page somewhere passkeys work (`passkeyHint` is an origin such as
 * `http://localhost:8742`), keeping the link's secret in the fragment.
 */
export function enrollLinkAt(origin: string, token: string): string {
  return `${origin.replace(/\/+$/, "")}/enroll#token=${encodeURIComponent(token)}`;
}

/** Whether a username is acceptable to the server: 1 to 64 of a-z, 0-9, `.`, `_`, `-`. */
export function validUsername(name: string): boolean {
  return /^[a-z0-9][a-z0-9._-]{0,63}$/.test(name.trim().toLowerCase());
}
