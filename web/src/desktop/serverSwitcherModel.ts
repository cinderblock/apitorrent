import { plural, t } from "@lingui/core/macro";

import type { ConnectionStatus } from "../api/sync";
import { SPACE_TONE_COUNT } from "../spaces/spaceSwitcherModel";
import type { ProfileView } from "./bridge";

/**
 * Deterministic color tone index (0..7) for a server's badge, matching `spaceTone`.
 * Local profiles always take tone 0 (the neutral anchor); remote profiles hash stably.
 */
export function serverTone(profile: Pick<ProfileView, "id" | "mode" | "name"> | { mode: "local" }): number {
  if (profile.mode === "local") return 0;
  const key = profile.id || profile.name;
  let hash = 2166136261;
  for (let i = 0; i < key.length; i++) {
    hash ^= key.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return 1 + (Math.abs(hash) % (SPACE_TONE_COUNT - 1));
}

/** Short host label for a remote server (`seedbox.example.com:8742`), or null for local profiles. */
export function serverHost(profile: ProfileView): string | null {
  if (profile.mode === "local") return null;
  try {
    return new URL(profile.baseUrl).host || profile.baseUrl;
  } catch {
    return profile.baseUrl;
  }
}

/** Trust badge label for non-default certificate modes. */
export function serverTrustLabel(profile: ProfileView): string | null {
  if (profile.mode !== "remote") return null;
  if (profile.trust.kind === "pinned") return t`Pinned key`;
  if (profile.trust.kind === "privateCa") return t`Private CA`;
  return null;
}

/** Concise sign-in / mode metadata items for a server row. */
export function serverMetaParts(profile: ProfileView): string[] {
  if (profile.mode === "local") {
    const parts = [t`Runs on this computer`];
    if (profile.lan) parts.push(t`Also listens on ${{ listen: profile.lan.listen }}`);
    return parts;
  }
  const parts: string[] = [];
  if (profile.device) parts.push(t`Signed in as ${{ name: profile.device.name }}`);
  else if (profile.hasToken) parts.push(t`API token`);
  const trust = serverTrustLabel(profile);
  if (trust) parts.push(trust);
  if (profile.mappings.length > 0) {
    parts.push(plural({ count: profile.mappings.length }, { one: "# folder mapping", other: "# folder mappings" }));
  }
  return parts;
}

/** Filter servers by matching every whitespace-separated word against the name, the address, and what the row says. */
export function filterServers(profiles: readonly ProfileView[], query: string): ProfileView[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return [...profiles];
  return profiles.filter((p) => {
    const shown = p.mode === "remote" ? [p.baseUrl] : [t`Local`];
    const haystack = [p.name, ...shown, ...serverMetaParts(p)].join(" ").toLowerCase();
    return terms.every((term) => haystack.includes(term));
  });
}

export type ServerActivity = "live" | "connecting" | "error" | "idle";

/** Highest-priority status dot for a server badge. Choosing a server contacts nothing, so only a
 * live connection's `status` may say that the current one is connected. */
export function serverActivity(
  profile: ProfileView,
  isCurrent: boolean,
  status?: ConnectionStatus,
): ServerActivity {
  if (isCurrent) {
    if (status === "connecting" || status === "reconnecting") return "connecting";
    return status === "live" ? "live" : "idle";
  }
  if (profile.mode === "remote" && !profile.hasToken) return "error";
  return "idle";
}

/** `loadingLabel` says how far the first full list is, while it loads. */
export function connectionStatusLabel(
  status?: ConnectionStatus,
  loadingLabel?: string | null,
): string | null {
  if (status === "live") return loadingLabel ?? t`Connected`;
  if (status === "connecting") return t`Connecting…`;
  if (status === "reconnecting") return t`Reconnecting…`;
  return null;
}
