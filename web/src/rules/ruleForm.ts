// Pure helpers for the Rules page: a new rule's defaults, list fields edited as lines, and
// plain-language descriptions of rules, verdicts and item states.

import { plural, t as tr } from "@lingui/core/macro";

import { isolate } from "../i18n/direction";
import type { DryRunVerdict } from "../api/generated/DryRunVerdict";
import type { MatchMode } from "../api/generated/MatchMode";
import type { RuleItemState } from "../api/generated/RuleItemState";
import type { RuleSpec } from "../api/generated/RuleSpec";
import type { SupersededAction } from "../api/generated/SupersededAction";
import type { TextMatch } from "../api/generated/TextMatch";
import type { VersionScheme } from "../api/generated/VersionScheme";
import { describeSeedLimits } from "../components/SeedLimitsFields";
import { listOr } from "../i18n/list";

export function newRule(): RuleSpec {
  return {
    name: "",
    enabled: true,
    cleanup: null,
    match: { sources: [], title: null, excludeTitle: null, metadata: [] },
    order: { scheme: "semver", field: "version" },
    keepLatest: 1,
    label: null,
    tags: [],
    keepTagged: [],
    savePath: null,
    files: { include: [], exclude: [] },
    superseded: { action: "keepSeeding" },
    paused: false,
    alias: null,
  };
}

/** One entry per non-empty line, trimmed. */
export function lines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
}

/** A text match from a pattern box: none when the pattern is empty. */
export function textMatch(mode: MatchMode, pattern: string): TextMatch | null {
  return pattern.trim() ? { mode, pattern: pattern.trim() } : null;
}

/** Empty strings become null, as the server expects for "not set". */
export function orNull(text: string): string | null {
  const t = text.trim();
  return t ? t : null;
}

export const MATCH_MODES: { mode: MatchMode; text: string }[] = [
  { mode: "contains", text: tr`contains` },
  { mode: "equals", text: tr`is` },
  { mode: "glob", text: tr`matches the pattern` },
  { mode: "regex", text: tr`matches the regular expression` },
];

export const SCHEMES: { scheme: VersionScheme; text: string }[] = [
  { scheme: "semver", text: tr`Version numbers (24.04.1, 2.1.0-rc.1)` },
  { scheme: "date", text: tr`Dates (2026-11-08)` },
  { scheme: "natural", text: tr`Text, numbers compared as numbers` },
];

export const VERDICT_TEXT: Record<DryRunVerdict, string> = {
  take: tr`Would take`,
  keep: tr`Keeps`,
  supersede: tr`Would supersede`,
  older: tr`Older: left alone`,
  gone: tr`Removed: not taken again`,
  unusable: tr`Can't use`,
};

export const ITEM_STATE_TEXT: Record<RuleItemState, string> = {
  active: tr`Kept`,
  superseded: tr`Superseded`,
  gone: tr`Removed`,
  failed: tr`Couldn't add`,
};

export function describeSuperseded(a: SupersededAction): string {
  switch (a.action) {
    case "keepSeeding":
      return tr`keep seeding`;
    case "stop":
      return tr`pause`;
    case "seedLimits":
      return a.limits.ratio > 0 || a.limits.seedMinutes > 0 || a.limits.idleMinutes > 0 ? describeSeedLimits(a.limits) : tr`keep seeding`;
  }
}

/** One line about what a rule does: "Keeps the latest 2 · label ubuntu · older ones: pause". */
export function describeRule(r: RuleSpec): string {
  const parts = [r.keepLatest === 0 ? tr`Keeps every match` : tr`Keeps the latest ${{ keepLatest: r.keepLatest }}`];
  if (r.match.sources.length) parts.push(tr`from ${{ sources: r.match.sources.join(", ") }}`);
  if (r.label) parts.push(tr`label ${{ label: r.label }}`);
  const tags = r.tags.map(isolate).join(", ");
  if (tags) parts.push(plural({ count: r.tags.length }, { one: `tag ${tags}`, other: `tags ${tags}` }));
  if (r.keepLatest > 0) {
    parts.push(tr`older ones: ${{ superseded: describeSuperseded(r.superseded) }}`);
    if (r.keepTagged.length) parts.push(tr`except tagged ${{ tags: listOr(r.keepTagged) }}`);
  }
  if (r.alias) parts.push(tr`latest at ${{ path: r.alias.path }}`);
  return parts.join(" · ");
}

/** What's wrong with a rule before sending it, if anything the server would refuse. */
export function problems(r: RuleSpec): string[] {
  const out: string[] = [];
  if (!r.name.trim()) out.push(tr`Give the rule a name.`);
  if (!Number.isInteger(r.keepLatest) || r.keepLatest < 0 || r.keepLatest > 1000) {
    out.push(tr`Keep between 0 (all) and 1000 releases.`);
  }
  if (r.alias && (!r.alias.path.trim() || /(^|[\\/])\.\.([\\/]|$)/.test(r.alias.path) || /^([\\/]|[A-Za-z]:)/.test(r.alias.path))) {
    out.push(tr`The alias path must be relative to the download directory, with no “..”.`);
  }
  for (const m of r.match.metadata) {
    if (!m.field.trim()) out.push(tr`Each metadata condition needs a field name.`);
  }
  return out;
}
